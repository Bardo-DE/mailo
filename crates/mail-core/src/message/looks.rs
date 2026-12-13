//! What the reader finds out about one message beyond its body, and keeps so that opening it
//! again costs a lookup: the checks the receiving server made of the sender, the invitation it
//! carries, whether it asks for a read receipt, the one-time code in it ([`mail_logic::otp`]), the
//! thread's way out of its mailing list and the list's address to write to, and what OpenPGP or
//! S/MIME made of it ([`seal`](super::seal)).
//!
//! Each of these is in the stored raw message, so finding it out reads a blob, and sometimes
//! decrypts. They are asked for a message the reader has open and nowhere else, off the frame
//! that draws, and the answer is kept per message and body, so a body arriving asks again and one message's
//! answer is never given for another. A message whose body is not here has no answer: fetching
//! it to find out would be a POP3 `RETR`, which marks it read.
//!
//! The answers are typed. The words for them, and the card an invitation is drawn as, are the
//! front-end's. [`Looks`] is a value the front-end owns and hands to whoever reads, not a
//! process global: two of them share nothing. [`Looks::reads`] counts how often each lookup
//! really read, so a test can say that a path did not.

use super::seal::{self, Kept};
use crate::error::Logged;
use crate::invite::InviteState;
use email_headers::AuthenticationResults;
use mail_domain::*;
use mail_logic::looks::{Bodies, Invited, Read, Receipt};
use mail_logic::recent::Recent;
use mail_logic::unsubscribe::{Offer, offer_of};
use mail_store::{Reads, Store};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// How many messages' checks to keep. An answer is a few short strings.
const CHECKS: usize = 128;
/// How many messages' invitations to keep. Each is a few short strings.
const INVITES: usize = 128;
/// How many messages' read receipt standings to keep. Each is a few short strings.
const RECEIPTS: usize = 256;
/// How many threads' list offers to keep. An offer is a few short strings.
const LISTS: usize = 64;
/// How many messages' one-time codes to keep. Each is a few characters.
const CODES: usize = 128;
/// How many threads' list addresses to keep. Each is one id.
const POSTS: usize = 64;

const READS: usize = 7;

/// What a lookup found for a message, and the body it was found in: a new body asks again.
type Found<T> = Mutex<Recent<MessageId, (Option<BlobHash>, Option<T>)>>;

/// The reader's per-message lookups and what they found. One for the whole app.
pub struct Looks {
    checks: Mutex<Recent<MessageId, (BlobHash, Option<AuthenticationResults>)>>,
    invites: Found<Invited>,
    receipts: Found<Receipt>,
    lists: Mutex<Recent<ThreadId, (Bodies, Option<Offer>)>>,
    codes: Found<String>,
    posts: Mutex<Recent<ThreadId, (Bodies, Option<MessageId>)>>,
    pub(super) seals: Mutex<Recent<MessageId, Kept>>,
    reads: [AtomicUsize; READS],
}

/// The code in `message` as the store holds it: its subject, and its plain text or the text of
/// its HTML. A message whose body is not here is read by its subject alone; one whose stored
/// bytes cannot be read, likewise.
async fn code_of_message(reads: &mut impl Reads, message: &Message) -> Option<String> {
    let body = match (message.body.text(), message.body.raw()) {
        (Some(text), _) => Some(text.to_owned()),
        (None, Some(raw)) => mail_store::blob::get(reads, &raw)
            .await
            .or_log("a message's text could not be read for its code")
            .flatten()
            .and_then(|bytes| mail_domain::mime::parse::readable_text(&bytes)),
        (None, None) => None,
    };
    // No text here: the subject is read alone.
    mail_logic::otp::code(&message.subject, body.as_deref().unwrap_or_default())
}

/// The memory under `lock`, whether or not a thread panicked holding it: what it holds is only
/// ever a whole answer.
pub(super) fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A snapshot to look through, or `None` after saying why there is none: an answer that could
/// not be looked for is not kept.
async fn snapshot(store: &Store) -> Option<mail_store::Read> {
    store
        .read()
        .await
        .or_log("the stored mail could not be read to look at a message")
}

/// The message `id`, or `None` after saying why there is none.
async fn message_of(reads: &mut impl Reads, id: MessageId, doing: &str) -> Option<Message> {
    crate::read::message(reads, id)
        .await
        .or_log(doing)
        .flatten()
}

impl std::fmt::Debug for Looks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Looks").finish_non_exhaustive()
    }
}

impl Default for Looks {
    fn default() -> Self {
        Looks::new()
    }
}

impl Looks {
    /// A fresh set of lookups, with nothing found yet.
    pub fn new() -> Self {
        Looks {
            checks: Mutex::new(Recent::new(CHECKS)),
            invites: Mutex::new(Recent::new(INVITES)),
            receipts: Mutex::new(Recent::new(RECEIPTS)),
            lists: Mutex::new(Recent::new(LISTS)),
            codes: Mutex::new(Recent::new(CODES)),
            posts: Mutex::new(Recent::new(POSTS)),
            seals: Mutex::new(Recent::new(seal::KEPT)),
            reads: Default::default(),
        }
    }

    /// How many times `read` has read the store (not asked the memory) through this value.
    pub fn reads(&self, read: Read) -> usize {
        self.reads[read as usize].load(Ordering::Relaxed)
    }

    pub(super) fn count(&self, read: Read) {
        self.reads[read as usize].fetch_add(1, Ordering::Relaxed);
    }

    /// The answer already found for `message` with body `raw`, if one has been. `Some(None)` is
    /// a message that was read and has no field this client believes. Never reads the store, so
    /// the thread that draws may ask.
    pub fn checks_cached(
        &self,
        message: MessageId,
        raw: BlobHash,
    ) -> Option<Option<AuthenticationResults>> {
        held(&self.checks)
            .get(&message)
            .filter(|(body, _)| *body == raw)
            .map(|(_, results)| results.clone())
    }

    /// [`checks_cached`](Self::checks_cached), else read from the stored bytes and remembered.
    pub async fn checks(
        &self,
        store: &Store,
        message: MessageId,
        raw: BlobHash,
    ) -> Option<AuthenticationResults> {
        if let Some(had) = self.checks_cached(message, raw) {
            return had;
        }
        self.count(Read::Checks);
        let mut read = snapshot(store).await?;
        let results = match message_of(
            &mut read,
            message,
            "a message could not be read for its sender's checks",
        )
        .await
        {
            Some(message) => crate::auth::results_of(&mut read, &message).await,
            None => None,
        };
        held(&self.checks).put(message, (raw, results.clone()));
        results
    }

    /// The invitation already found for `message` holding `body`, if it has been looked at.
    /// `Some(None)` is a message that was looked at and invites to nothing.
    pub fn invite_cached(
        &self,
        message: MessageId,
        body: Option<BlobHash>,
    ) -> Option<Option<Invited>> {
        held(&self.invites)
            .get(&message)
            .filter(|(at, _)| *at == body)
            .map(|(_, invited)| invited.clone())
    }

    /// [`invite_cached`](Self::invite_cached), else read from the store and remembered. `None`
    /// when the message carries no invitation, or only its headers are here. This reads a blob,
    /// for a message the reader has open.
    pub async fn invite(
        &self,
        store: &Store,
        message: MessageId,
        body: Option<BlobHash>,
    ) -> Option<Invited> {
        if let Some(had) = self.invite_cached(message, body) {
            return had;
        }
        let mut read = snapshot(store).await?;
        let invited = self.read_invite(&mut read, message).await;
        held(&self.invites).put(message, (body, invited.clone()));
        invited
    }

    /// The invitation as the store holds it now, kept under the body the message has: for after
    /// an answer, so the reader shows what the store now holds.
    pub async fn invite_again(&self, store: &Store, message: MessageId) -> Option<Invited> {
        let mut read = snapshot(store).await?;
        let invited = self.read_invite(&mut read, message).await;
        if let Some(stored) = message_of(&mut read, message, "a message could not be read").await {
            held(&self.invites).put(message, (stored.body.raw(), invited.clone()));
        }
        invited
    }

    async fn read_invite(&self, reads: &mut impl Reads, message: MessageId) -> Option<Invited> {
        self.count(Read::Invite);
        let stored = message_of(reads, message, "a message could not be read").await?;
        match crate::invite::state(reads, &stored)
            .await
            .or_log("an invitation could not be read")?
        {
            InviteState::Shown { invite, answered } => Some(Invited { invite, answered }),
            InviteState::NotInvite | InviteState::Unknown => None,
        }
    }

    /// The code already found in `message` holding `body`, if it has been looked at. `Some(None)`
    /// is a message that was looked at and carries none. Never reads the store.
    pub fn code_cached(
        &self,
        message: MessageId,
        body: Option<BlobHash>,
    ) -> Option<Option<String>> {
        held(&self.codes)
            .get(&message)
            .filter(|(at, _)| *at == body)
            .map(|(_, code)| code.clone())
    }

    /// [`code_cached`](Self::code_cached), else read from the store and remembered. A message
    /// whose body is not here is read by its subject alone, and asked again when its body
    /// arrives. This may read a blob, for a message the reader has open.
    pub async fn code(
        &self,
        store: &Store,
        message: MessageId,
        body: Option<BlobHash>,
    ) -> Option<String> {
        if let Some(had) = self.code_cached(message, body) {
            return had;
        }
        self.count(Read::Code);
        let mut read = snapshot(store).await?;
        let code = match message_of(
            &mut read,
            message,
            "a message could not be read for its code",
        )
        .await
        {
            Some(stored) => code_of_message(&mut read, &stored).await,
            None => None,
        };
        held(&self.codes).put(message, (body, code.clone()));
        code
    }

    /// The standings already found for every message in `key`, or `None` if any is missing.
    pub fn receipts_cached(&self, key: &[(MessageId, Option<BlobHash>)]) -> Option<Vec<Receipt>> {
        let memory = held(&self.receipts);
        key.iter()
            .map(|(message, body)| {
                memory
                    .get(message)
                    .filter(|(at, _)| at == body)
                    .map(|(_, standing)| standing.clone())
            })
            .collect::<Option<Vec<_>>>()
            .map(|all| all.into_iter().flatten().collect())
    }

    /// [`receipts_cached`](Self::receipts_cached), else read for each message and remembered.
    pub async fn receipts(
        &self,
        store: &Store,
        key: &[(MessageId, Option<BlobHash>)],
    ) -> Vec<Receipt> {
        if let Some(had) = self.receipts_cached(key) {
            return had;
        }
        let Some(mut read) = snapshot(store).await else {
            return Vec::new();
        };
        let mut receipts = Vec::with_capacity(key.len());
        for (message, body) in key {
            let standing = self.read_receipt(&mut read, *message).await;
            held(&self.receipts).put(*message, (*body, standing.clone()));
            receipts.extend(standing);
        }
        receipts
    }

    /// The standing as the store holds it now, kept under the body the message has: for after an
    /// answer, so the bar settles without reading the store again.
    pub async fn receipt_again(&self, store: &Store, message: MessageId) {
        let Some(mut read) = snapshot(store).await else {
            return;
        };
        if let Some(stored) = message_of(&mut read, message, "a message could not be read").await {
            let standing = self.read_receipt(&mut read, message).await;
            held(&self.receipts).put(message, (stored.body.raw(), standing));
        }
    }

    async fn read_receipt(&self, reads: &mut impl Reads, message: MessageId) -> Option<Receipt> {
        self.count(Read::Receipt);
        let stored = message_of(reads, message, "a message could not be read").await?;
        let state = crate::receipt::state(reads, &stored)
            .await
            .or_log("a read receipt could not be read")?;
        let sender = stored
            .from
            .as_ref()
            .map(|from| {
                from.name
                    .clone()
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or_else(|| from.email.to_string())
            })
            // No sender: no name to show.
            .unwrap_or_default();
        Some(Receipt {
            message,
            sender,
            state,
        })
    }

    /// The answer already found for `thread` at `key`, if one has been. `Some(None)` is a thread
    /// that was looked at and offers nothing.
    pub fn offer_cached(&self, thread: ThreadId, key: &Bodies) -> Option<Option<Offer>> {
        held(&self.lists)
            .get(&thread)
            .filter(|(at, _)| at == key)
            .map(|(_, offer)| offer.clone())
    }

    /// [`offer_cached`](Self::offer_cached), else read from the stored mail and remembered. This
    /// reads a blob, for the thread the reader has open, and never from the list's rows.
    pub async fn offer(&self, store: &Store, thread: ThreadId, key: &Bodies) -> Option<Offer> {
        if let Some(had) = self.offer_cached(thread, key) {
            return had;
        }
        let mut read = snapshot(store).await?;
        let offer = self.read_offer(&mut read, thread).await;
        held(&self.lists).put(thread, (key.clone(), offer.clone()));
        offer
    }

    /// The message of `thread` a reply to its list answers, if it is already known at `key`.
    /// `Some(None)` is a thread that was looked at and names no list address.
    pub fn post_cached(&self, thread: ThreadId, key: &Bodies) -> Option<Option<MessageId>> {
        held(&self.posts)
            .get(&thread)
            .filter(|(at, _)| at == key)
            .map(|(_, post)| *post)
    }

    /// [`post_cached`](Self::post_cached), else read and remembered: the thread's newest message
    /// ([`mail_logic::conversation::reply_target`], the one Reply answers), when its stored bytes name an
    /// address to write to its list (`List-Post`). This reads a blob, for the thread the reader
    /// has open.
    pub async fn post(&self, store: &Store, thread: ThreadId, key: &Bodies) -> Option<MessageId> {
        if let Some(had) = self.post_cached(thread, key) {
            return had;
        }
        self.count(Read::Post);
        let mut read = snapshot(store).await?;
        let loaded = crate::read::thread(&mut read, thread)
            .await
            .or_log("a conversation could not be read")
            .flatten();
        let post = match loaded {
            Some(loaded) => {
                let mut messages: Vec<Message> = Vec::with_capacity(loaded.messages.len());
                for id in loaded.messages {
                    messages.extend(message_of(&mut read, id, "a message could not be read").await);
                }
                match mail_logic::conversation::reply_target(&messages) {
                    // Only stored bytes are read: a message whose body is not here names nothing.
                    Some(target) => crate::compose::list_post(&mut read, target)
                        .await
                        .is_ok()
                        .then_some(target.id),
                    None => None,
                }
            }
            None => None,
        };
        held(&self.posts).put(thread, (key.clone(), post));
        post
    }

    async fn read_offer(&self, reads: &mut impl Reads, thread: ThreadId) -> Option<Offer> {
        self.count(Read::List);
        // Only stored bytes are read: a message whose body is not here is skipped, never fetched.
        let found = crate::unsubscribe::find(reads, *thread.as_uuid())
            .await
            // A thread with no message to find offers nothing; a read that failed `find` logged.
            .ok()?;
        // A message with no sender is no mailing list's: there is no one to name the list by.
        let sender = message_of(reads, found.message, "a message could not be read")
            .await?
            .from?;
        let from =
            crate::compose::address_addressed(reads, found.account.clone(), &found.addressed)
                .await
                // a sender that cannot be addressed has no look
                .ok()?;
        offer_of(found, sender, from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unknown() -> (MessageId, BlobHash) {
        (
            MessageId::from_uuid(uuid::Uuid::from_u128(1)),
            BlobHash::of(b"blob 2"),
        )
    }

    #[tokio::test]
    async fn an_answer_found_is_kept_and_the_second_ask_does_not_read() {
        let (_dir, store) = mail_store::testing::open().await;
        let looks = Looks::new();
        let (message, raw) = unknown();
        assert_eq!(looks.checks_cached(message, raw), None);
        assert_eq!(looks.checks(&store, message, raw).await, None);
        assert_eq!(looks.checks_cached(message, raw), Some(None));
        assert_eq!(looks.checks(&store, message, raw).await, None);
        assert_eq!(looks.reads(Read::Checks), 1);
        assert_eq!(looks.reads(Read::Invite), 0);
    }

    #[tokio::test]
    async fn a_threads_list_address_is_read_once_per_key() {
        let (_dir, store) = mail_store::testing::open().await;
        let looks = Looks::new();
        let thread = ThreadId::from_uuid(uuid::Uuid::from_u128(9));
        let key: Bodies = vec![unknown()]
            .into_iter()
            .map(|(m, b)| (m, Some(b)))
            .collect();
        assert_eq!(looks.post_cached(thread, &key), None);
        assert_eq!(looks.post(&store, thread, &key).await, None);
        assert_eq!(looks.post_cached(thread, &key), Some(None));
        assert_eq!(looks.post(&store, thread, &key).await, None);
        assert_eq!(looks.reads(Read::Post), 1);
        assert_eq!(
            looks.post_cached(thread, &Vec::new()),
            None,
            "another key asks again"
        );
    }

    #[tokio::test]
    async fn a_body_that_arrives_is_asked_again() {
        let (_dir, store) = mail_store::testing::open().await;
        let looks = Looks::new();
        let (message, _) = unknown();
        assert_eq!(looks.invite(&store, message, None).await, None);
        assert_eq!(looks.invite_cached(message, None), Some(None));
        let body = Some(BlobHash::of(b"blob 3"));
        assert_eq!(looks.invite_cached(message, body), None);
        assert_eq!(looks.invite(&store, message, body).await, None);
        assert_eq!(looks.reads(Read::Invite), 2);
    }

    #[tokio::test]
    async fn two_looks_share_nothing() {
        let (_dir, store) = mail_store::testing::open().await;
        let (one, other) = (Looks::new(), Looks::new());
        let (message, raw) = unknown();
        one.checks(&store, message, raw).await;
        assert_eq!(other.checks_cached(message, raw), None);
        assert_eq!(other.reads(Read::Checks), 0);
    }
}
