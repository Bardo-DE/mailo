//! Compiling a [`Filter`] into SQL.
//!
//! This module and [`mail_domain::Filter::fit`] are **two implementations of one semantics**.
//! They will diverge, silently, and the symptom is "search quietly missed a message". The
//! defence is `tests/store/parity.rs`, which asserts `fit(f, ctx) == (id in sql(f))` over generated
//! filters and corpora. If that test is ever skipped or weakened, the bug ships.

use jiff::Timestamp;
use mail_domain::{DateRange, Filter, TextMatch};
use serde::Serialize;

mod fts;
pub(crate) use fts::{MATCH_PREDICATE, match_needles, message_index};

/// A bound parameter. Deliberately not `String`: binding is the only thing standing between a
/// subject line and SQL injection, so values never reach the query text.
#[derive(Debug, Clone, PartialEq)]
pub enum SqlValue {
    Text(String),
    Int(i64),
}

/// A compiled filter: one boolean expression, plus its parameters in positional order.
#[derive(Debug, Clone, PartialEq)]
pub struct SqlFilter {
    /// A SQL boolean expression referring to the alias `ts` (see [`compile`]). Always
    /// parenthesised, so it can be concatenated into a larger `WHERE` without precedence
    /// surprises.
    pub where_clause: String,
    pub params: Vec<SqlValue>,
}

/// Compile a filter to SQL.
///
/// **The alias contract**: the expression may reference exactly one table alias, `ts`, bound to
/// `thread_summary`. Anything needing per-message data — [`Filter::Text`] — must emit a
/// self-contained `EXISTS (...)` correlated on `ts.thread`, so the caller never has to manage
/// joins and two compiled filters always compose under `AND`/`OR`. [`Filter::HasLabel`] reads
/// `ts.labels`, which is already the union over the thread.
///
/// `now` resolves [`Filter::SnoozeDue`]; it is never read from the clock here.
pub fn compile(filter: &Filter, now: Timestamp) -> SqlFilter {
    compile_knowing(filter, now, &|_| false)
}

/// A mailbox or a label, as [`compile_knowing`] is asked about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Member<'a> {
    /// A mailbox, by its role's name.
    Mailbox(&'a str),
    /// A label, by its id.
    Label(&'a str),
}

/// The most threads a mailbox or a label can be in and still be where a list starts from, when
/// [`compile_knowing`] is asked. Past it the date order is the better start: a page of a mailbox
/// that big is found in the first rows of it, and sorting its members would cost all of them.
pub const FEW_TO_LIST: i64 = 500;

/// The same for a count, which has no page to stop at and so reads every thread it counts:
/// starting from the members costs one lookup apiece, where walking the summaries costs a probe
/// of the membership for each of them, members or not. Measured to cross at about five thousand
/// of forty thousand.
pub const FEW_TO_COUNT: i64 = 5_000;

/// [`compile`], told which mailboxes and labels hold few enough threads (`few`: see
/// [`FEW_TO_LIST`] and [`FEW_TO_COUNT`]) to be where the search starts.
///
/// SQLite keeps no count per value, so it cannot tell Drafts from the Inbox and starts from the
/// order of the list either way, walking every summary until the page is full: right for the
/// Inbox, and for Drafts a walk of the whole store. For a member that few threads are in the
/// membership index is searched first instead, and the summaries are found from what it holds.
pub fn compile_knowing(
    filter: &Filter,
    now: Timestamp,
    few: &dyn Fn(Member<'_>) -> bool,
) -> SqlFilter {
    let mut params = Vec::new();
    let where_clause = predicate(filter, now, &mut params, few);
    SqlFilter {
        where_clause,
        params,
    }
}

fn predicate(
    filter: &Filter,
    now: Timestamp,
    params: &mut Vec<SqlValue>,
    few: &dyn Fn(Member<'_>) -> bool,
) -> String {
    match filter {
        Filter::All => "(1=1)".to_owned(),
        Filter::Nothing => "(1=0)".to_owned(),
        Filter::And(children) => combine(children, "AND", "(1=1)", now, params, few),
        Filter::Or(children) => combine(children, "OR", "(1=0)", now, params, few),
        Filter::Not(inner) => {
            let child = predicate(inner, now, params, few);
            format!("(NOT {child})")
        }
        Filter::Account(id) => {
            params.push(SqlValue::Text(id.to_string()));
            "(ts.account = ?)".to_owned()
        }
        Filter::InMailbox(role) => {
            params.push(SqlValue::Text(role.as_str().to_owned()));
            if few(Member::Mailbox(role.as_str())) {
                "(ts.thread IN (SELECT tm.thread FROM thread_mailbox tm WHERE tm.mailbox = ?))"
            } else {
                "(EXISTS (SELECT 1 FROM thread_mailbox tm \
                    WHERE tm.thread = ts.thread AND tm.mailbox = ?))"
            }
            .to_owned()
        }
        Filter::Read(state) => {
            params.push(SqlValue::Text(stored_json(state)));
            "(ts.read = ?)".to_owned()
        }
        Filter::Starred(star) => {
            params.push(SqlValue::Text(stored_json(star)));
            "(ts.star = ?)".to_owned()
        }
        Filter::HasLabel(id) => {
            let label = id.to_string();
            params.push(SqlValue::Text(label.clone()));
            if few(Member::Label(&label)) {
                "(ts.thread IN (SELECT tl.thread FROM thread_label tl WHERE tl.label = ?))"
            } else {
                "(EXISTS (SELECT 1 FROM thread_label tl \
                    WHERE tl.thread = ts.thread AND tl.label = ?))"
            }
            .to_owned()
        }
        // Uncorrelated, for the reason `fts::predicate` gives: the subquery names no outer row,
        // so SQLite runs it once — a search of `remote_map_identity` on its leading
        // `(account, mailbox)` columns, then each message by primary key — and tests each
        // thread against the result, rather than probing `remote_map` once per thread.
        Filter::InFolder(mailbox) => {
            for _ in 0..2 {
                params.push(SqlValue::Text(mailbox.account.to_string()));
                params.push(SqlValue::Text(mailbox.path.clone()));
            }
            format!("(ts.thread IN ({IN_FOLDER} UNION {COPYING_IN}))")
        }
        // A thread whose newest message has no sender holds an empty address, and matches no
        // `From`, as `Filter::fit` has it.
        Filter::From(m) => format!(
            "(ts.from_email <> '' AND {})",
            like_either("ts.from_email", "ts.from_name", m, params)
        ),
        // The address alone, exactly: `lower` is ASCII-only as `eq_ignore_ascii_case` is. Against
        // the newest sender and every sender the thread has had (`ts.participants`).
        Filter::FromAddress(email) => {
            params.push(SqlValue::Text(email.to_string()));
            params.push(SqlValue::Text(email.to_string()));
            format!("({SENT_BY})")
        }
        // The VIP list as the `vips` table holds it when the query runs (addresses lower-cased
        // as the book keeps them), so a saved view and a rule follow the list as it changes.
        Filter::Vip => "(EXISTS (SELECT 1 FROM vips v WHERE lower(ts.from_email) = v.address \
             OR EXISTS (SELECT 1 FROM json_each(ts.participants) p \
                 WHERE lower(json_extract(p.value, '$.email')) = v.address)))"
            .to_owned(),
        Filter::Cc(m) => {
            let pattern = like_pattern(m);
            params.push(SqlValue::Text(pattern.clone()));
            params.push(SqlValue::Text(pattern));
            // Uncorrelated with `ts`, as the size clauses are: the threads with a message
            // copied to an address that fits, found once.
            format!(
                "(ts.thread IN (SELECT m.thread FROM messages m, \
                 json_each(m.recipients, '$.cc') c WHERE \
                 json_extract(c.value, '$.email') {LIKE} OR json_extract(c.value, '$.name') {LIKE}))"
            )
        }
        Filter::To(m) => {
            let pattern = like_pattern(m);
            params.push(SqlValue::Text(pattern.clone()));
            params.push(SqlValue::Text(pattern));
            format!(
                "(EXISTS (SELECT 1 FROM json_each(ts.recipients) WHERE \
                 json_extract(value, '$.email') {LIKE} OR json_extract(value, '$.name') {LIKE}))"
            )
        }
        Filter::Subject(m) => {
            params.push(SqlValue::Text(like_pattern(m)));
            format!("(ts.subject {LIKE})")
        }
        Filter::Text(m) => fts::predicate(m, params),
        Filter::Date(range) => date_predicate(range, params),
        Filter::NewerThan(_) | Filter::OlderThan(_) => predicate(&filter.at(now), now, params, few),
        // `Attachments::None` is `{"kind":"none"}`; `Present` carries a count under `v`.
        Filter::HasAttachment => {
            params.push(SqlValue::Text("none".to_owned()));
            "(json_extract(ts.attachments, '$.kind') != ?)".to_owned()
        }
        // `Snooze::Until` is the only form with a wake-up instant.
        Filter::Snoozed => {
            params.push(SqlValue::Text("until".to_owned()));
            "(json_extract(ts.snooze, '$.kind') = ?)".to_owned()
        }
        // Held nowhere, as `Filter::fit` says: false.
        Filter::Category(_) => "(1=0)".to_owned(),
        Filter::SnoozeDue => snooze_due(now, params),
        // `Pin::Rank` is the pinned form; `Unpinned` has no rank.
        Filter::Pinned => {
            params.push(SqlValue::Text("rank".to_owned()));
            "(json_extract(ts.pin, '$.kind') = ?)".to_owned()
        }
        Filter::Larger(bytes) => {
            params.push(SqlValue::Int(clamped(*bytes)));
            "(ts.thread IN (SELECT m.thread FROM messages m WHERE m.size > ?))".to_owned()
        }
        Filter::Smaller(bytes) => {
            params.push(SqlValue::Int(clamped(*bytes)));
            "(ts.thread IN (SELECT m.thread FROM messages m WHERE m.size < ?))".to_owned()
        }
    }
}

/// Whether the address bound twice is the thread's newest sender or one of its senders, for
/// [`Filter::FromAddress`].
const SENT_BY: &str = "lower(ts.from_email) = lower(?) OR EXISTS (SELECT 1 \
     FROM json_each(ts.participants) p WHERE lower(json_extract(p.value, '$.email')) = lower(?))";

/// A size as SQLite's integers hold it: nothing anyone types is past `i64::MAX`, and one that
/// were would compare as the largest there is.
fn clamped(bytes: u64) -> i64 {
    i64::try_from(bytes).unwrap_or(i64::MAX)
}

/// The threads with a message held in one mailbox and still filed there, for
/// [`Filter::InFolder`]. Binds the account, then the path exactly as `remote_map.mailbox` holds
/// it (decoded from modified UTF-7).
///
/// The three conditions `Placed::filed_here` states, in SQL:
///
/// - an address there;
/// - the message's role is what `FolderRoles::filed_as` gives the path of **any** of its
///   addresses: `inbox` for `INBOX` in any ASCII case (SQLite's `upper` folds ASCII only, as
///   `eq_ignore_ascii_case` does), else the role of the first entry for the exact path in the
///   account's reported `folders`, else `archive`;
/// - no queued `ProtoOp::File` pending on the message into a folder other than this one.
///
/// Addresses are server truth and are never moved ahead of the server. So a move from one
/// folder into another, once the server has confirmed it (its pending row is gone) and before
/// the next sync of the old folder has seen the message leave, lists the message in the old
/// folder again: its address there is still held, and a user folder's role is `archive` either
/// side of the move. The next sync of that folder removes the address and the row with it.
/// A move out of the inbox does not do this, because the role changes with it.
const IN_FOLDER: &str = "SELECT m.thread FROM remote_map r \
     JOIN messages m ON m.id = r.message \
     WHERE r.account = ? AND r.mailbox = ? \
     AND EXISTS (SELECT 1 FROM remote_map h WHERE h.message = m.id \
         AND json_extract(m.mailbox, '$') = CASE \
             WHEN upper(h.mailbox) = 'INBOX' THEN 'inbox' \
             ELSE COALESCE((SELECT json_extract(f.value, '$[1]') \
                 FROM account_caps c, json_each(c.caps, '$.folders') f \
                 WHERE c.account = h.account AND json_extract(f.value, '$[0]') = h.mailbox \
                 ORDER BY f.key LIMIT 1), 'archive') END) \
     AND NOT EXISTS (SELECT 1 FROM pending_changes p JOIN outbox o ON o.id = p.outbox \
         WHERE p.message = m.id AND json_extract(o.op, '$.kind') = 'file' \
         AND json_extract(o.op, '$.v.folder') <> r.mailbox)";

/// The threads with a message a queued copy is putting in one mailbox, for [`Filter::InFolder`]
/// beside [`IN_FOLDER`]: the copy stands for an address there until the server answers
/// (`Placed::of_message_copied`). Binds the account, then the path, as `IN_FOLDER` does.
///
/// The other two conditions are `IN_FOLDER`'s, with the copy's folder where the address's
/// mailbox was: filed as one of the addresses the message has, and no move of it elsewhere
/// queued.
const COPYING_IN: &str = "SELECT m.thread FROM outbox k \
     JOIN pending_changes q ON q.outbox = k.id \
     JOIN messages m ON m.id = q.message \
     WHERE k.account = ? AND json_extract(k.op, '$.kind') = 'copy' \
     AND json_extract(k.op, '$.v.folder') = ? \
     AND EXISTS (SELECT 1 FROM remote_map h WHERE h.message = m.id \
         AND json_extract(m.mailbox, '$') = CASE \
             WHEN upper(h.mailbox) = 'INBOX' THEN 'inbox' \
             ELSE COALESCE((SELECT json_extract(f.value, '$[1]') \
                 FROM account_caps c, json_each(c.caps, '$.folders') f \
                 WHERE c.account = h.account AND json_extract(f.value, '$[0]') = h.mailbox \
                 ORDER BY f.key LIMIT 1), 'archive') END) \
     AND NOT EXISTS (SELECT 1 FROM pending_changes p JOIN outbox o ON o.id = p.outbox \
         WHERE p.message = m.id AND json_extract(o.op, '$.kind') = 'file' \
         AND json_extract(o.op, '$.v.folder') <> json_extract(k.op, '$.v.folder'))";

fn combine(
    children: &[Filter],
    op: &str,
    empty: &str,
    now: Timestamp,
    params: &mut Vec<SqlValue>,
    few: &dyn Fn(Member<'_>) -> bool,
) -> String {
    if children.is_empty() {
        return empty.to_owned();
    }
    let mut clause = String::from("(");
    for (i, child) in children.iter().enumerate() {
        if i > 0 {
            clause.push(' ');
            clause.push_str(op);
            clause.push(' ');
        }
        clause.push_str(&predicate(child, now, params, few));
    }
    clause.push(')');
    clause
}

/// `sqlite::row::to_json` output. Fieldless enums are JSON strings, quotes included:
/// `ReadState::Read` is stored as `"read"`, not `read`.
fn stored_json<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).expect("fieldless domain enum serializes to JSON")
}

/// `LIKE ? ESCAPE '\'`. The escape character is one backslash; SQLite string literals do not
/// treat `\` as an escape, so this is not doubled again in SQL.
const LIKE: &str = concat!("LIKE ? ESCAPE '", '\\', "'");

/// Match either of two columns, at least one of which may be NULL.
///
/// `coalesce` is load-bearing, not defensive. SQL is three-valued: `NULL LIKE ?` is NULL, and
/// `NULL OR false` is NULL rather than false — which still excludes the row, so the bug is
/// invisible until the clause appears under `NOT`, where `NOT NULL` is also NULL and the row
/// disappears from *both* a filter and its negation. `Filter::fit` has no third value: an
/// absent display name simply does not match. Found by the parity proptest on
/// `Not(From(Contains(..)))` against a message whose sender had no display name.
fn like_either(left: &str, right: &str, m: &TextMatch, params: &mut Vec<SqlValue>) -> String {
    let pattern = like_pattern(m);
    params.push(SqlValue::Text(pattern.clone()));
    params.push(SqlValue::Text(pattern));
    format!("(coalesce({left}, '') {LIKE} OR coalesce({right}, '') {LIKE})")
}

/// Substring or whole-value pattern. `%`, `_` and `\` in the needle are literals — a search
/// for `50%` must not match every subject.
fn like_pattern(m: &TextMatch) -> String {
    match m {
        TextMatch::Contains(needle) => format!("%{}%", escape_like(needle)),
        TextMatch::Exact(needle) => escape_like(needle),
    }
}

fn escape_like(needle: &str) -> String {
    let mut out = String::with_capacity(needle.len());
    for ch in needle.chars() {
        if ch == '\\' || ch == '%' || ch == '_' {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Must match `sqlite::row::from_time` exactly, or a comparison here is against text written
/// in a different shape. Fixed nine-digit nanoseconds: a shorter RFC 3339 form does not sort
/// against that text, because `...06.000000000Z` is less than `...06Z`.
fn summary_timestamp(at: Timestamp) -> String {
    format!("{:.9}", at)
}

fn date_predicate(range: &DateRange, params: &mut Vec<SqlValue>) -> String {
    match (range.from, range.to) {
        (None, None) => "(1=1)".to_owned(),
        (Some(from), None) => {
            params.push(SqlValue::Text(summary_timestamp(from)));
            "(ts.last_date >= ?)".to_owned()
        }
        (None, Some(to)) => {
            params.push(SqlValue::Text(summary_timestamp(to)));
            "(ts.last_date < ?)".to_owned()
        }
        (Some(from), Some(to)) => {
            params.push(SqlValue::Text(summary_timestamp(from)));
            params.push(SqlValue::Text(summary_timestamp(to)));
            "(ts.last_date >= ? AND ts.last_date < ?)".to_owned()
        }
    }
}

fn snooze_due(now: Timestamp, params: &mut Vec<SqlValue>) -> String {
    params.push(SqlValue::Text("until".to_owned()));
    // Nine fractional digits, so the bound matches the padded column text below.
    params.push(SqlValue::Text(format!("{:.9}", now)));
    // A variable-width RFC 3339 form omits fractional seconds when they are zero
    // and drops trailing zeros otherwise. Those strings do not order: `...06.001Z` is
    // less than `...06Z` as text, but the instant is later. Pad both sides to nine digits
    // and compare that text. Years 0000–9999 then sort as `Timestamp` does. `rtrim` only
    // strips the `Z` suffix written above.
    r#"(json_extract(ts.snooze, '$.kind') = ? AND (
        SELECT CASE
            WHEN instr(t, '.') = 0 THEN t || '.000000000Z'
            ELSE substr(t, 1, instr(t, '.'))
                || substr(substr(t, instr(t, '.') + 1) || '000000000', 1, 9) || 'Z'
        END
        FROM (SELECT rtrim(json_extract(ts.snooze, '$.v'), 'Z') AS t)
    ) <= ?)"#
        .to_owned()
}
