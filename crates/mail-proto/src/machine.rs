//! The one shape every protocol machine has.
//!
//! This module is part of the frozen interface (see `CONTRIBUTING.md`). Sessions and
//! backends share it, which is why a backend test is a byte transcript exactly like a session
//! test, and why there is no separate adapter crate.

use mail_domain::{AccountCaps, Folder, Ingest, ProtoOp, RemoteRef, Tls};

pub use crate::error::{ProtoError, Refusal};

/// What a machine wants done before it can continue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IoNeed {
    Write(Vec<u8>),
    /// More bytes. A machine asks for this repeatedly while a response is still incomplete.
    Read,
    OpenTls {
        host: String,
        port: u16,
        mode: Tls,
    },
    /// Compress everything on the connection from here on, both ways, as raw DEFLATE (RFC 1951)
    /// flushed at the end of each write: IMAP `COMPRESS DEFLATE` (RFC 4978) was accepted, and the
    /// next byte either side sends is compressed.
    ///
    /// Satisfied with nothing fed back, like a write. Whatever follows in the same list is
    /// already compressed.
    ///
    /// `leftover` is what the machine had already read past the accepting `OK` line: compressed
    /// bytes, to be inflated and handed back by the next read before the socket is read again.
    Deflate {
        leftover: Vec<u8>,
    },
}

/// What happened, fed back into the machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IoReady {
    Bytes(Vec<u8>),
    Eof,
    TlsOpen,
    /// Everything asked for was done and has no answer to give (writes, a compression switch):
    /// the machine says what it wants next.
    Woke,
    /// The runtime is asking the machine to wind down gracefully and yield control — the user
    /// acted while an IDLE was outstanding, and the connection is wanted for a command.
    ///
    /// This is the whole cancellation story. A machine that can be interrupted must respond by
    /// emitting whatever the protocol requires (`DONE` for IMAP IDLE) and then finishing.
    Interrupt,
}

/// Where a machine is after being fed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress<T> {
    /// Satisfy these, in order, then feed the results back.
    Need(Vec<IoNeed>),
    Done(T),
    Failed(ProtoError),
}

/// A protocol state machine.
///
/// The runtime owns the loop. A machine never asks for bytes itself, which is what keeps this
/// crate free of `async`, makes every transition replayable from a transcript, and leaves the
/// runtime free to `select!` a machine against a cancellation channel.
pub trait Machine {
    /// What this machine produces when it finishes.
    type Out;

    /// Begin. Called once, before any [`Machine::feed`].
    fn start(&mut self) -> Progress<Self::Out>;

    /// Advance on the result of a previously-returned [`IoNeed`].
    fn feed(&mut self, ready: IoReady) -> Progress<Self::Out>;
}

/// What a [`Backend`] produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtoOutcome {
    Ingested(Box<Ingest>),
    Caps(Box<AccountCaps>),
    /// What [`ProtoOp::ListFolders`] found: the roles folded into the capabilities, as before,
    /// and every mailbox the server lists, with whether the user follows it.
    ///
    /// Its own variant rather than more fields on `Caps`, because only a listing has folders
    /// to report, and a `Caps` carrying an empty list would be indistinguishable from a server
    /// with no mailboxes.
    Folders {
        caps: Box<AccountCaps>,
        listed: Vec<Folder>,
    },
    /// Flags, labels or mailbox membership are now confirmed on the server.
    Applied,
    /// Messages were moved into another mailbox, and each address they had names nothing now.
    ///
    /// Its own variant rather than [`ProtoOutcome::Applied`], because the caller must act on it:
    /// an operation queued behind the move and sent to the old address is answered OK and does
    /// nothing, since a UID set naming no message is not an error (RFC 9051 §6.4.8).
    Moved(Vec<Moved>),
    /// Messages were copied into another mailbox, and stay where they were: each address they
    /// had still names them, and each copy's, where the server said it, names them too.
    ///
    /// Its own variant for the same reason as [`ProtoOutcome::Moved`]: the caller keeps the new
    /// addresses, so the sync of the destination finds the copies held.
    Copied(Vec<Moved>),
    /// A message was uploaded. `remote` is where it landed, when the server said
    /// (`APPENDUID`, RFC 4315); `None` when it did not, and then only a later sync finds it.
    Appended {
        remote: Option<RemoteRef>,
    },
    Submitted {
        /// Where the sent copy landed, when the server filed one. `None` on POP3.
        remote: Option<RemoteRef>,
    },
    /// One message's raw bytes, as the server gave them.
    ///
    /// Not folded into [`ProtoOutcome::Ingested`] because an `Ingest` carries fully-built
    /// `Message` values, and a protocol machine cannot build one: a `Message` needs a
    /// `MessageId`, a `ThreadId` and a stored `BlobId`, none of which the wire supplies. The
    /// runtime stores the bytes, assigns the ids, and parses.
    Fetched {
        /// One entry per message the batch retrieved, in arrival order.
        items: Vec<(RemoteRef, Vec<u8>)>,
        /// What the server said about each message's state, where it said anything.
        ///
        /// The header fetch asks for `FLAGS` alongside the headers and this is where they
        /// arrive. They used to be asked for and dropped on the floor, so every message was
        /// built unread and unstarred no matter what the server reported. A flag sweep later
        /// corrected the ones it happened to look at — and on a CONDSTORE server it asks
        /// `CHANGEDSINCE`, which never revisits old mail, so anything found by backfill stayed
        /// unread for ever. On a real account that was 177 of every 200 messages.
        ///
        /// Empty on POP3, which has no server-side flags at all.
        flags: Vec<(RemoteRef, mail_domain::ReadState, mail_domain::Star)>,
        /// Each message's flag colour, from the same `FLAGS`, where the server keeps keywords;
        /// [`mail_domain::Ingest::flag_colors`] says how it is applied.
        flag_colors: Vec<(RemoteRef, mail_domain::Hue)>,
        /// Each message's labels read from its keywords, where labels are keywords
        /// ([`mail_domain::ServerLabels::Keywords`]); empty everywhere else. Complete, as
        /// [`mail_domain::Ingest::label_names`] is.
        label_names: Vec<(RemoteRef, Vec<String>)>,
    },
    /// A watch saw activity. The runtime schedules a fetch; the machine does not do it itself.
    Woken,
    /// A `QRESYNC` select: what changed, and what the server says was expunged.
    ///
    /// Not [`ProtoOutcome::Ingested`], because the caller must treat it differently and getting
    /// that wrong is catastrophic. After a full listing the caller diffs what it holds against
    /// what the server listed; this lists nothing, so the same diff would conclude that every
    /// message in the mailbox had been deleted.
    ///
    /// `vanished` is UID ranges exactly as the server sent them, not expanded: a server may
    /// report `1:4294967295`, and only the caller knows which of those UIDs it ever held.
    /// `ingest.gone` is empty; the caller fills it.
    Resynced {
        ingest: Box<Ingest>,
        vanished: Vec<(u32, u32)>,
    },
    /// Each message's MIME tree, for [`ProtoOp::FetchStructure`]. A message the server
    /// described in a way that cannot be rebuilt — a multipart with no boundary — is left out,
    /// and the caller fetches it whole.
    ///
    /// [`ProtoOp::FetchStructure`]: mail_domain::ProtoOp::FetchStructure
    Structures(Vec<(RemoteRef, mail_domain::PartTree)>),
    /// The sections asked for, by name, as the server sent them: still transfer-encoded.
    Sections {
        remote: RemoteRef,
        parts: Vec<(String, Vec<u8>)>,
    },
}

/// One message moved or copied into another mailbox: the address it had, and the one it has
/// there now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moved {
    pub from: RemoteRef,
    /// Where the server said it put the message (`COPYUID`, RFC 4315), or `None` where it did
    /// not say. Then only a later sync of the destination finds it, and `from` is still not
    /// where it is.
    pub to: Option<RemoteRef>,
}

/// Turns a [`ProtoOp`] into a walk of the relevant session, then into domain values.
///
/// Same shape as [`Machine`], deliberately.
pub trait Backend {
    /// Whether `op` can go on the connection the last operation finished on, greeted and signed
    /// in already, and if so, that the next [`Backend::begin`] is to put it there.
    ///
    /// Asked just before that `begin`, and only of a connection the last operation finished on
    /// cleanly. Not by default: a backend that cannot has a new connection for every operation.
    fn resume(&mut self, _op: &ProtoOp) -> bool {
        false
    }

    /// The bytes that end, politely, the connection the last operation finished on (IMAP's
    /// `LOGOUT`), and the backend forgets it: the next operation has a new one. `None` when
    /// there is nothing to say, as by default.
    fn farewell(&mut self) -> Option<Vec<u8>> {
        None
    }

    /// Begin work on `op`. Called once per operation.
    fn begin(&mut self, op: ProtoOp) -> Progress<ProtoOutcome>;

    /// Advance on the result of a previously-returned [`IoNeed`].
    fn feed(&mut self, ready: IoReady) -> Progress<ProtoOutcome>;

    /// What this backend believes the server supports. Refreshed by [`ProtoOp::FetchCaps`].
    fn caps(&self) -> &AccountCaps;

    /// What the last survey found: every address the server holds, with a size where the
    /// protocol reports one.
    ///
    /// This exists because on a **first** sync the store knows nothing, so asking it what is
    /// missing returns an empty list and the client fetches nothing at all — silently, with no
    /// error, which is exactly how it behaved until an end-to-end test caught it. The server's
    /// own listing is the only source of truth before anything has been stored.
    ///
    /// Empty by default: a protocol that cannot enumerate a mailbox up front has nothing to
    /// report here, and the caller falls back to what the store knows.
    fn surveyed(&self) -> Vec<(RemoteRef, u64)> {
        Vec::new()
    }

    /// Hand over the bytes for the next [`ProtoOp::Append`].
    ///
    /// Defaulted to nothing, because most backends have no folders to append into: POP3 has one
    /// implicit maildrop and SMTP is not a store at all. A backend that ignores this will refuse
    /// the `Append` itself, which is the honest answer rather than a silent success.
    ///
    /// Separate from the op for the same reason `SmtpBackend::stage` is: the op names a
    /// `BlobId`, and resolving one means reading the blob store, which is above this crate.
    fn stage_append(&mut self, _raw: Vec<u8>) {}
}
