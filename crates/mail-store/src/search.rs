//! Search: the full-text index `message_fts` and the queries over it. This is the only module
//! that knows the index is FTS5.
//!
//! The index is contentless and keyed by `message.rowid`; no trigger writes it. The message write
//! functions call [`index`] after a message arrives or its body is filled in, and [`forget`]
//! before one is deleted, so the index holds exactly the tokens of the messages that are held.
//! What is indexed is [`mail_logic::search::message_index`]: the same tokens a query asks for, as
//! [`mail_domain::filter::search_tokens`] makes them.
//!
//! A contentless index cannot cut a snippet, so what a result shows is made in Rust from the
//! message's own text ([`highlight`]).

use std::collections::{BTreeSet, HashMap};

use jiff::Timestamp;
use mail_domain::filter::search_tokens;
use mail_domain::{Address, Cursor, Filter, MessageId, Page, PageReq, TextMatch, ThreadId};
use mail_logic::search::{Hit, hit, message_index};
use sqlx::sqlite::SqliteRow;
use sqlx::{QueryBuilder, Row, Sqlite};
use uuid::Uuid;

use crate::codec::{self, AddressKind, DecodeError, Word, unreadable};
use crate::thread::{
    IN_LIST, INSERT_ROWS, ROW_HEAD, Scope, ThreadRow, push_ids, push_scope, row_of,
};
use crate::transaction::sealed::Sealed;
use crate::{Reads, StoreError, Write};

#[cfg(test)]
mod tests;

const SOURCE: &str = include_str!("../sql/search/source.sql");
const SOURCE_ADDRESSES: &str = include_str!("../sql/search/source_addresses.sql");
const SOURCE_ATTACHMENTS: &str = include_str!("../sql/search/source_attachments.sql");
const UNINDEX: &str = include_str!("../sql/search/unindex.sql");
const INDEX: &str = include_str!("../sql/search/index.sql");
const FORGET: &str = include_str!("../sql/search/forget.sql");
const FORGET_ACCOUNT: &str = include_str!("../sql/search/forget_account.sql");
const BODY: &str = include_str!("../sql/search/body.sql");

/// Indexes these messages as they are held now, replacing what was indexed for them. A message
/// that is not held is skipped.
///
/// What it reads and writes is a few statements for each [`IN_LIST`] of messages, not a few for
/// each message.
pub(crate) async fn index(write: &mut Write, ids: &[MessageId]) -> Result<(), StoreError> {
    let unique: BTreeSet<Uuid> = ids.iter().map(|id| *id.as_uuid()).collect();
    let keys: Vec<Vec<u8>> = unique.iter().map(codec::id_blob).collect();
    let mut indexed: Vec<(i64, String)> = Vec::with_capacity(keys.len());
    for chunk in keys.chunks(IN_LIST) {
        indexed.extend(texts_of(write, chunk).await?);
    }
    for chunk in indexed.chunks(IN_LIST) {
        let mut query = QueryBuilder::<Sqlite>::new(UNINDEX);
        let mut list = query.separated(", ");
        for (rowid, _) in chunk {
            list.push_bind(*rowid);
        }
        list.push_unseparated(")");
        query.build().execute(write.connection()).await?;
    }
    for chunk in indexed.chunks(INSERT_ROWS) {
        let mut query = QueryBuilder::<Sqlite>::new(INDEX);
        query.push_values(chunk, |mut row, (rowid, text)| {
            row.push_bind(*rowid).push_bind(text.clone());
        });
        query.build().execute(write.connection()).await?;
    }
    Ok(())
}

/// A message's To and Cc addresses, in their order.
type Recipients = (Vec<Address>, Vec<Address>);

/// The To and Cc addresses of each message among `rows`, by the message's id.
fn recipients_of(rows: &[SqliteRow]) -> Result<HashMap<Vec<u8>, Recipients>, StoreError> {
    rows.iter()
        .map(|row| {
            let address =
                codec::address_from(row.try_get("name")?, &row.try_get::<String, _>("email")?)
                    .map_err(unreadable("message address"))?;
            let kind = AddressKind::from_word(&row.try_get::<String, _>("kind")?)
                .map_err(unreadable("address kind"))?;
            Ok((row.try_get("message")?, kind, address))
        })
        .collect::<Result<Vec<(Vec<u8>, AddressKind, Address)>, StoreError>>()
        .map(|rows| {
            rows.into_iter()
                .fold(HashMap::new(), |mut grouped, (message, kind, address)| {
                    let (to, cc): &mut Recipients = grouped.entry(message).or_default();
                    match kind {
                        AddressKind::To => to.push(address),
                        _ => cc.push(address),
                    }
                    grouped
                })
        })
}

/// The row id and the indexed text of each held message of `keys`.
async fn texts_of(write: &mut Write, keys: &[Vec<u8>]) -> Result<Vec<(i64, String)>, StoreError> {
    let in_list = |head: &'static str, tail: &str| {
        let mut query = QueryBuilder::<Sqlite>::new(head);
        let mut list = query.separated(", ");
        for key in keys {
            list.push_bind(key.clone());
        }
        list.push_unseparated(tail);
        query
    };

    let rows = in_list(
        SOURCE_ADDRESSES,
        ") ORDER BY message, CASE kind WHEN 'to' THEN 0 ELSE 1 END, position",
    )
    .build()
    .fetch_all(write.connection())
    .await?;
    let mut recipients = recipients_of(&rows)?;

    let rows = in_list(SOURCE_ATTACHMENTS, ") ORDER BY message, position")
        .build()
        .fetch_all(write.connection())
        .await?;
    let names: HashMap<Vec<u8>, Vec<String>> = rows
        .iter()
        .map(|row| Ok((row.try_get("message")?, row.try_get("name")?)))
        .collect::<Result<Vec<(Vec<u8>, String)>, StoreError>>()?
        .into_iter()
        .fold(HashMap::new(), |mut named, (message, name)| {
            named.entry(message).or_default().push(name);
            named
        });

    let rows = in_list(SOURCE, ")")
        .build()
        .fetch_all(write.connection())
        .await?;
    rows.iter()
        .map(|row| {
            let key: Vec<u8> = row.try_get("id")?;
            let from = codec::sender_from(row.try_get("from_name")?, row.try_get("from_email")?)
                .map_err(unreadable("message sender"))?;
            let body: Option<String> = row.try_get("body_text")?;
            // A message with no recipient, or no named attachment, has no entry.
            let (to, cc) = recipients.remove(&key).unwrap_or_default();
            let names: Vec<&str> = names
                .get(&key)
                .map_or_else(Vec::new, |names| names.iter().map(String::as_str).collect());
            let text = message_index(
                &row.try_get::<String, _>("subject")?,
                from.as_ref(),
                &to,
                &cc,
                body.as_deref(),
                &names,
            );
            Ok((row.try_get("rowid")?, text))
        })
        .collect()
}

/// Drops these messages from the index. Called while they are still held, because the index is
/// keyed by a row id the message row alone knows; a message that is not held is skipped.
pub(crate) async fn forget(write: &mut Write, ids: &[MessageId]) -> Result<(), StoreError> {
    for id in ids {
        sqlx::query(FORGET)
            .bind(codec::id_blob(id.as_uuid()))
            .execute(write.connection())
            .await?;
    }
    Ok(())
}

/// Drops every message of an account from the index, for the removal of the account, which
/// takes its messages with it.
pub(crate) async fn forget_account(
    write: &mut Write,
    account: &mail_domain::AccountId,
) -> Result<(), StoreError> {
    sqlx::query(FORGET_ACCOUNT)
        .bind(account.as_str())
        .execute(write.connection())
        .await?;
    Ok(())
}

/// The threads that match `filter` in `scope`, newest first, a page at a time. A saved view's
/// list and a search are this: the filter says what, and a [`Filter::Text`] in it is answered by
/// the index. `now` resolves the filter's relative dates and its snooze.
pub async fn search(
    reads: &mut impl Reads,
    filter: &Filter,
    scope: &Scope,
    now: Timestamp,
    page: &PageReq,
) -> Result<Page<ThreadRow>, StoreError> {
    let mut builder = page_builder(filter, scope, now, page, "")?;
    let rows = builder.build().fetch_all(reads.connection()).await?;
    let mut items = rows.iter().map(row_of).collect::<Result<Vec<_>, _>>()?;
    let limit = usize::try_from(page.limit).unwrap_or(usize::MAX);
    let next = if items.len() > limit {
        items.truncate(limit);
        items.last().map(cursor_of)
    } else {
        None
    };
    Ok(Page { items, next })
}

/// The statement of [`search`], behind `prefix` (empty, or `EXPLAIN QUERY PLAN ` for a test that
/// asks how it runs).
pub(crate) fn page_builder(
    filter: &Filter,
    scope: &Scope,
    now: Timestamp,
    page: &PageReq,
    prefix: &'static str,
) -> Result<QueryBuilder<Sqlite>, StoreError> {
    let mut builder = QueryBuilder::<Sqlite>::new(prefix);
    builder.push(ROW_HEAD);
    builder.push(" WHERE 1 = 1");
    push_scope(&mut builder, scope, false);
    builder.push(" AND ");
    crate::filter::push(&mut builder, filter, now);
    if let Some(after) = &page.after {
        let (date, id) = after_of(after)?;
        builder
            .push(" AND (t.last_date, t.id) < (")
            .push_bind(date)
            .push(", ")
            .push_bind(id)
            .push(")");
    }
    builder.push(" ORDER BY t.last_date DESC, t.id DESC LIMIT ");
    // One more than the page, which says whether another page follows without a second query.
    builder.push_bind(i64::from(page.limit) + 1);
    Ok(builder)
}

/// Between the values of a cursor.
const SEPARATOR: char = '\u{1f}';

/// The position after `last`: its date, then its id.
fn cursor_of(last: &ThreadRow) -> Cursor {
    Cursor(format!(
        "{}{SEPARATOR}{}",
        codec::millis(last.last_date),
        last.id.as_uuid().simple()
    ))
}

fn after_of(cursor: &Cursor) -> Result<(i64, Vec<u8>), StoreError> {
    let bad = || {
        unreadable("cursor")(DecodeError::Word {
            kind: "cursor",
            word: cursor.0.clone(),
        })
    };
    let (date, id) = cursor.0.split_once(SEPARATOR).ok_or_else(bad)?;
    let date = date.parse().map_err(|_| bad())?;
    let id = Uuid::parse_str(id).map_err(|_| bad())?;
    Ok((date, codec::id_blob(&id)))
}

/// The best `k` of the threads in `window` by how well they answer the text clauses of
/// `filter`, best first, each with its score (higher is better).
///
/// `window` is threads a [`search`] already listed: only their messages are scored, so the work
/// is bounded by the window and not by how many messages a common word is in. A thread of the
/// window that no text clause hits (one a non-text branch of an `Or` kept) has no score and is
/// not a hit, and a filter with no text clause has no hits at all. A thread of the window that
/// is not held is left out.
pub async fn top_hits(
    reads: &mut impl Reads,
    filter: &Filter,
    k: usize,
    window: &[ThreadId],
) -> Result<Vec<(ThreadRow, f64)>, StoreError> {
    let needles = needles(filter);
    if needles.is_empty() || k == 0 || window.is_empty() {
        return Ok(Vec::new());
    }
    let against = needles.join(" OR ");
    let mut scores: Vec<(ThreadId, f64)> = Vec::new();
    for chunk in window.chunks(IN_LIST) {
        // The match drives, walking the doclists, and the window only filters it. The unary `+`
        // keeps that filter from the index's planner: offered a row id constraint as well, it
        // would answer by row id, which is no full-text query and has no score.
        let mut query = QueryBuilder::<Sqlite>::new(
            "WITH candidates AS MATERIALIZED (\
               SELECT m.rowid AS rowid, m.thread AS thread FROM message m WHERE m.thread IN (",
        );
        push_ids(&mut query, chunk);
        query
            .push(
                ")), scored AS MATERIALIZED (\
                   SELECT candidates.thread AS thread, bm25(message_fts) AS score \
                   FROM message_fts JOIN candidates ON candidates.rowid = +message_fts.rowid \
                   WHERE message_fts MATCH ",
            )
            .push_bind(against.clone())
            .push(") SELECT thread, -MIN(score) AS relevance FROM scored GROUP BY thread");
        for row in query.build().fetch_all(reads.connection()).await? {
            scores.push((
                crate::thread::thread_id(&row.try_get::<Vec<u8>, _>("thread")?)?,
                row.try_get("relevance")?,
            ));
        }
    }
    let ids: Vec<ThreadId> = scores.iter().map(|(id, _)| *id).collect();
    let mut rows: HashMap<ThreadId, ThreadRow> = crate::thread::get_many(reads, &ids)
        .await?
        .into_iter()
        .map(|row| (row.id, row))
        .collect();
    let mut hits: Vec<(ThreadRow, f64)> = scores
        .into_iter()
        .filter_map(|(id, score)| rows.remove(&id).map(|row| (row, score)))
        .collect();
    // Best first; equally good, the newest; the id settles what is left.
    hits.sort_by(|(a, x), (b, y)| {
        y.total_cmp(x)
            .then_with(|| b.last_date.cmp(&a.last_date))
            .then_with(|| b.id.cmp(&a.id))
    });
    hits.truncate(k);
    Ok(hits)
}

/// What a result shows of a message: a snippet of its text around the first of `terms` and where
/// the terms fall in it, from the text the store holds. `None` when the message is not held, has
/// no text yet, or none of the terms is in it.
pub async fn highlight(
    reads: &mut impl Reads,
    message: MessageId,
    terms: &[String],
) -> Result<Option<Hit>, StoreError> {
    let text: Option<Option<String>> = sqlx::query_scalar(BODY)
        .bind(codec::id_blob(message.as_uuid()))
        .fetch_optional(reads.connection())
        .await?;
    Ok(text.flatten().and_then(|text| hit(&text, terms)))
}

/// The words of `filter`'s text clauses that a result is found by, as the index holds them:
/// what [`highlight`] marks. A clause under a `Not` is not one a result is found by.
pub fn words(filter: &Filter) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for clause in positive_texts(filter) {
        let (TextMatch::Contains(raw) | TextMatch::Exact(raw)) = clause;
        for word in search_tokens(raw) {
            if !words.contains(&word) {
                words.push(word);
            }
        }
    }
    words
}

/// The text clauses of `filter` that a thread is found by: those not under a `Not`.
fn positive_texts(filter: &Filter) -> Vec<&TextMatch> {
    fn collect<'a>(filter: &'a Filter, negated: bool, out: &mut Vec<&'a TextMatch>) {
        match filter {
            Filter::And(children) | Filter::Or(children) => {
                for child in children {
                    collect(child, negated, out);
                }
            }
            Filter::Not(inner) => collect(inner, !negated, out),
            Filter::Text(clause) if !negated => out.push(clause),
            _ => {}
        }
    }
    let mut out = Vec::new();
    collect(filter, false, &mut out);
    out
}

/// Every `MATCH` argument of the positive text clauses of `filter`, each once.
fn needles(filter: &Filter) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for clause in positive_texts(filter) {
        for arg in match_args(clause) {
            if !out.contains(&arg) {
                out.push(arg);
            }
        }
    }
    out
}

/// The `MATCH` arguments of one text clause: one quoted term for each token of a
/// [`TextMatch::Contains`], and the tokens as one quoted phrase for a [`TextMatch::Exact`].
/// Empty when the needle has no tokens, which no query can ask for.
fn match_args(clause: &TextMatch) -> Vec<String> {
    let (TextMatch::Contains(raw) | TextMatch::Exact(raw)) = clause;
    let tokens = search_tokens(raw);
    if tokens.is_empty() {
        return Vec::new();
    }
    match clause {
        TextMatch::Contains(_) => tokens.iter().map(|token| quoted(token)).collect(),
        TextMatch::Exact(_) => vec![quoted(&tokens.join(" "))],
    }
}

/// `text` as one FTS5 string, so that `OR`, `NEAR`, `*`, `^` and `-` in it are data. Search
/// tokens hold no quote, since a quote separates words, but one is doubled anyway: that is the
/// escape, and the last line between a needle and the query syntax.
fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('"', "\"\""))
}

/// Pushes the condition that `clause` holds of the thread `t`: every token of a
/// [`TextMatch::Contains`] occurs somewhere in the thread's messages, and a [`TextMatch::Exact`]
/// phrase occurs in one of them. A clause with no tokens holds of nothing.
pub(crate) fn push_text(builder: &mut QueryBuilder<Sqlite>, clause: &TextMatch) {
    let args = match_args(clause);
    if args.is_empty() {
        builder.push("(1 = 0)");
        return;
    }
    // One `MATCH` for each argument, joined by `AND` outside it: inside one `MATCH`, `a AND b`
    // would want both on the same message, and a thread is searched as one text. Each is a
    // set of threads found once (it names no outer row), not a probe for every thread.
    builder.push("(");
    for (at, arg) in args.into_iter().enumerate() {
        if at > 0 {
            builder.push(" AND ");
        }
        builder
            .push(
                "t.id IN (SELECT x.thread FROM message x WHERE x.rowid IN \
                 (SELECT rowid FROM message_fts WHERE message_fts MATCH ",
            )
            .push_bind(arg)
            .push("))");
    }
    builder.push(")");
}
