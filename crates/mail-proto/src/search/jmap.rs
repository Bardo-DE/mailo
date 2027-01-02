//! A search as JMAP `Email/query` with a filter (RFC 8621 §4.4.1).
//!
//! JMAP's filter is a tree of `FilterOperator`s (`AND`, `OR`, `NOT`) over `FilterCondition`s, so
//! the query's own shape carries over whole. Each clause becomes the condition on the same field:
//! `from:` is `from`, `to:` is `to` or `cc`, a free word is `text` (From, To, Cc, Bcc, Subject and
//! the text body parts: the fields the store indexes, with Bcc beside them), `is:unread` is
//! `notKeyword: $seen`, a place is `inMailbox`. Dates are `after` and `before` on `receivedAt`,
//! the one date RFC 8621 filters on.
//!
//! Every query is also kept to the mailboxes this client follows, as a sync is: an email only in
//! Drafts or Junk is not held here, and one fetched for a search would be dropped by the next
//! sync as gone.

use super::{Asked, Unsaid, describe, each, kept_here, on_account, words};
use crate::jmap::{AttachmentNames, CYRUS_MAIL, Call, Mailboxes};
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::{
    FileNameMatch, Filter, JmapAccountId, JmapMailboxId, LabelId, ReadState, Star, TextMatch,
};
use serde_json::{Value, json};

/// What the translation needs to know about the account.
#[derive(Debug, Clone)]
pub struct JmapCtx<'a> {
    pub account: AccountId,
    pub mailboxes: &'a Mailboxes,
    /// Each label this client knows on the account, with its name: on JMAP, a mailbox's path.
    pub labels_named: &'a [(LabelId, String)],
    /// Whether the server's queries take `attachmentName` ([`crate::jmap::Session`]).
    pub attachment_names: AttachmentNames,
}

/// The capabilities a query of `filter` uses beside core and mail: Cyrus's, when it asks by an
/// attachment's name.
pub fn extensions(filter: &Filter) -> &'static [&'static str] {
    fn names_files(filter: &Filter) -> bool {
        match filter {
            Filter::FileName(_) => true,
            Filter::And(parts) | Filter::Or(parts) => parts.iter().any(names_files),
            Filter::Not(inner) => names_files(inner),
            _ => false,
        }
    }
    if names_files(filter) {
        &[CYRUS_MAIL]
    } else {
        &[]
    }
}

/// `filter` as an `Email/query` filter for this account, or what of it cannot be asked.
pub fn translate(filter: &Filter, ctx: &JmapCtx<'_>) -> Result<Asked<Value>, Unsaid> {
    match on_account(filter, ctx.account.clone()) {
        Filter::Nothing => Ok(Asked::Nothing),
        filter => condition(&filter, ctx).map(Asked::Ask),
    }
}

fn operator(name: &str, conditions: Vec<Value>) -> Value {
    json!({ "operator": name, "conditions": conditions })
}

fn condition(filter: &Filter, ctx: &JmapCtx<'_>) -> Result<Value, Unsaid> {
    let whole = |m: &TextMatch| match m {
        TextMatch::Contains(s) => Ok(s.clone()),
        TextMatch::Exact(_) => Err(Unsaid::one(format!(
            "{} as a whole value",
            describe(filter)
        ))),
    };
    let inside = |id: Option<&JmapMailboxId>, what: String| match id {
        Some(id) => Ok(json!({ "inMailbox": id })),
        None => Err(Unsaid::one(what)),
    };
    Ok(match filter {
        // An empty condition matches every email (RFC 8621 §4.4.1).
        Filter::All => json!({}),
        Filter::Nothing => operator("NOT", vec![json!({})]),
        Filter::And(parts) => operator("AND", each(parts, |p| condition(p, ctx))?),
        Filter::Or(parts) => operator("OR", each(parts, |p| condition(p, ctx))?),
        Filter::Not(inner) => operator("NOT", vec![condition(inner, ctx)?]),
        Filter::Read(ReadState::Read) => json!({ "hasKeyword": "$seen" }),
        Filter::Read(ReadState::Unread) => json!({ "notKeyword": "$seen" }),
        Filter::Starred(Star::Starred) => json!({ "hasKeyword": "$flagged" }),
        Filter::Starred(Star::Unstarred) => json!({ "notKeyword": "$flagged" }),
        Filter::From(m) => json!({ "from": whole(m)? }),
        Filter::FromAddress(email) => json!({ "from": email }),
        Filter::Cc(m) => json!({ "cc": whole(m)? }),
        Filter::To(m) => {
            let who = whole(m)?;
            operator("OR", vec![json!({ "to": who }), json!({ "cc": who })])
        }
        Filter::Subject(m) => json!({ "subject": whole(m)? }),
        Filter::Text(TextMatch::Contains(needle)) => operator(
            "AND",
            words(needle)
                .into_iter()
                .map(|w| json!({ "text": w }))
                .collect(),
        ),
        Filter::Text(TextMatch::Exact(phrase)) => json!({ "text": phrase }),
        Filter::HasAttachment => json!({ "hasAttachment": true }),
        // `header` with a name alone asks that the field be there (RFC 8621 §4.4.1).
        Filter::MailingList => operator(
            "OR",
            vec![
                json!({ "header": ["List-Id"] }),
                json!({ "header": ["List-Unsubscribe"] }),
            ],
        ),
        // Not in RFC 8621: Cyrus's extension, which Fastmail serves. The server matches the
        // words of a name, so an extension is asked as the word it is.
        Filter::FileName(name) => match ctx.attachment_names {
            AttachmentNames::Searchable => {
                let (FileNameMatch::Contains(value) | FileNameMatch::Extension(value)) = name;
                json!({ "attachmentName": value })
            }
            AttachmentNames::Unsearchable => {
                return Err(Unsaid::one(format!(
                    "{} (the server cannot search attachment names)",
                    describe(filter)
                )));
            }
        },
        // `minSize` is at least, `maxSize` under (RFC 8621 §4.4.1); the server's size is the
        // whole message's.
        Filter::Larger(bytes) => json!({ "minSize": bytes.saturating_add(1) }),
        Filter::Smaller(bytes) => json!({ "maxSize": bytes }),
        // Fixed against a clock before a server is asked (`Filter::at`).
        Filter::NewerThan(_) | Filter::OlderThan(_) => {
            return Err(Unsaid::one(
                "newer_than: / older_than: (not fixed to a date)".to_owned(),
            ));
        }
        Filter::Date(range) => {
            let mut out = serde_json::Map::new();
            let utc = |at: &Timestamp| format!("{:.0}", at);
            if let Some(from) = &range.from {
                out.insert("after".to_owned(), json!(utc(from)));
            }
            if let Some(to) = &range.to {
                out.insert("before".to_owned(), json!(utc(to)));
            }
            Value::Object(out)
        }
        Filter::InMailbox(role) => inside(
            ctx.mailboxes.id_for_role(*role),
            format!("{} (the server names no such mailbox)", describe(filter)),
        )?,
        Filter::InFolder(mailbox) => inside(
            ctx.mailboxes.id_for_path(&mailbox.path),
            format!("{} (the server no longer lists it)", describe(filter)),
        )?,
        Filter::HasLabel(label) => inside(
            super::named(ctx.labels_named, *label).and_then(|n| ctx.mailboxes.id_for_path(n)),
            "label: (the server lists no mailbox of that name)".to_owned(),
        )?,
        Filter::Account(_)
        | Filter::Snoozed
        | Filter::SnoozeDue
        | Filter::Pinned
        | Filter::Muted
        | Filter::Flag(_)
        | Filter::Vip => {
            return Err(kept_here(filter));
        }
        Filter::Category(_) => {
            return Err(Unsaid::one(format!(
                "{} (only Gmail has categories)",
                describe(filter)
            )));
        }
    })
}

/// `Email/query` for `filter`, newest first, at most `limit`, counting every match; kept, as a
/// sync is, to emails in some mailbox other than `unfollowed`.
pub fn query(
    account: &JmapAccountId,
    filter: Value,
    unfollowed: &[JmapMailboxId],
    limit: u64,
    id: &str,
) -> Call {
    let filter = if unfollowed.is_empty() {
        filter
    } else {
        operator(
            "AND",
            vec![json!({ "inMailboxOtherThan": unfollowed }), filter],
        )
    };
    Call {
        name: "Email/query",
        args: json!({
            "accountId": account,
            "filter": filter,
            "sort": [{ "property": "receivedAt", "isAscending": false }],
            "position": 0,
            "limit": limit,
            "calculateTotal": true,
        }),
        id: id.to_owned(),
    }
}
