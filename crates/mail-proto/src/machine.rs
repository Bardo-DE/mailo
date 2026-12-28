//! The one shape every protocol machine has.
//!
//! This module is part of the frozen interface (see `CONTRIBUTING.md`). Every session
//! has it, which is why the test of any of them is a byte transcript.

use mail_domain::Tls;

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
#[derive(Debug)]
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

    /// Whether the machine has to be let finish what it is in the middle of, so that
    /// [`IoReady::Interrupt`] waits: stopped here, nobody would know whether the server did it.
    fn holds(&self) -> bool {
        false
    }
}
