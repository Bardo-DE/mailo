//! Leaving a mailing list: which way the message offers, and taking it.
//!
//! The list headers are read from the stored raw message each time they are asked for, not
//! kept in a column. The raw blob is already the single source of truth for everything a
//! message says (`Body::Present::raw`), reading only the header block of one message is cheap,
//! and a column would need a migration, a change to the frozen `Message`, and a backfill of
//! every message already stored — all to cache something asked for once per list, by hand.
//!
//! What each way out means here:
//! - one-click: an HTTPS `POST`, made now by [`crate::runtime::unsubscribe::one_click`];
//! - a `mailto:`: a draft from the account the message came to, queued through the ordinary
//!   send path, so it leaves on the next sync like any other message and can be seen in
//!   `mailo drafts` until it has;
//! - a web page: reported, never fetched. Opening it is the person's decision.

use crate::message::MessageError;
use mail_logic::unsubscribe::{Found, Outcome};

use crate::error::CoreError;
use crate::error::Logged;
use crate::runtime::reading;
use email_headers::{ListHeaders, ListMailto, Unsubscribe};
use jiff::Timestamp;
use mail_domain::*;
use mail_store::{SqliteStore, Store};

/// The HTTP client a one-click unsubscribe is made with: HTTPS only, and no redirect off it.
pub use crate::runtime::unsubscribe::client;

/// The list headers of one message.
///
/// An error only when there is nothing to read them from: the body has not been fetched yet
/// (only its headers were, and those were not kept), or the stored bytes are gone.
pub fn list_of(store: &SqliteStore, message: &Message) -> Result<ListHeaders, CoreError> {
    let raw = message
        .body
        .raw()
        .ok_or(CoreError::from(MessageError::NotDownloaded))?;
    let bytes = store.blobs().get(raw)?;
    Ok(reading::with_headers(&bytes, |root| {
        ListHeaders::from_headers(root.headers(), &reading::headers())
    })
    // Bytes the parser finds no message in offer no way out.
    .unwrap_or_default())
}

/// The way out offered by a message, or by the newest message in a thread that offers one.
///
/// `id` is tried as a message first and then as a thread, because both print as a uuid and the
/// person should not have to say which one they copied.
pub fn find(store: &SqliteStore, id: uuid::Uuid) -> Result<Found, CoreError> {
    if let Ok(message) = store.message(MessageId::from_uuid(id)) {
        return found(store, &message);
    }
    let thread = store
        .thread(ThreadId::from_uuid(id))
        .map_err(|_| CoreError::from(MessageError::NeitherMessageNorThread(id)))?;
    let mut messages = thread
        .messages
        .iter()
        .filter_map(|id| store.message(*id).or_log("a message could not be read"))
        .collect::<Vec<_>>();
    // Newest first: a list that moved its unsubscribe address says so in its latest mail.
    messages.sort_by_key(|message| std::cmp::Reverse(message.date));
    let mut first = None;
    for message in &messages {
        let Ok(had) = found(store, message) else {
            continue;
        };
        if !had.list.unsubscribe.is_empty() {
            return Ok(had);
        }
        first.get_or_insert(had);
    }
    first.ok_or(CoreError::from(MessageError::ThreadNotDownloaded))
}

fn found(store: &SqliteStore, message: &Message) -> Result<Found, CoreError> {
    Ok(Found {
        message: message.id,
        account: message.account.clone(),
        addressed: message.to.iter().chain(&message.cc).cloned().collect(),
        list: list_of(store, message)?,
    })
}

/// Queue the message a `mailto:` asks for, from the account that received the list's mail.
///
/// Through [`crate::compose::send`], the same path every message takes: the bytes are frozen
/// and the outbox delivers them on the next sync. A URI with no subject gets `unsubscribe`,
/// which is what list software that reads subjects looks for and harmless to the rest.
pub fn queue_mailto(
    store: &SqliteStore,
    found: &Found,
    mailto: &ListMailto,
    now: Timestamp,
) -> Result<Draft, CoreError> {
    let identity =
        crate::compose::identity_addressed(store, found.account.clone(), &found.addressed);
    let subject = if mailto.subject.trim().is_empty() {
        "unsubscribe"
    } else {
        mailto.subject.as_str()
    };
    let to = Address::all_in(std::slice::from_ref(&mailto.address));
    let draft = crate::compose::draft_exact(
        store,
        found.account.clone(),
        identity,
        &to,
        subject,
        &mailto.body,
        now,
    )?;
    crate::compose::send(store, draft.id, now)?;
    Ok(store.draft(draft.id)?)
}

/// Take the preferred way out of the list.
///
/// `http` is a client from [`crate::runtime::unsubscribe::client`]; it is only used for one-click.
pub async fn perform(
    store: &SqliteStore,
    found: &Found,
    http: &reqwest::Client,
    now: Timestamp,
) -> Result<Outcome, CoreError> {
    match found.list.preferred() {
        None => Err(CoreError::from(MessageError::NothingOffered)),
        Some(Unsubscribe::OneClick { url }) => {
            crate::runtime::unsubscribe::one_click(http, url).await?;
            Ok(Outcome::Unsubscribed {
                url: url.to_string(),
            })
        }
        Some(Unsubscribe::Mailto(mailto)) => {
            let draft = queue_mailto(store, found, mailto, now)?;
            Ok(Outcome::Queued { draft: draft.id })
        }
        Some(Unsubscribe::Web { url }) => Ok(Outcome::Page { url: url.clone() }),
        // A way out a newer email-headers reads that this version does not act on.
        Some(_) => Err(CoreError::from(MessageError::NothingOffered)),
    }
}
