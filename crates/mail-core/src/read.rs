//! What several modules read the same way: rows of the store as the domain's values.
//!
//! Each takes the transaction its caller holds, so what a caller reads together is one snapshot.

use jiff::Timestamp;
use mail_domain::{
    AccountId, Draft, DraftId, MailboxRole, MatchCtx, Message, MessageId, Page, Placed, Query,
    Thread, ThreadId, ThreadSummary,
};
use mail_store::account::Syncing;
use mail_store::thread::{self, ListQuery, Place, Scope, ThreadOrder, ThreadRow};
use mail_store::{Reads, StoreError};

/// The summaries `rows` show, in the same order: each row with the people of its thread.
pub async fn summaries(
    reads: &mut impl Reads,
    rows: Vec<ThreadRow>,
) -> Result<Vec<ThreadSummary>, StoreError> {
    let ids: Vec<ThreadId> = rows.iter().map(|row| row.id).collect();
    let mut people = thread::people(reads, &ids).await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            // A thread with no message to name anyone has no people.
            let people = people.remove(&row.id).unwrap_or_default();
            row.summary(people)
        })
        .collect())
}

/// The summary of the conversation `id`, if there is one.
pub async fn summary(
    reads: &mut impl Reads,
    id: ThreadId,
) -> Result<Option<ThreadSummary>, StoreError> {
    let Some(row) = thread::get(reads, id).await? else {
        return Ok(None);
    };
    Ok(summaries(reads, vec![row]).await?.pop())
}

/// The summaries of the conversations `ids`, in the order asked; one that is not there is left
/// out.
pub async fn summaries_of(
    reads: &mut impl Reads,
    ids: &[ThreadId],
) -> Result<Vec<ThreadSummary>, StoreError> {
    let rows = thread::get_many(reads, ids).await?;
    summaries(reads, rows).await
}

/// A page of the conversations `query` lists at `now`: its filter, its sort and its depth.
///
/// A sort the store has no index for (by attachments) lists by date. A sort by pin lists the
/// pinned conversations in the order the person gave them, to the depth asked.
pub async fn threads(
    reads: &mut impl Reads,
    query: &Query,
    now: Timestamp,
) -> Result<Page<ThreadSummary>, StoreError> {
    if query.sort.property == mail_domain::Property::Pin {
        return pinned(reads, query, now).await;
    }
    let start = mail_logic::query::start_of(&query.filter);
    let place = match start.place {
        mail_logic::query::Place::Everywhere => Place::Everywhere,
        mail_logic::query::Place::Role(role) => Place::Role(role),
        mail_logic::query::Place::Label(label) => Place::Label(label),
    };
    let listing = ListQuery {
        scope: Scope {
            account: start.account.cloned(),
            place,
        },
        filter: query.filter.clone(),
        now,
        order: ThreadOrder::of(query.sort.property).unwrap_or(ThreadOrder::Date),
        dir: query.sort.dir,
        unread_only: false,
        snoozed_past: None,
        page: query.page.clone(),
    };
    let page = thread::page(reads, &listing).await?;
    Ok(Page {
        items: summaries(reads, page.items).await?,
        next: page.next,
    })
}

/// The pinned conversations `query`'s filter fits, in the order the person pinned them, as deep
/// as its page asks. Pins are few, so the filter is answered over their summaries.
async fn pinned(
    reads: &mut impl Reads,
    query: &Query,
    now: Timestamp,
) -> Result<Page<ThreadSummary>, StoreError> {
    let rows = thread::pinned(reads, None).await?;
    let items = summaries(reads, rows)
        .await?
        .into_iter()
        .filter(|summary| {
            query.filter.fit(&MatchCtx {
                summary,
                corpus: None,
                folders: &[],
                sizes: &[],
                via: &[],
                cc: &[],
                vips: &[],
                attachments: &[],
                now,
            })
        })
        .take(usize::try_from(query.page.limit).unwrap_or(usize::MAX))
        .collect();
    Ok(Page { items, next: None })
}

/// The message `id`, if there is one.
pub async fn message(reads: &mut impl Reads, id: MessageId) -> Result<Option<Message>, StoreError> {
    Ok(mail_store::message::get(reads, id)
        .await?
        .map(Message::from))
}

/// The conversation `id`: its summary and its messages, oldest first. `None` when there is no
/// such conversation.
pub async fn conversation(
    reads: &mut impl Reads,
    id: ThreadId,
) -> Result<Option<(ThreadSummary, Vec<Message>)>, StoreError> {
    let Some(open) = thread::open(reads, id).await? else {
        return Ok(None);
    };
    let summary = summaries(reads, vec![open.thread]).await?.pop();
    Ok(summary.map(|summary| {
        (
            summary,
            open.messages.into_iter().map(Message::from).collect(),
        )
    }))
}

/// The draft `id`, if there is one.
pub async fn draft(reads: &mut impl Reads, id: DraftId) -> Result<Option<Draft>, StoreError> {
    Ok(mail_store::draft::get(reads, id).await?.map(Draft::from))
}

/// The drafts of `account`.
pub async fn drafts(reads: &mut impl Reads, account: &AccountId) -> Result<Vec<Draft>, StoreError> {
    Ok(mail_store::draft::list(reads, account)
        .await?
        .into_iter()
        .map(Draft::from)
        .collect())
}

/// How many drafts of `account` have not been sent: being written, waiting to go, at their time
/// or refused. They are kept here, so removing the account loses them.
pub async fn unsent(reads: &mut impl Reads, account: &AccountId) -> Result<usize, StoreError> {
    Ok(drafts(reads, account)
        .await?
        .iter()
        .filter(|draft| !matches!(draft.state, mail_domain::SendState::Sent { .. }))
        .count())
}

/// The conversation `id` as its summary and its message ids, oldest first. `None` when there is
/// no such conversation.
pub async fn thread(reads: &mut impl Reads, id: ThreadId) -> Result<Option<Thread>, StoreError> {
    let Some(summary) = summary(reads, id).await? else {
        return Ok(None);
    };
    let messages = mail_store::message::ids_of_thread(reads, id).await?;
    Ok(Some(Thread { summary, messages }))
}

/// Where the message `message` is listed: its server addresses, and the moves and copies still
/// queued for it, weighed against what its account's folders are for. Nowhere when there is no
/// such message.
pub async fn placed(reads: &mut impl Reads, message: MessageId) -> Result<Vec<Placed>, StoreError> {
    let Some(stored) = mail_store::message::get(reads, message).await? else {
        return Ok(Vec::new());
    };
    let roles = mail_store::folder::roles(reads, &stored.record.account).await?;
    let placing = mail_store::remote::placing(reads, message).await?;
    Ok(placing.placed(stored.record.role, &roles))
}

/// What a person chose about an account: how it is called and kept, and the folders they picked
/// for the roles a server did not say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountPrefs {
    pub description: Option<String>,
    pub syncing: Syncing,
    /// The role each picked folder plays, by its path.
    pub folders: Vec<(MailboxRole, String)>,
    /// Whether labels are kept on the server as keywords where it takes them.
    pub keep_labels: bool,
}

/// `account`'s [`AccountPrefs`]. [`StoreError::NotFound`] when there is no such account.
pub async fn account_prefs(
    reads: &mut impl Reads,
    account: &AccountId,
) -> Result<AccountPrefs, StoreError> {
    let stored = mail_store::account::get(reads, account)
        .await?
        .ok_or(StoreError::NotFound { what: "account" })?;
    let folders = mail_store::folder::list(reads, account)
        .await?
        .into_iter()
        .filter(|folder| folder.picked)
        .filter_map(|folder| Some((folder.role?, folder.folder.path)))
        .collect();
    Ok(AccountPrefs {
        description: stored.description,
        syncing: stored.syncing,
        folders,
        keep_labels: stored.keep_labels,
    })
}

/// The bytes of the blob `hash`, or the [`StoreError::NotFound`] that says there are none.
pub(crate) async fn blob(
    reads: &mut impl Reads,
    hash: &mail_domain::BlobHash,
) -> Result<Vec<u8>, StoreError> {
    mail_store::blob::get(reads, hash)
        .await?
        .ok_or(StoreError::NotFound { what: "blob" })
}
