//! Raw bytes to a stored [`Message`].
//!
//! This is the seam the protocol crates deliberately cannot cross. A `Message` needs a
//! `MessageId`, a `ThreadId` and a stored `BlobHash`, and none of the three is anything the wire
//! supplies — so `mail-proto` hands back `backend::Told::Fetched { remote, raw }` and the work
//! of turning that into something the store will accept happens here, where the blob store,
//! `mail_domain::mime` and the id space all exist.
//!
//! Three stages, so that the middle one can be tested with the store left out:
//!
//! 1. **Parse** ([`parse`]): bytes to [`parse::Parsed`]. Pure.
//! 2. **Resolve** ([`resolve`]): a batch of parses, the answers the store gave about the
//!    conversations it names ([`resolve::ThreadIndex`]) and the ids it is handed
//!    ([`resolve::Ids`]) to an [`Ingest`] and the rows that go with it. Pure.
//! 3. **Commit** ([`commit`], [`Assembly::write`]): the blobs are put first (idempotent), then
//!    the ingest is written a chunk to a transaction with the rows in the first, so what a
//!    message taught about its sender's keys is kept or lost with the message.
//!
//! The batch is whatever the caller hands in (a fetch band of a few hundred), and its threads
//! are resolved together: what the store is asked is bounded by the batch, never the mailbox.

mod commit;
mod parse;
mod resolve;

use crate::runtime::RuntimeError;
use crate::runtime::pass::hold_folder;
pub use crate::write::Came;
use commit::Gather;
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::*;
use mail_store::{Store, Write, message};
use parse::{Provenance, Reading, learns_from};
use resolve::{Entry, Frame, Ids, Tiebreak, message_key};

/// What arrived, and where from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arrival {
    pub remote: RemoteRef,
    pub raw: Vec<u8>,
}

/// A batch resolved and ready to write: the ingest, and the rows that are written with it.
#[derive(Debug, Clone, PartialEq)]
pub struct Assembly {
    pub ingest: Ingest,
    /// What the messages taught about their senders' keys, kept in the transaction the messages
    /// are written in.
    pub rows: Vec<Row>,
    /// How those of its messages that are new here came to be.
    pub came: Came,
}

impl Assembly {
    /// Write it: the commit stage. `now` stamps what the store records itself.
    ///
    /// The mailbox's folder is held first when no listing has made it, because an address or a
    /// cursor in a folder the store does not hold is refused. If the keys held changed, it says
    /// so ([`crate::runtime::epoch`]), and so it does when only some of the batch was written.
    pub async fn write(
        self,
        store: &Store,
        account: &AccountId,
        now: Timestamp,
    ) -> Result<Patch, RuntimeError> {
        hold_folder(store, &self.ingest.mailbox).await?;
        match crate::write::ingest_as(store, account, self.ingest, &self.rows, self.came, now).await
        {
            Ok(ingested) => {
                if ingested.keys_changed {
                    crate::runtime::epoch::keys_changed();
                }
                Ok(ingested.patch)
            }
            Err(error) => {
                // Some of it was written, and with it perhaps a key.
                if error.written.keys_changed {
                    crate::runtime::epoch::keys_changed();
                }
                Err(error.into())
            }
        }
    }
}

/// Turn fetched bytes into an [`Assembly`] the store can absorb.
///
/// `fallback_date` is the server's own idea of when a message arrived, used when the `Date`
/// header is missing or unparseable. That is common enough in real mail that treating it as an
/// error would reject ordinary messages; it is a fact to record, not a failure.
pub async fn assemble(
    store: &Store,
    account: AccountId,
    mailbox: MailboxRef,
    role: MailboxRole,
    cursor: Option<SyncCursor>,
    arrivals: Vec<Arrival>,
    fallback_date: Timestamp,
) -> Result<Assembly, RuntimeError> {
    assemble_as(
        store,
        account,
        Destination {
            mailbox,
            role,
            came: Came::Kept,
        },
        cursor,
        arrivals,
        Provenance::Wire,
        fallback_date,
    )
    .await
    .map(|assembled| assembled.assembly)
}

/// What [`assemble_as`] made of a batch: the assembly, and which arrivals were not messages.
struct Assembled {
    assembly: Assembly,
    /// The addresses of the arrivals that could not be read.
    unreadable: Vec<RemoteRef>,
}

/// Read each of `items`, whose bytes `raw` names: those that are messages, with what they say, and
/// those that are not, with why.
///
/// Off the runtime's workers: a batch of large messages is long work, and what the window reads
/// and does waits for the same workers.
async fn parse_all<T: Send + 'static>(
    items: Vec<T>,
    raw: fn(&T) -> &[u8],
    how: Reading,
) -> Result<
    (
        Vec<(T, parse::Parsed)>,
        Vec<(T, mail_domain::mime::MimeError)>,
    ),
    RuntimeError,
> {
    let parsing = tokio::task::spawn_blocking(move || {
        let (mut read, mut failed) = (Vec::with_capacity(items.len()), Vec::new());
        for item in items {
            match parse::parse(raw(&item), how) {
                Ok(parsed) => read.push((item, parsed)),
                Err(why) => failed.push((item, why)),
            }
        }
        (read, failed)
    });
    match parsing.await {
        Ok(parsed) => Ok(parsed),
        // A panic is the caller's, as if it had parsed here.
        Err(ended) => match ended.try_into_panic() {
            Ok(panic) => std::panic::resume_unwind(panic),
            // Nothing cancels it but the runtime ending, and this with it.
            Err(_) => Err(RuntimeError::Cancelled),
        },
    }
}

async fn assemble_as(
    store: &Store,
    account: AccountId,
    into: Destination,
    cursor: Option<SyncCursor>,
    arrivals: Vec<Arrival>,
    provenance: Provenance,
    fallback_date: Timestamp,
) -> Result<Assembled, RuntimeError> {
    let how = Reading {
        provenance,
        learns: learns_from(into.role),
        at: fallback_date,
    };
    // 1. Parse.
    let (read, failed) = parse_all(arrivals, |arrival| &arrival.raw, how).await?;
    let mut unreadable = Vec::new();
    for (arrival, why) in failed {
        // A message we cannot parse is skipped, not fatal. One malformed message in a maildrop
        // of two thousand must not stop the other 1999 arriving. It is counted and said, though:
        // the pass's cursor moves past it, so nothing will fetch it again.
        log::warn!(
            "a message in {} could not be read and was skipped: {why}",
            into.mailbox.path
        );
        unreadable.push(arrival.remote);
    }
    // Blobs, and what the store knows of the conversations the batch names.
    let gathered: Vec<Gather<'_>> = read
        .iter()
        .map(|(arrival, parsed)| Gather {
            raw: &arrival.raw,
            parsed,
            remote: Some(&arrival.remote),
        })
        .collect();
    let index = {
        let mut write = store.write().await?;
        let index = commit::gather(&mut write, &account, &gathered).await?;
        write.commit().await?;
        index
    };
    // 2. Resolve.
    let came = into.came;
    let frame = Frame {
        account: &account,
        fallback: fallback_date,
    };
    let batch: Vec<(&RemoteRef, &parse::Parsed)> = read
        .iter()
        .map(|(arrival, parsed)| (&arrival.remote, parsed))
        .collect();
    let resolved = resolve::resolve(
        &frame,
        into,
        cursor,
        &index,
        &batch,
        &mut Ids {
            message: &mut MessageId::generate,
            thread: &mut ThreadId::generate,
            blob: &|digest| BlobHash::from_bytes(*digest.as_bytes()),
        },
    );
    Ok(Assembled {
        assembly: Assembly {
            ingest: resolved.ingest,
            rows: resolved.rows,
            came,
        },
        unreadable,
    })
}

/// One message to keep with no server address, and where the file it came from put it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keep {
    pub raw: Vec<u8>,
    pub placement: mail_domain::archive::Placement,
}

/// What [`keep`] did with a batch.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Kept {
    /// Messages new to the account.
    pub added: usize,
    /// Messages it already held, by identity; only their labels may have grown.
    pub already: usize,
    /// Bytes that were not a message at all.
    pub unreadable: usize,
}

/// Keep a batch of messages that no server holds, through the same parse, identity and
/// threading as a sync — imported mail, or an upload whose server did not say where it went.
///
/// The identity of a message with no `Message-ID` is a digest of its fields and its bytes, so
/// importing the same file again finds the same identity and keeps nothing twice.
///
/// Written in `write`, which the caller commits.
pub async fn keep(
    write: &mut Write,
    account: AccountId,
    batch: Vec<Keep>,
    fallback_date: Timestamp,
) -> Result<Kept, RuntimeError> {
    let (kept, unreadable) = prepare(write, &account, batch, fallback_date).await?;
    let offered = kept.len();
    let patch =
        crate::write::import(write, &account, Import { messages: kept }, fallback_date).await?;
    let added = patch
        .changes
        .iter()
        .filter(|c| matches!(c, Change::MessageUpsert(_)))
        .count();
    Ok(Kept {
        added,
        already: offered - added,
        unreadable,
    })
}

/// Keep the copy of a message this client has just submitted, in Sent, for an account whose
/// server files none (POP3): the only copy of what the user sent is the one kept here.
///
/// `raw` is the bytes the submission server was handed, so the copy is what went, not what the
/// draft says now. Read, since the user wrote it. Threaded like any arrival, so a reply joins
/// the conversation it answers. Kept with no server address, so no sync can take it away.
///
/// The stored message, or `None` for bytes that do not parse as a message, which a submission
/// this client built never is.
pub async fn sent(
    store: &Store,
    account: AccountId,
    raw: Vec<u8>,
    at: Timestamp,
) -> Result<Option<MessageId>, RuntimeError> {
    let placement =
        mail_domain::archive::Placement::new(MailboxRole::Sent, vec![SystemFlag::Seen], Vec::new());
    let mut write = store.write().await?;
    let (kept, _) = prepare(&mut write, &account, vec![Keep { raw, placement }], at).await?;
    let Some(first) = kept.first() else {
        return Ok(None);
    };
    let (fresh, key) = (first.message.id, first.key.clone());
    let patch = crate::write::import(&mut write, &account, Import { messages: kept }, at).await?;
    let added = patch
        .changes
        .iter()
        .any(|c| matches!(c, Change::MessageUpsert(m) if m.id == fresh));
    let held = match (added, key) {
        (true, _) => Some(fresh),
        // Already held: the same submission settled twice, or a copy of it already fetched.
        (false, MessageKey::Rfc(rfc_id)) => {
            message::by_rfc_id(&mut write, &account, &rfc_id).await?
        }
        (false, _) => None,
    };
    write.commit().await?;
    Ok(held)
}

/// Parse, store and thread a batch for [`keep`]: what to import, and how many were not
/// messages at all.
async fn prepare(
    write: &mut Write,
    account: &AccountId,
    batch: Vec<Keep>,
    fallback_date: Timestamp,
) -> Result<(Vec<mail_domain::Kept>, usize), RuntimeError> {
    // Imported mail teaches nothing about anyone's keys: it is not mail from them to us.
    let how = Reading {
        provenance: Provenance::Wire,
        learns: false,
        at: fallback_date,
    };
    let (read, failed) = parse_all(batch, |item| &item.raw, how).await?;
    let unreadable = failed.len();
    let gathered: Vec<Gather<'_>> = read
        .iter()
        .map(|(item, parsed)| Gather {
            raw: &item.raw,
            parsed,
            remote: None,
        })
        .collect();
    let index = commit::gather(write, account, &gathered).await?;
    let frame = Frame {
        account,
        fallback: fallback_date,
    };
    let entries: Vec<Entry<'_>> = read
        .iter()
        .map(|(item, parsed)| Entry {
            parsed,
            key: message_key(&parsed.fields, Tiebreak::Bytes(&parsed.digest)),
            role: item.placement.role,
            provider: None,
        })
        .collect();
    let kept: Vec<mail_domain::Kept> = resolve::messages(
        &frame,
        &index,
        &entries,
        &mut Ids {
            message: &mut MessageId::generate,
            thread: &mut ThreadId::generate,
            blob: &|digest| BlobHash::from_bytes(*digest.as_bytes()),
        },
    )
    .into_iter()
    .zip(read)
    .map(|(mut message, (item, parsed))| {
        let placement = item.placement;
        message.read = placement.read();
        message.star = placement.star();
        message.marks = placement.marks();
        mail_domain::Kept {
            key: message.key.clone(),
            raw: BlobHash::from_bytes(*parsed.digest.as_bytes()),
            message,
            labels: placement.labels,
        }
    })
    .collect();
    Ok((kept, unreadable))
}

/// Keep a message just uploaded to `into`, at the address the server gave it (`APPENDUID`).
///
/// Recorded now rather than left for the next sync to find, so that importing the same file
/// again sees the message as already there and uploads nothing — and so the next sync, finding
/// this UID already mapped, does not fetch it back.
pub async fn appended(
    store: &Store,
    account: AccountId,
    into: Destination,
    remote: RemoteRef,
    raw: Vec<u8>,
    flags: &[SystemFlag],
    fallback_date: Timestamp,
) -> Result<Patch, RuntimeError> {
    let Assembly {
        mut ingest,
        rows,
        came,
    } = assemble_as(
        store,
        account.clone(),
        into,
        None,
        vec![Arrival { remote, raw }],
        Provenance::Wire,
        fallback_date,
    )
    .await?
    .assembly;
    for fetched in &mut ingest.messages {
        if flags.contains(&SystemFlag::Seen) {
            fetched.message.read = ReadState::Read;
        }
        if flags.contains(&SystemFlag::Flagged) {
            fetched.message.star = Star::Starred;
        }
        if flags.contains(&SystemFlag::Answered) {
            fetched.message.marks = fetched.message.marks.with(ReplyMark::Replied);
        }
    }
    Assembly { ingest, rows, came }
        .write(store, &account, fallback_date)
        .await
}

/// Headers only, for the pass that must not mark anything read, counting what was not a message.
///
/// Identical to [`assemble`] except the body is [`Body::Absent`] — which is why that variant
/// exists. A message listed from its headers is a real message, not a broken one.
async fn assemble_headers_counted(
    store: &Store,
    account: AccountId,
    into: Destination,
    cursor: Option<SyncCursor>,
    arrivals: Vec<Arrival>,
    fallback_date: Timestamp,
) -> Result<Assembled, RuntimeError> {
    let mut assembled = assemble_as(
        store,
        account,
        into,
        cursor,
        arrivals,
        Provenance::Wire,
        fallback_date,
    )
    .await?;
    for fetched in &mut assembled.assembly.ingest.messages {
        fetched.message.body = Body::Absent;
    }
    Ok(assembled)
}

/// The identity [`keep`] gives a message: what an import asks the store about before it
/// uploads anything, so the answer matches what keeping it would have recorded.
pub fn identity(fields: &mail_domain::mime::Parsed, raw: &[u8]) -> MessageKey {
    message_key(fields, Tiebreak::Bytes(&blake3::hash(raw)))
}

/// Absorb fetched bytes into the store, returning what changed.
pub async fn absorb(
    store: &Store,
    account: AccountId,
    mailbox: MailboxRef,
    cursor: Option<SyncCursor>,
    arrivals: Vec<Arrival>,
    headers_only: bool,
    fallback_date: Timestamp,
) -> Result<Patch, RuntimeError> {
    absorb_into(
        store,
        account,
        Destination {
            mailbox,
            role: MailboxRole::Inbox,
            came: Came::Kept,
        },
        cursor,
        arrivals,
        headers_only,
        fallback_date,
    )
    .await
}

/// Where a batch of mail is being absorbed: the mailbox, and what that mailbox is *for*.
///
/// One value rather than two arguments because they are one fact — a folder and its role are
/// never chosen independently — and because seven arguments is where this function was already.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    pub mailbox: MailboxRef,
    pub role: MailboxRole,
    /// How a message new here came to be: with a pass, by a search, or kept by this client.
    pub came: Came,
}

/// The same, told which role the mailbox serves.
///
/// Every absorbed message used to be `MailboxRole::Inbox` whatever folder it came from, which
/// was invisible while only `INBOX` was ever synced. The moment a second folder is fetched it
/// stops being invisible: mail from Sent would be listed in the inbox and archiving it would be
/// the only way to make it go away.
pub async fn absorb_into(
    store: &Store,
    account: AccountId,
    into: Destination,
    cursor: Option<SyncCursor>,
    arrivals: Vec<Arrival>,
    headers_only: bool,
    fallback_date: Timestamp,
) -> Result<Patch, RuntimeError> {
    absorb_counted(
        store,
        account,
        into,
        cursor,
        arrivals,
        headers_only,
        fallback_date,
    )
    .await
    .map(|absorbed| absorbed.patch)
}

/// What [`absorb_counted`] did with a batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Absorbed {
    /// What changed in the store.
    pub patch: Patch,
    /// Arrivals that could not be read as messages, and were skipped (and logged). A pass says
    /// how many, because its cursor has moved past them and nothing will fetch them again.
    pub unreadable: usize,
    /// Where each of them is on the server, so a pass can leave them be for a while rather than
    /// ask for the same bytes again.
    pub skipped: Vec<RemoteRef>,
}

/// [`absorb_into`], saying how many arrivals were not messages: what a pass absorbs through,
/// so the count reaches the person and not only the log.
pub async fn absorb_counted(
    store: &Store,
    account: AccountId,
    into: Destination,
    cursor: Option<SyncCursor>,
    arrivals: Vec<Arrival>,
    headers_only: bool,
    fallback_date: Timestamp,
) -> Result<Absorbed, RuntimeError> {
    let Assembled {
        assembly,
        unreadable,
    } = if headers_only {
        assemble_headers_counted(
            store,
            account.clone(),
            into,
            cursor,
            arrivals,
            fallback_date,
        )
        .await?
    } else {
        assemble_as(
            store,
            account.clone(),
            into,
            cursor,
            arrivals,
            Provenance::Wire,
            fallback_date,
        )
        .await?
    };
    let patch = assembly.write(store, &account, fallback_date).await?;
    Ok(Absorbed {
        patch,
        unreadable: unreadable.len(),
        skipped: unreadable,
    })
}

/// Absorb messages rebuilt from their sections, reading which parts were left on the server.
///
/// A separate entry point rather than a flag on [`Arrival`], so that a caller holding bytes off
/// the wire has no way to ask for them to be believed.
pub async fn absorb_rebuilt_into(
    store: &Store,
    account: AccountId,
    into: Destination,
    arrivals: Vec<Arrival>,
    fallback_date: Timestamp,
) -> Result<Patch, RuntimeError> {
    assemble_as(
        store,
        account.clone(),
        into,
        None,
        arrivals,
        Provenance::Rebuilt,
        fallback_date,
    )
    .await?
    .assembly
    .write(store, &account, fallback_date)
    .await
}
