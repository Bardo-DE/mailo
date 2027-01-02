//! Writing what a server said of a mailbox: server truth is the base, and what the person did
//! that the server has not confirmed is laid back on top of it.
//!
//! One pass is written in chunks ([`mail_logic::ingest::pieces`]), each in a transaction of its
//! own, so the writer is never held for a whole mailbox: a survey's flags or a band of headers
//! can be thousands long, and every other write, the click that stars a message, would wait for
//! all of it. What an earlier chunk wrote stays when a later one fails, and the next pass writes
//! the rest.

use std::collections::{BTreeSet, HashMap, HashSet};

use jiff::Timestamp;
use mail_domain::{
    AccountId, BlobHash, Body, Change, ChangeId, Fetched, Label, LabelId, LabelOrigin, MailboxRole,
    Membership, Message, MessageId, Patch, ReadState, RemoteRef, ReplyMark, Row, ServerLabels,
    Star, ThreadId, UidValidity, Via, mailing_list,
};
use mail_domain::{Ingest, label_keyword};
use mail_logic::contact::learn::{self, Seen};
use mail_logic::ingest as decide;
use mail_logic::ingest::{Expunged, Keyword};
use mail_store::message::{Put, Record, Stored};
use mail_store::{
    Store, StoreError, Write, account, blob, contact, folder, key, label, message, outbox, remote,
    sync, unjudged,
};

/// How much of a raw message is read for its list headers. Header sections past this are rare
/// enough, and a missed `List-Id` cheap enough, not to read whole attachments to find one.
const HEAD: usize = 16 * 1024;

/// What an ingest wrote.
#[derive(Debug, Clone, PartialEq)]
pub struct Ingested {
    /// What changed.
    pub patch: Patch,
    /// Whether the key rows written with it changed the keys or certificates held.
    pub keys_changed: bool,
}

/// A chunk of an ingest was not written. The chunks before it were committed and stay.
#[derive(Debug, thiserror::Error)]
#[error("chunk {chunk} of the ingest was not written: {source}")]
pub struct ChunkError {
    /// The index of the chunk that failed, from zero. Zero means nothing was written.
    pub chunk: usize,
    /// What the chunks before it wrote, so that the messages that did arrive still meet the
    /// rules and the notifications.
    pub written: Ingested,
    /// Why it failed.
    #[source]
    pub source: StoreError,
}

/// How the messages of an ingest that are new here came to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Came {
    /// New mail: the junk filter, the rules and the notices are owed a look at it
    /// ([`mail_store::unjudged`]).
    Arrived,
    /// A search of the server found it: old mail, listed where a search's finds are.
    Found,
    /// Neither: put there by this client, or known of already.
    Kept,
}

/// [`ingest_as`] of what has not just arrived.
pub async fn ingest(
    store: &Store,
    account: &AccountId,
    ingest: Ingest,
    rows: &[Row],
    now: Timestamp,
) -> Result<Ingested, ChunkError> {
    ingest_as(store, account, ingest, rows, Came::Kept, now).await
}

/// Writes `ingest`, then lays still-pending local changes back over it, one transaction for each
/// chunk. The rows go with the first chunk, with the messages they were learnt from; a pass that
/// writes nothing else still writes them.
///
/// A `UIDVALIDITY` reset is one chunk, whatever its size: it drops every address of the mailbox,
/// and split, a reader would see messages with no address until the last chunk landed.
///
/// The folder the ingest is of, and the folder of each address in it, must be stored.
pub async fn ingest_as(
    store: &Store,
    account: &AccountId,
    ingest: Ingest,
    rows: &[Row],
    came: Came,
    now: Timestamp,
) -> Result<Ingested, ChunkError> {
    let mut written = Ingested {
        patch: Patch {
            id: ChangeId::generate(),
            changes: Vec::new(),
        },
        keys_changed: false,
    };
    for (chunk, piece) in decide::pieces(ingest).into_iter().enumerate() {
        let rows = if chunk == 0 { rows } else { &[] };
        match committed(store, account, piece, rows, came, now).await {
            Ok((patch, keys_changed)) => {
                written.patch.changes.extend(patch.changes);
                written.keys_changed |= keys_changed;
            }
            Err(source) => {
                return Err(ChunkError {
                    chunk,
                    written,
                    source,
                });
            }
        }
    }
    Ok(written)
}

/// One chunk, in a transaction of its own.
async fn committed(
    store: &Store,
    account: &AccountId,
    chunk: Ingest,
    rows: &[Row],
    came: Came,
    now: Timestamp,
) -> Result<(Patch, bool), StoreError> {
    let mut write = store.write().await?;
    let done = ingest_chunk(&mut write, account, chunk, rows, came, now).await?;
    write.commit().await?;
    Ok(done)
}

/// What a chunk has changed so far, and the conversations it touched, which are laid over again
/// at the end.
#[derive(Default)]
pub(super) struct Done {
    pub(super) changes: Vec<Change>,
    threads: BTreeSet<ThreadId>,
}

impl Done {
    pub(super) fn record(
        &mut self,
        thread: Option<ThreadId>,
        changes: impl IntoIterator<Item = Change>,
    ) {
        self.threads.extend(thread);
        self.changes.extend(changes);
    }
}

/// One chunk of an ingest, in the caller's transaction: what changed, and whether `rows` changed
/// the keys held. The caller commits.
///
/// The messages are written first and the flags, label lists and removals after them, as
/// [`mail_logic::ingest::chunks`] keeps them in order, so a flag lands after the message it sits
/// on. Only what differs from what is held is written and reported: a pass hands over the flags
/// of every message in the mailbox, nearly all of them what they were last time.
///
/// The cursor is written only when the ingest knows where the mailbox got to: a header or body
/// batch carries none, and writing one from it would destroy what the survey recorded.
pub async fn ingest_chunk(
    write: &mut Write,
    account: &AccountId,
    chunk: Ingest,
    rows: &[Row],
    came: Came,
    now: Timestamp,
) -> Result<(Patch, bool), StoreError> {
    let mut done = Done::default();
    // A UIDVALIDITY reset invalidates every uid of the mailbox at once. The messages stay, they
    // are still real, but nothing may be addressed by the old uids again.
    if chunk.validity == UidValidity::Reset {
        remote::reset_folder(write, account, &chunk.mailbox.path).await?;
    }
    for label in &chunk.labels {
        upsert_label(write, label).await?;
        done.changes.push(Change::LabelUpsert(label.clone()));
    }
    arrive(write, account, &chunk.messages, came, now, &mut done).await?;
    // What the messages taught about keys, against the keys as they stand with these messages
    // written. A lesson that cannot be kept is no reason to lose the mail it came with.
    let keys_changed = learn_keys(write, rows).await?;
    let held = Held::of(write, account, &chunk).await?;
    flags(write, &chunk, &held, &mut done).await?;
    colours(write, &chunk, &held, &mut done).await?;
    reply_marks(write, &chunk, &held, &mut done).await?;
    label_names(write, account, &chunk, &held, &mut done).await?;
    for (address, thread_id) in &chunk.provider_threads {
        remote::hold_thread_id(write, account, address, thread_id).await?;
    }
    for gone in &chunk.gone {
        expunge(write, account, gone, now, &mut done).await?;
    }
    relayer(write, account, &mut done, now).await?;
    if let Some(cursor) = &chunk.cursor {
        sync::put_cursor(write, &chunk.mailbox, cursor, now).await?;
    }
    Ok((
        Patch {
            id: ChangeId::generate(),
            changes: done.changes,
        },
        keys_changed,
    ))
}

/// Writes a label the server named, new or changed. The origin of one held stays as it is.
async fn upsert_label(write: &mut Write, wanted: &Label) -> Result<(), StoreError> {
    let Some(held) = label::get(write, wanted.id).await? else {
        return label::insert(write, wanted).await;
    };
    if held.name != wanted.name {
        label::rename(write, wanted.id, &wanted.name).await?;
    }
    if held.color != wanted.color {
        label::set_hue(write, wanted.id, wanted.color).await?;
    }
    Ok(())
}

/// The label of `account` called `name`, made with `origin` if the account has none by that name.
///
/// A name the server gave is made [`LabelOrigin::Provider`], so the person may not rename or
/// delete it here; a name an import gave is the person's own.
pub(super) async fn label_named(
    write: &mut Write,
    account: &AccountId,
    name: &str,
    origin: LabelOrigin,
) -> Result<LabelId, StoreError> {
    if let Some(held) = label::by_name(write, account, name).await? {
        return Ok(held.id);
    }
    let made = Label {
        id: LabelId::generate(),
        account: account.clone(),
        name: name.to_owned(),
        color: None,
        origin,
    };
    label::insert(write, &made).await?;
    Ok(made.id)
}

/// Writes the messages, maps each to the address it came from and lets the address book learn
/// from it.
///
/// Identity is the message's key, never its address: the same message appears in `INBOX` and in
/// `All Mail` under different uids, so keying on the address would store it twice. A message
/// already held arriving again is normal, usually a re-map, and is also how a body arrives for
/// one fetched headers-first.
async fn arrive(
    write: &mut Write,
    account: &AccountId,
    messages: &[Fetched],
    came: Came,
    now: Timestamp,
    done: &mut Done,
) -> Result<(), StoreError> {
    let written: Vec<&Message> = messages.iter().map(|fetched| &fetched.message).collect();
    let puts = put_messages(write, account, &written, now, done).await?;
    let new: Vec<MessageId> = puts
        .iter()
        .filter_map(|put| match put {
            Put::Inserted(id) => Some(*id),
            Put::Filled(_) | Put::Held(_) => None,
        })
        .collect();
    match came {
        Came::Arrived => unjudged::mark(write, account, &new, now).await?,
        Came::Found => message::mark_found(write, account, &new, now).await?,
        Came::Kept => {}
    }
    for (fetched, put) in messages.iter().zip(puts) {
        remote::put(write, account, &fetched.remote, put.id()).await?;
        learn_message(write, account, put.id(), &fetched.message, fetched.raw).await?;
        note_via(write, put.id(), &fetched.message.body, fetched.raw).await?;
    }
    Ok(())
}

/// Writes `messages` that the account does not hold, fills in the body of one it holds by its
/// headers, and moves into the inbox one it holds that arrives there from a folder; what each of
/// them did is recorded in `done`. What was done with each message, in turn.
pub(super) async fn put_messages(
    write: &mut Write,
    account: &AccountId,
    messages: &[&Message],
    now: Timestamp,
    done: &mut Done,
) -> Result<Vec<Put>, StoreError> {
    let records: Vec<Record> = messages
        .iter()
        .map(|arrived| Record::from(*arrived))
        .collect();
    let before = inbox_arrivals(write, account, messages).await?;
    let puts = message::put_all(write, &records, now).await?;
    for (arrived, put) in messages.iter().zip(&puts) {
        match *put {
            Put::Inserted(_) => done.record(
                Some(arrived.thread),
                [Change::MessageUpsert(Box::new((*arrived).clone()))],
            ),
            Put::Filled(id) => {
                let filled = Message {
                    id,
                    ..(*arrived).clone()
                };
                let thread = message::thread_of(write, id).await?;
                done.record(thread, [Change::MessageUpsert(Box::new(filled))]);
            }
            // A copy in the inbox of a message first found in a folder.
            Put::Held(id) => {
                let moved = before
                    .get(&id)
                    .and_then(|held| mail_logic::filing::after_arrival(*held, arrived.mailbox));
                if let Some(role) = moved {
                    let thread = message::thread_of(write, id).await?;
                    done.record(thread, [Change::MessageMailbox(id, role)]);
                }
            }
        }
    }
    Ok(puts)
}

/// Where the messages that arrive in the inbox were filed before they did, for those already
/// held: [`message::put_all`] moves them and does not say whether it did.
async fn inbox_arrivals(
    write: &mut Write,
    account: &AccountId,
    messages: &[&Message],
) -> Result<HashMap<MessageId, MailboxRole>, StoreError> {
    let mut ids = Vec::new();
    for arrived in messages
        .iter()
        .filter(|arrived| arrived.mailbox == MailboxRole::Inbox)
    {
        ids.extend(message::by_key(write, account, &arrived.key).await?);
    }
    Ok(message::get_many(write, &ids)
        .await?
        .into_iter()
        .map(|stored| (stored.record.id, stored.record.role))
        .collect())
}

/// Keeps whether the message `id` came through a mailing list, as `raw` says: the message's
/// bytes, or its header block alone while `body` is absent.
pub(super) async fn note_via(
    write: &mut Write,
    id: MessageId,
    body: &Body,
    raw: BlobHash,
) -> Result<(), StoreError> {
    let head = blob::before_cuts(write, &raw, mailing_list::HEAD)
        .await
        // Bytes that cannot be read leave the question open, rather than stopping an ingest.
        .ok()
        .flatten();
    let Some(head) = head else {
        return Ok(());
    };
    let via = match body {
        Body::Absent => Via::of_headers(&head),
        Body::Present { .. } => Via::of_message(&head),
    };
    message::set_via(write, id, via).await
}

/// What one ingested message teaches the address book, once per message. `raw` is its bytes, for
/// whether it came through a list.
pub(super) async fn learn_message(
    write: &mut Write,
    account: &AccountId,
    id: MessageId,
    arrived: &Message,
    raw: BlobHash,
) -> Result<(), StoreError> {
    // Asked first, so a body arriving for a message already counted costs one read and not a
    // read of its bytes.
    if !learn::counts(arrived.mailbox) || message::contacts_counted(write, id).await? {
        return Ok(());
    }
    // No sender, nobody to hear from: the message is counted and teaches the book nothing.
    let Some(from) = &arrived.from else {
        message::mark_contacts_counted(write, id).await?;
        return Ok(());
    };
    let head = if learn::received(arrived.mailbox) {
        blob::before_cuts(write, &raw, HEAD)
            .await
            // Bytes that cannot be read say nothing, rather than stopping an ingest over a hint.
            .ok()
            .flatten()
    } else {
        None
    };
    let seen = Seen {
        mailbox: arrived.mailbox,
        date: arrived.date,
        from,
        to: &arrived.to,
        cc: &arrived.cc,
        bcc: &arrived.bcc,
        subject: &arrived.subject,
        sender: learn::sender_kind(arrived.mailbox, head.as_deref()),
    };
    contact::learn_message(write, account, id, &seen).await?;
    Ok(())
}

/// Keeps what arriving mail taught about keys. Whether any of it changed the keys or certificates
/// held. A lesson that cannot be kept is logged and passed over; a row that is not a lesson about
/// keys is no ingest's, and is refused.
async fn learn_keys(write: &mut Write, rows: &[Row]) -> Result<bool, StoreError> {
    let mut changed = false;
    for row in rows {
        let Row::KeyLearned(taught) = row else {
            return Err(StoreError::Conflict {
                why: "an ingest writes only what mail taught about keys".to_owned(),
            });
        };
        match key::learn(write, taught).await {
            Ok(did) => changed |= did,
            Err(why) => log::warn!("what a message taught about a key was not kept: {why}"),
        }
    }
    Ok(changed)
}

/// The messages the server's flags, colours and label lists are about, as they are held.
#[derive(Default)]
struct Held {
    at: HashMap<RemoteRef, MessageId>,
    messages: HashMap<MessageId, Stored>,
}

impl Held {
    /// What is held at each address the flags, colours and label lists of `chunk` name.
    async fn of(
        write: &mut Write,
        account: &AccountId,
        chunk: &Ingest,
    ) -> Result<Held, StoreError> {
        let mut named: Vec<RemoteRef> = chunk
            .flags
            .iter()
            .map(|(address, ..)| address)
            .chain(chunk.flag_colors.iter().map(|(address, _)| address))
            .chain(chunk.reply_marks.iter().map(|(address, ..)| address))
            .chain(chunk.label_names.iter().map(|(address, _)| address))
            .cloned()
            .collect();
        let mut seen = HashSet::new();
        named.retain(|address| seen.insert(address.clone()));
        let at = remote::held_at(write, account, &named).await?;
        let ids: Vec<MessageId> = at.iter().map(|(_, id)| *id).collect();
        let messages = message::get_many(write, &ids)
            .await?
            .into_iter()
            .map(|stored| (stored.record.id, stored))
            .collect();
        Ok(Held {
            at: at.into_iter().collect(),
            messages,
        })
    }

    /// The message at `remote`, if one is held there.
    fn get(&self, remote: &RemoteRef) -> Option<&Stored> {
        self.at.get(remote).and_then(|id| self.messages.get(id))
    }
}

/// Flag-only updates, far cheaper than refetching a message.
async fn flags(
    write: &mut Write,
    chunk: &Ingest,
    held: &Held,
    done: &mut Done,
) -> Result<(), StoreError> {
    let differing: Vec<(MessageId, ThreadId, ReadState, Star, Vec<Change>)> = chunk
        .flags
        .iter()
        .filter_map(|(remote, read, star)| {
            let stored = held.get(remote)?;
            let changes = decide::flag_changes(
                stored.record.id,
                (stored.record.read, stored.record.star),
                (*read, *star),
            );
            (!changes.is_empty()).then_some((
                stored.record.id,
                stored.record.thread,
                *read,
                *star,
                changes,
            ))
        })
        .collect();
    let said: Vec<_> = differing
        .iter()
        .map(|(id, _, read, star, _)| (*id, *read, *star))
        .collect();
    message::sync_flags(write, &said).await?;
    for (_, thread, _, _, changes) in differing {
        done.record(Some(thread), changes);
    }
    Ok(())
}

/// Reply marks, for those the server can speak to. A mark put on here that the server has not
/// seen is laid back over by [`relayer`].
async fn reply_marks(
    write: &mut Write,
    chunk: &Ingest,
    held: &Held,
    done: &mut Done,
) -> Result<(), StoreError> {
    let differing: Vec<(MessageId, ThreadId, ReplyMark, Membership, Change)> = chunk
        .reply_marks
        .iter()
        .filter_map(|(remote, mark, said)| {
            let stored = held.get(remote)?;
            let id = stored.record.id;
            let change = decide::mark_change(id, stored.record.marks, *mark, *said)?;
            Some((id, stored.record.thread, *mark, *said, change))
        })
        .collect();
    let said: Vec<_> = differing
        .iter()
        .map(|(id, _, mark, said, _)| (*id, *mark, *said))
        .collect();
    message::set_reply_marks(write, &said).await?;
    for (_, thread, _, _, change) in differing {
        done.record(Some(thread), [change]);
    }
    Ok(())
}

/// Flag colours, where the server keeps keywords. Where it does not, the list is empty and the
/// colour held here stands.
async fn colours(
    write: &mut Write,
    chunk: &Ingest,
    held: &Held,
    done: &mut Done,
) -> Result<(), StoreError> {
    let differing: Vec<(ThreadId, Change)> = chunk
        .flag_colors
        .iter()
        .filter_map(|(remote, hue)| {
            let stored = held.get(remote)?;
            decide::hue_change(stored.record.id, stored.record.flag, *hue)
                .map(|change| (stored.record.thread, change))
        })
        .collect();
    let hues: Vec<_> = differing
        .iter()
        .filter_map(|(_, change)| match change {
            Change::MessageFlag(id, hue) => Some((*id, *hue)),
            _ => None,
        })
        .collect();
    message::set_flag(write, &hues).await?;
    for (thread, change) in differing {
        done.record(Some(thread), [change]);
    }
    Ok(())
}

/// Labels the server reports, where it has them: Gmail, and keywords on a plain IMAP server.
///
/// The list is complete rather than additive, like flags: a label the server no longer lists has
/// been removed there, and a client that only ever adds accumulates labels the person deleted
/// years ago. So the difference is applied in both directions, and only the difference: writing
/// every membership every pass would fill the change log with nothing.
///
/// As keywords, a name is matched by the keyword it makes, and a label with no keyword is this
/// computer's alone: the server cannot have taken it away.
async fn label_names(
    write: &mut Write,
    account: &AccountId,
    chunk: &Ingest,
    held: &Held,
    done: &mut Done,
) -> Result<(), StoreError> {
    if chunk.label_names.is_empty() {
        return Ok(());
    }
    let mut keyed = keyed_labels(write, account).await?;
    let keeps = match &keyed {
        Some(_) => ServerLabels::Keywords,
        None => ServerLabels::Supported,
    };
    let queued = outbox::queued_labels(write, account).await?;
    for (address, names) in &chunk.label_names {
        let Some(stored) = held.get(address) else {
            continue;
        };
        let mut wanted = Vec::new();
        let queued = queued.get(&stored.record.id).map_or(&[][..], Vec::as_slice);
        for name in decide::staying(names, queued, keeps) {
            wanted.extend(match keyed.as_mut() {
                Some(keyed) => keyword_label(write, account, keyed, name).await?,
                None => Some(label_named(write, account, name, LabelOrigin::Provider).await?),
            });
        }
        let ids: Option<Vec<LabelId>> = keyed
            .as_ref()
            .map(|keyed| keyed.iter().map(|(id, _)| *id).collect());
        let changes = decide::label_changes(
            stored.record.id,
            &stored.record.labels,
            &wanted,
            ids.as_deref(),
        );
        let memberships: Vec<(MessageId, LabelId, Membership)> = changes
            .iter()
            .filter_map(|change| match change {
                Change::MessageLabel(message, label, membership) => {
                    Some((*message, *label, *membership))
                }
                _ => None,
            })
            .collect();
        message::change_labels(write, &memberships).await?;
        done.record(
            (!changes.is_empty()).then_some(stored.record.thread),
            changes,
        );
    }
    Ok(())
}

/// The labels of `account` that have a keyword, each with it, when the account keeps its labels
/// as keywords; `None` when it does not.
async fn keyed_labels(
    write: &mut Write,
    account: &AccountId,
) -> Result<Option<Vec<(LabelId, String)>>, StoreError> {
    let keeps = account::caps(write, account)
        .await?
        .is_some_and(|caps| caps.labels == ServerLabels::Keywords);
    if !keeps {
        return Ok(None);
    }
    Ok(Some(
        label::list(write, account)
            .await?
            .into_iter()
            .filter_map(|label| label_keyword(&label.name).map(|keyword| (label.id, keyword)))
            .collect(),
    ))
}

/// The label the keyword-born `name` stands for, made if no label has its keyword; `keyed` learns
/// one made here. `None` when the name makes no keyword.
async fn keyword_label(
    write: &mut Write,
    account: &AccountId,
    keyed: &mut Vec<(LabelId, String)>,
    name: &str,
) -> Result<Option<LabelId>, StoreError> {
    match decide::keyword_label(keyed, name) {
        Keyword::NoKeyword => Ok(None),
        Keyword::Held(id) => Ok(Some(id)),
        Keyword::Make { keyword, color } => {
            let made = Label {
                id: LabelId::generate(),
                account: account.clone(),
                name: name.to_owned(),
                color,
                origin: LabelOrigin::User,
            };
            label::insert(write, &made).await?;
            keyed.push((made.id, keyword));
            Ok(Some(made.id))
        }
    }
}

/// An address that has gone from the server: its row goes, and the message with it only when no
/// mailbox still holds it, because vanishing from `INBOX` is what archiving looks like on Gmail.
async fn expunge(
    write: &mut Write,
    account: &AccountId,
    gone: &RemoteRef,
    now: Timestamp,
    done: &mut Done,
) -> Result<(), StoreError> {
    // Deleted on the server: the row goes, with its tombstone and thread id.
    let Some(id) = remote::forget(write, account, gone).await? else {
        return Ok(());
    };
    let Some(stored) = message::get(write, id).await? else {
        return Ok(());
    };
    let remaining: Vec<String> = remote::addresses_of(write, id)
        .await?
        .iter()
        .map(|address| remote::mailbox_of(address).to_owned())
        .collect();
    let roles = folder::roles(write, account).await?;
    let thread = Some(stored.record.thread);
    match decide::after_expunge(
        stored.record.role,
        remote::mailbox_of(gone),
        &remaining,
        &roles,
    ) {
        Expunged::Delete => {
            remote::delete_messages(write, account, &[id], None).await?;
            done.record(thread, [Change::MessageDelete(id)]);
        }
        // Moved out of the inbox by another client, and still held elsewhere.
        Expunged::Refile(role) => {
            message::set_role(write, &[id], role, now).await?;
            done.record(thread, [Change::MessageMailbox(id, role)]);
        }
        Expunged::Keep => {}
    }
    Ok(())
}

/// Lays what the person did that the server has not confirmed back over what the server said,
/// for each conversation the chunk touched. Without it, the poll after a star would see the
/// server's unstarred value and write it, and the star would flip back under the cursor: the
/// change is not wrong, it has not reached the server yet.
pub(super) async fn relayer(
    write: &mut Write,
    account: &AccountId,
    done: &mut Done,
    now: Timestamp,
) -> Result<(), StoreError> {
    let mut layered = Vec::new();
    for thread in &done.threads {
        layered.extend(
            outbox::pending_for_thread(write, *thread)
                .await?
                .into_iter()
                .flat_map(|pending| pending.changes),
        );
    }
    // A label deleted since its change was queued is not there to be put back on.
    if layered
        .iter()
        .any(|change| matches!(change, Change::MessageLabel(..)))
    {
        let labels: HashSet<LabelId> = label::list(write, account)
            .await?
            .into_iter()
            .map(|label| label.id)
            .collect();
        layered.retain(
            |change| !matches!(change, Change::MessageLabel(_, id, _) if !labels.contains(id)),
        );
    }
    if layered.is_empty() {
        return Ok(());
    }
    let patch = Patch {
        id: ChangeId::generate(),
        changes: layered,
    };
    super::apply(write, account, &patch, now).await?;
    done.changes.extend(patch.changes);
    Ok(())
}

#[cfg(test)]
mod tests;
