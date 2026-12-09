//! Sans-I/O protocol machines: IMAP, POP3, SMTP, OAuth, and the backends that drive them; JMAP's
//! requests and responses as values (`jmap`); a search typed here as each protocol asks one
//! (`search`).
//!
//! Nothing here opens a socket, spawns a task, or reads a clock. A machine is fed bytes and
//! returns what it needs next; `mail-runtime` owns the loop that satisfies those needs. Tests
//! are byte transcripts — see `tests/traces/FORMAT.md`.

pub mod automatic_replies;
pub mod backend;
pub mod credential;
pub mod diagnose;
pub mod error;
pub mod imap;
pub mod jmap;
pub mod machine;
pub mod mutf7;
pub mod pop3;
pub mod quota;
mod sasl;
pub mod search;
pub mod sieve;
pub mod smtp;

pub use credential::Credential;
pub use diagnose::{Diagnosis, diagnose, diagnose_text};
pub use error::{ProtoError, Refusal};
pub use imap::{
    Access, Completed, ImapAuth, ImapCommand, ImapSession, ImapTranscript, Resume, Untagged,
    has_capability, lacks_capability,
};
pub use machine::{Backend, IoNeed, IoReady, Machine, Moved, Progress, ProtoOutcome};
pub use pop3::{ListEntry, Pop3Command, Pop3Reply, Pop3Session, UidlEntry};
pub use quota::Storage;
pub use smtp::{
    Advertised, Authentication, EhloExtensions, Envelope, Open, ReplyText, SignIn, SizeLimit,
    SmtpReply, SmtpSession, Submission,
};

/// The README's examples, compiled and run as doctests.
#[doc = include_str!("../README.md")]
#[cfg(doctest)]
pub struct ReadmeDoctests;
