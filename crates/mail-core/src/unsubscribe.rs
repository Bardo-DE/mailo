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

use crate::compose::draft_of;
use crate::error::CoreError;
use crate::error::Logged;
use crate::runtime::reading;
use email_headers::{ListHeaders, ListMailto, Unsubscribe};
use jiff::Timestamp;
use mail_domain::*;
use mail_store::{Reads, Store};

/// The HTTP client a one-click unsubscribe is made with: HTTPS only, and no redirect off it.
pub use crate::runtime::unsubscribe::client;

/// The list headers of one message.
///
/// An error only when there is nothing to read them from: the body has not been fetched yet
/// (only its headers were, and those were not kept), or the stored bytes are gone.
pub async fn list_of(reads: &mut impl Reads, message: &Message) -> Result<ListHeaders, CoreError> {
    let raw = message
        .body
        .raw()
        .ok_or(CoreError::from(MessageError::NotDownloaded))?;
    let bytes = crate::read::blob(reads, &raw).await?;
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
pub async fn find(reads: &mut impl Reads, id: uuid::Uuid) -> Result<Found, CoreError> {
    if let Some(message) = crate::read::message(reads, MessageId::from_uuid(id))
        .await
        .or_log("a message could not be read")
        .flatten()
    {
        return found(reads, &message).await;
    }
    let thread = crate::read::thread(reads, ThreadId::from_uuid(id))
        .await
        .or_log("a conversation could not be read")
        .flatten()
        .ok_or(CoreError::from(MessageError::NeitherMessageNorThread(id)))?;
    let mut messages = Vec::with_capacity(thread.messages.len());
    for id in thread.messages {
        messages.extend(
            crate::read::message(reads, id)
                .await
                .or_log("a message could not be read")
                .flatten(),
        );
    }
    // Newest first: a list that moved its unsubscribe address says so in its latest mail.
    messages.sort_by_key(|message| std::cmp::Reverse(message.date));
    // A message whose bytes are not here offers nothing, and the next newest is asked.
    let mut offered: Vec<Found> = Vec::with_capacity(messages.len());
    for message in &messages {
        // A message that offers nothing is passed over, as said above.
        offered.extend(found(reads, message).await.ok());
    }
    let way = offered
        .iter()
        .position(|had| !had.list.unsubscribe.is_empty())
        .unwrap_or(0);
    offered
        .into_iter()
        .nth(way)
        .ok_or(CoreError::from(MessageError::ThreadNotDownloaded))
}

async fn found(reads: &mut impl Reads, message: &Message) -> Result<Found, CoreError> {
    Ok(Found {
        message: message.id,
        account: message.account.clone(),
        addressed: message.to.iter().chain(&message.cc).cloned().collect(),
        list: list_of(reads, message).await?,
    })
}

/// Queue the message a `mailto:` asks for, from the account that received the list's mail.
///
/// Through [`crate::compose::send`], the same path every message takes: the bytes are frozen
/// and the outbox delivers them on the next sync. A URI with no subject gets `unsubscribe`,
/// which is what list software that reads subjects looks for and harmless to the rest.
pub async fn queue_mailto(
    store: &Store,
    found: &Found,
    mailto: &ListMailto,
    now: Timestamp,
) -> Result<Draft, CoreError> {
    let subject = if mailto.subject.trim().is_empty() {
        "unsubscribe"
    } else {
        mailto.subject.as_str()
    };
    let to = Address::all_in(std::slice::from_ref(&mailto.address));
    // The draft is kept whether or not the send is refused: it is the person's to see and mend.
    let draft = {
        let mut write = store.write().await?;
        let identity =
            crate::compose::identity_addressed(&mut write, found.account.clone(), &found.addressed)
                .await;
        let draft = crate::compose::draft_exact(
            &mut write,
            found.account.clone(),
            identity,
            &to,
            subject,
            &mailto.body,
            now,
        )
        .await?;
        write.commit().await?;
        draft
    };
    crate::compose::send(
        store,
        &mail_auth::Vault::unavailable(),
        &mail_logic::protection::no_passphrase,
        draft.id,
        now,
    )
    .await?;
    let mut read = store.read().await?;
    Ok(draft_of(&mut read, draft.id).await?)
}

/// Take the preferred way out of the list.
///
/// `http` is a client from [`crate::runtime::unsubscribe::client`]; it is only used for one-click.
pub async fn perform(
    store: &Store,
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
            let draft = queue_mailto(store, found, mailto, now).await?;
            Ok(Outcome::Queued { draft: draft.id })
        }
        Some(Unsubscribe::Web { url }) => Ok(Outcome::Page { url: url.clone() }),
        // A way out a newer email-headers reads that this version does not act on.
        Some(_) => Err(CoreError::from(MessageError::NothingOffered)),
    }
}
