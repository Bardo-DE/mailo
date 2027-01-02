//! A [`Filter`] as SQL: the predicate a thread list is cut by, for a saved view and for a search.
//!
//! The predicate is over the relational columns: the thread's own (`t`) and its newest message
//! (`n`), which is what the list statement already joins. It reads no JSON and probes no count,
//! and every clause is true or false, never NULL, so a `Not` of one is the other. The mailing
//! list is the exception, which a message may say nothing of: a `Not` is pushed down to the
//! clauses ([`push_not`]) so that such a thread matches neither way.
//!
//! The pure [`Filter::fit`] says what each clause means; the parity test of this module holds the
//! SQL to it over random filters and messages.
//!
//! Where the SQL answers more than `fit`: `To` and `Cc` match any name a recipient was addressed
//! under in any message, where a thread summary keeps the first name it saw for an address.

use jiff::Timestamp;
use mail_domain::{FileNameMatch, Filter, ReadState, Star, TextMatch};
use sqlx::{QueryBuilder, Sqlite};

use crate::codec::{self, Word};
use crate::search::push_text;
use crate::thread::{Place, Scope, push_scope};
use crate::{Reads, StoreError};

#[cfg(test)]
mod tests;

/// Whether the message `x` is filed as one of the places the server holds it is filed: its role
/// is what a folder of one of its addresses files it as (`INBOX` in any ASCII case, else the
/// folder's role, else the archive).
macro_rules! filed_as_held {
    () => {
        "(EXISTS (SELECT 1 FROM remote_imap h JOIN folder hf ON hf.id = h.folder \
           WHERE h.message = x.id AND x.role = CASE WHEN upper(hf.path) = 'INBOX' THEN 'inbox' \
           ELSE coalesce(hf.role, 'archive') END) \
         OR EXISTS (SELECT 1 FROM remote_graph h JOIN folder hf ON hf.id = h.folder \
           WHERE h.message = x.id AND x.role = CASE WHEN upper(hf.path) = 'INBOX' THEN 'inbox' \
           ELSE coalesce(hf.role, 'archive') END))"
    };
}

/// Whether a move of the message `x` into a folder other than `$folder` is queued.
macro_rules! not_moving_away {
    ($folder:literal) => {
        concat!(
            "NOT EXISTS (SELECT 1 FROM pending_change p JOIN outbox o ON o.id = p.outbox \
               WHERE p.message = x.id AND o.kind = 'file' AND o.folder <> ",
            $folder,
            ")"
        )
    };
}

/// The messages held in a folder, by an IMAP address, that are filed as held and not moving away;
/// followed by the account and the path.
const IN_FOLDER_IMAP: &str = "SELECT x.thread FROM folder f \
     JOIN remote_imap r ON r.folder = f.id JOIN message x ON x.id = r.message WHERE f.account = ";
/// The same by a Graph address.
const IN_FOLDER_GRAPH: &str = "SELECT x.thread FROM folder f \
     JOIN remote_graph r ON r.folder = f.id JOIN message x ON x.id = r.message WHERE f.account = ";
/// The messages a queued copy is putting in a folder: listed there until the server answers.
const IN_FOLDER_COPY: &str = "SELECT x.thread FROM folder f \
     JOIN outbox r ON r.folder = f.id AND r.kind = 'copy' \
     JOIN pending_change q ON q.outbox = r.id JOIN message x ON x.id = q.message \
     WHERE f.account = ";
/// The messages a queued move is taking to a folder, listed there until the server answers unless
/// they have been filed somewhere else since; followed by the account and the path.
const IN_FOLDER_MOVE: &str = "SELECT x.thread FROM folder f \
     JOIN outbox r ON r.folder = f.id AND r.kind = 'file' \
     JOIN pending_change q ON q.outbox = r.id JOIN message x ON x.id = q.message \
     AND x.role = CASE WHEN upper(f.path) = 'INBOX' THEN 'inbox' \
     ELSE coalesce(f.role, 'archive') END \
     WHERE f.account = ";
/// What the first three hold after the path: filed as held, and not moving away.
const IN_FOLDER_TAIL: &str = concat!(
    " AND ",
    filed_as_held!(),
    " AND ",
    not_moving_away!("r.folder")
);
/// What a move into the folder holds after the path: no other move is queued.
const MOVED_TAIL: &str = concat!(" AND ", not_moving_away!("r.folder"));

/// Pushes `filter` as one SQL condition over the thread `t` and its newest message `n`, as
/// [`crate::thread`]'s list statement names them. `now` resolves what is relative to it: the
/// days of `NewerThan` and `OlderThan`, and whether a snooze is due.
pub(crate) fn push(builder: &mut QueryBuilder<Sqlite>, filter: &Filter, now: Timestamp) {
    match filter {
        Filter::All => {
            builder.push("(1 = 1)");
        }
        Filter::Nothing | Filter::Category(_) => {
            // Nothing held says which tab Gmail put a message in.
            builder.push("(1 = 0)");
        }
        Filter::And(children) => group(builder, children, " AND ", "(1 = 1)", now, push),
        Filter::Or(children) => group(builder, children, " OR ", "(1 = 0)", now, push),
        Filter::Not(inner) => push_not(builder, inner, now),
        Filter::MailingList => {
            builder.push("(t.id IN (SELECT thread FROM message WHERE via_list = 1))");
        }
        Filter::Account(account) => {
            builder
                .push("(t.account = ")
                .push_bind(account.as_str().to_owned())
                .push(")");
        }
        Filter::InMailbox(role) => {
            builder
                .push("(t.id IN (SELECT thread FROM thread_role WHERE role = ")
                .push_bind(role.word())
                .push("))");
        }
        Filter::Read(ReadState::Read) => {
            builder.push("(t.unread_count = 0)");
        }
        Filter::Read(ReadState::Unread) => {
            builder.push("(t.unread_count > 0)");
        }
        Filter::Starred(Star::Starred) => {
            builder.push("(t.starred_count > 0)");
        }
        Filter::Starred(Star::Unstarred) => {
            builder.push("(t.starred_count = 0)");
        }
        Filter::HasLabel(label) => {
            builder
                .push("(t.id IN (SELECT thread FROM thread_label WHERE label = ")
                .push_bind(codec::id_blob(label.as_uuid()))
                .push("))");
        }
        Filter::InFolder(folder) => {
            builder.push("(t.id IN (");
            let heads = [
                (IN_FOLDER_IMAP, IN_FOLDER_TAIL),
                (IN_FOLDER_GRAPH, IN_FOLDER_TAIL),
                (IN_FOLDER_COPY, IN_FOLDER_TAIL),
                (IN_FOLDER_MOVE, MOVED_TAIL),
            ];
            for (at, (head, tail)) in heads.into_iter().enumerate() {
                if at > 0 {
                    builder.push(" UNION ");
                }
                builder
                    .push(head)
                    .push_bind(folder.account.as_str().to_owned())
                    .push(" AND f.path = ")
                    .push_bind(folder.path.clone())
                    .push(tail);
            }
            builder.push("))");
        }
        Filter::From(clause) => {
            builder.push("(n.from_email IS NOT NULL AND ");
            address_like(builder, "n.from_email", "n.from_name", clause);
            builder.push(")");
        }
        Filter::FromAddress(email) => {
            // The newest sender is one of the thread's senders, so the senders are all to ask.
            builder
                .push("(EXISTS (SELECT 1 FROM message x WHERE x.thread = t.id AND lower(x.from_email) = lower(")
                .push_bind(email.as_str().to_owned())
                .push(")))");
        }
        Filter::Vip => {
            builder.push(
                "(EXISTS (SELECT 1 FROM message x JOIN vip v ON v.address = lower(x.from_email) \
                 WHERE x.thread = t.id))",
            );
        }
        Filter::To(clause) => recipients(builder, "a.kind IN ('to', 'cc')", clause),
        Filter::Cc(clause) => recipients(builder, "a.kind = 'cc'", clause),
        Filter::Subject(clause) => {
            builder.push("(");
            like(builder, "t.subject", clause);
            builder.push(")");
        }
        Filter::Text(clause) => push_text(builder, clause),
        Filter::Date(range) => {
            let mut bounds = Vec::new();
            if let Some(from) = range.from {
                bounds.push((" >= ", codec::millis_ceil(from)));
            }
            if let Some(to) = range.to {
                bounds.push((" < ", codec::millis_ceil(to)));
            }
            builder.push("(1 = 1");
            for (operator, millis) in bounds {
                builder
                    .push(" AND t.last_date")
                    .push(operator)
                    .push_bind(millis);
            }
            builder.push(")");
        }
        Filter::NewerThan(_) | Filter::OlderThan(_) => push(builder, &filter.at(now), now),
        Filter::HasAttachment => {
            builder.push("(t.attached_count > 0)");
        }
        Filter::FileName(name) => {
            // An unnamed part's name is the empty one, as the pure filter reads it.
            builder
                .push(
                    "(EXISTS (SELECT 1 FROM message x JOIN attachment a ON a.message = x.id \
                     WHERE x.thread = t.id AND coalesce(a.name, '') LIKE ",
                )
                .push_bind(match name {
                    FileNameMatch::Contains(needle) => {
                        pattern(&TextMatch::Contains(needle.clone()))
                    }
                    FileNameMatch::Extension(extension) => {
                        format!("%.{}", pattern(&TextMatch::Exact(extension.clone())))
                    }
                })
                .push(" ESCAPE '\\'))");
        }
        Filter::Snoozed => {
            builder.push("(t.snoozed_until IS NOT NULL)");
        }
        Filter::SnoozeDue => {
            builder
                .push("(t.snoozed_until IS NOT NULL AND t.snoozed_until <= ")
                .push_bind(codec::millis_floor(now))
                .push(")");
        }
        Filter::Pinned => {
            builder.push("(t.pin_rank IS NOT NULL)");
        }
        Filter::Muted => {
            builder.push("(t.muted = 1)");
        }
        // `flag_hue` is NULL while nothing is starred; said first, so the negation has no third
        // value.
        Filter::Flag(hue) => {
            builder
                .push("(t.starred_count > 0 AND t.flag_hue IS NOT NULL AND t.flag_hue = ")
                .push_bind(hue.as_str())
                .push(")");
        }
        // Found once, from the index of sizes, not asked of each thread.
        Filter::Larger(bytes) => {
            builder
                .push("(t.id IN (SELECT thread FROM message WHERE size > ")
                .push_bind(codec::int_of(*bytes))
                .push("))");
        }
        Filter::Smaller(bytes) => {
            builder
                .push("(t.id IN (SELECT thread FROM message WHERE size < ")
                .push_bind(codec::int_of(*bytes))
                .push("))");
        }
    }
}

/// Pushes the condition that a thread is known not to match `filter`, as [`Filter::fit`] answers
/// its `Not`: every clause's opposite but the mailing list's, which also leaves out a thread with
/// a message of unknown origin.
fn push_not(builder: &mut QueryBuilder<Sqlite>, filter: &Filter, now: Timestamp) {
    match filter {
        Filter::And(children) => group(builder, children, " OR ", "(1 = 0)", now, push_not),
        Filter::Or(children) => group(builder, children, " AND ", "(1 = 1)", now, push_not),
        Filter::Not(inner) => push(builder, inner, now),
        Filter::MailingList => {
            builder.push(
                "(NOT EXISTS (SELECT 1 FROM message x WHERE x.thread = t.id \
                 AND (x.via_list IS NULL OR x.via_list = 1)))",
            );
        }
        other => {
            builder.push("(NOT ");
            push(builder, other, now);
            builder.push(")");
        }
    }
}

fn group(
    builder: &mut QueryBuilder<Sqlite>,
    children: &[Filter],
    operator: &str,
    empty: &str,
    now: Timestamp,
    each: fn(&mut QueryBuilder<Sqlite>, &Filter, Timestamp),
) {
    if children.is_empty() {
        builder.push(empty);
        return;
    }
    builder.push("(");
    for (at, child) in children.iter().enumerate() {
        if at > 0 {
            builder.push(operator);
        }
        each(builder, child, now);
    }
    builder.push(")");
}

/// A recipient of one of the thread's messages, of the kinds `kinds` names, whose address or name
/// fits `clause`.
fn recipients(builder: &mut QueryBuilder<Sqlite>, kinds: &str, clause: &TextMatch) {
    builder.push(
        "(EXISTS (SELECT 1 FROM message x JOIN message_address a ON a.message = x.id \
         WHERE x.thread = t.id AND ",
    );
    builder.push(kinds).push(" AND ");
    address_like(builder, "a.email", "a.name", clause);
    builder.push("))");
}

/// `column LIKE pattern`, the pattern bound, with a backslash to escape the wildcards.
fn like(builder: &mut QueryBuilder<Sqlite>, column: &str, clause: &TextMatch) {
    builder
        .push(column)
        .push(" LIKE ")
        .push_bind(pattern(clause))
        .push(" ESCAPE '\\'");
}

/// The address fits, or the name does. A person with no name has nothing to fit: the name column
/// is asked only when there is one, so no clause is NULL.
fn address_like(builder: &mut QueryBuilder<Sqlite>, email: &str, name: &str, clause: &TextMatch) {
    builder.push("(");
    like(builder, email, clause);
    builder.push(" OR (").push(name).push(" IS NOT NULL AND ");
    like(builder, name, clause);
    builder.push("))");
}

/// The pattern of a clause: the needle anywhere in the value, or the whole value. `%`, `_` and
/// `\` in the needle are themselves. `LIKE` folds ASCII case only, as the pure filter does.
fn pattern(clause: &TextMatch) -> String {
    let escaped = |needle: &str| {
        let mut out = String::with_capacity(needle.len());
        for ch in needle.chars() {
            if matches!(ch, '\\' | '%' | '_') {
                out.push('\\');
            }
            out.push(ch);
        }
        out
    };
    match clause {
        TextMatch::Contains(needle) => format!("%{}%", escaped(needle)),
        TextMatch::Exact(needle) => escaped(needle),
    }
}

/// How many threads of `scope` match `filter`.
pub async fn count(
    reads: &mut impl Reads,
    filter: &Filter,
    scope: &Scope,
    now: Timestamp,
) -> Result<u64, StoreError> {
    let mut builder = QueryBuilder::<Sqlite>::new(
        "SELECT count(*) FROM thread t JOIN message n ON n.id = t.newest WHERE 1 = 1",
    );
    // A count reads every thread it counts, so the members of a place or a mailbox or label the
    // filter requires drive it.
    let from_members = !matches!(scope.place, Place::Everywhere) || requires_membership(filter);
    push_scope(&mut builder, scope, from_members);
    builder.push(" AND ");
    push(&mut builder, filter, now);
    let counted: i64 = builder
        .build_query_scalar()
        .fetch_one(reads.connection())
        .await?;
    codec::count_of(counted).map_err(codec::unreadable("thread count"))
}

/// Whether every thread `filter` selects is in a given mailbox or has a given label: it is such a
/// clause, or an `And` with one.
fn requires_membership(filter: &Filter) -> bool {
    match filter {
        Filter::InMailbox(_) | Filter::HasLabel(_) => true,
        Filter::And(clauses) => clauses.iter().any(requires_membership),
        _ => false,
    }
}
