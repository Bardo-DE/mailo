//! What a sync pass found, kept as data.
//!
//! Each account's pass ends as a [`PassEnd`], and what the caller needs to *act* on is in it as
//! values: which account is waiting on a sign-in, which is backing off and for how long, and
//! which folder is at fault. None of that can be read back out of a sentence, so no sentence is
//! made here; the window and the command line each word a [`PassEnd`] for themselves.

pub use crate::runtime::pass::Look;
use mail_logic::remedy::Offer;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use crate::runtime::pass::Verdict;
use crate::runtime::{RuntimeError, SyncReport};
use mail_backends::graph::GraphError;
use mail_domain::AccountId;
use mail_domain::{MessageId, Retry, Retryable};
use mail_proto::ProtoError;
use tokio_util::sync::CancellationToken;

use super::error::PassError;
use crate::fetch::Pause;
pub use crate::fetch::Trouble;

/// What one account's pass fetched and settled. [`SyncReport`] without its trouble, which is
/// kept as [`Trouble`] so that each piece of it carries its decision.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counts {
    pub headers_fetched: usize,
    pub bodies_fetched: usize,
    /// Attachments kept offline by this pass.
    pub parts_fetched: usize,
    pub outbox_settled: usize,
    /// Messages handed to the submission server and accepted.
    pub submitted: usize,
    /// Messages uploaded into a mailbox by the outbox.
    pub appended: usize,
    /// Still queued when the pass ended, waiting on a retry.
    pub still_queued: usize,
    /// Messages this pass stored for the first time, in order.
    pub arrived: Vec<MessageId>,
    /// Arrived messages a rule acted on, with the rules that did.
    pub ruled: Vec<(MessageId, Vec<String>)>,
    /// Arrived messages a rule asked to be told of, however quiet they would otherwise be.
    pub noted: Vec<MessageId>,
}

/// What a pass found on one account that reached the server and ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountReport {
    pub account: AccountId,
    pub address: String,
    pub counts: Counts,
    pub trouble: Vec<Trouble>,
}

/// How one account's pass ended.
#[derive(Debug, Clone)]
pub enum PassEnd {
    /// It ran. Some of it may still have gone wrong: see [`AccountReport::trouble`].
    Finished(AccountReport),
    /// It could not run at all: no credential, no connection, a refused sign-in.
    Failed {
        account: AccountId,
        address: String,
        retry: Retry,
        /// What went wrong, kept as the typed error so nothing reads it back out of a sentence.
        error: Arc<PassError>,
        /// Why the server is to be left alone, when `retry` says to wait.
        pause: Pause,
        /// What the person can do about it that neither waiting nor signing in again would.
        offer: Option<Offer>,
    },
    /// The caller's cancel signal ended it.
    Cancelled { account: AccountId, address: String },
}

/// The server will not serve the account over the protocol it was reached by: it refused a
/// sign-in its issuer stands by (`RuntimeError::RefusedFresh`), or listed no inbox
/// (`RuntimeError::NoInbox`). Nothing about the credential or the network, so no retry and no
/// new sign-in changes it; what the account is set up with might.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProtocolRefused;

/// A pass's failure to run, before it knows which account it was.
#[derive(Debug)]
pub(crate) struct PassFailure {
    pub retry: Retry,
    /// What kind of wait `retry` asks for. Said only where the error is classified: the delay
    /// alone cannot tell a rate limit from a dropped connection.
    pub pause: Pause,
    /// Whether it was the protocol, not the account, that was refused. Kept while the error is
    /// still typed, so the account's [`Offer`] can be decided once the account is known.
    pub refused: Option<ProtocolRefused>,
    /// What went wrong, as data. Its `Display` is what a person is told.
    pub error: Arc<PassError>,
}

/// An error that knows why a wait after it is a wait.
pub(crate) trait Pauses {
    /// What the server did, as far as this error can tell.
    fn pause(&self) -> Pause;

    /// Whether the server refused the protocol itself ([`ProtocolRefused`]).
    fn refused(&self) -> Option<ProtocolRefused> {
        None
    }
}

impl Pauses for RuntimeError {
    fn pause(&self) -> Pause {
        match self {
            RuntimeError::Net(net) if net.is_unreachable() => Pause::Unreachable,
            RuntimeError::Credential(error) => error.pause(),
            RuntimeError::Proto(ProtoError::UnexpectedEof) => Pause::Unreachable,
            RuntimeError::Proto(ProtoError::Throttled { .. }) => Pause::Throttled,
            // A transient refusal is the server saying "not now", in words of its own.
            RuntimeError::Proto(ProtoError::Refused { text, .. }) => Pause::busy(text),
            // Graph folds a `429` in with `503` (`graph::refused`), so the two cannot be told
            // apart here and are not guessed at.
            RuntimeError::Graph(GraphError::Refused(refused)) => Pause::busy(&refused.detail),
            // Everything else that waits is a server that answered, and answered badly.
            _ => Pause::ServerBusy { said: None },
        }
    }

    fn refused(&self) -> Option<ProtocolRefused> {
        matches!(self, RuntimeError::RefusedFresh(_) | RuntimeError::NoInbox)
            .then_some(ProtocolRefused)
    }
}

impl Pauses for mail_auth::CredentialError {
    fn pause(&self) -> Pause {
        match self {
            mail_auth::CredentialError::Io { .. } => Pause::Unreachable,
            mail_auth::CredentialError::Exchange {
                fault: mail_auth::ExchangeFault::Unreachable,
                said: None,
                ..
            } => Pause::Unreachable,
            mail_auth::CredentialError::Net(net) if net.is_unreachable() => Pause::Unreachable,
            mail_auth::CredentialError::Vault(why)
                if matches!(
                    mail_auth::SecretTrouble::of_vault(why),
                    mail_auth::SecretTrouble::Unreachable(_)
                ) =>
            {
                Pause::Keyring
            }
            // What the token endpoint said, where it said something.
            mail_auth::CredentialError::Exchange {
                said: Some(said), ..
            } => Pause::busy(said),
            _ => Pause::ServerBusy { said: None },
        }
    }
}

/// A store failure is ours, not the server's, and none of the three says so. A wait after one is
/// the same wait, so it takes the mildest.
impl Pauses for mail_store::StoreError {
    fn pause(&self) -> Pause {
        Pause::ServerBusy { said: None }
    }
}

/// Where a pass is, for a window to show. Emitted as each step starts and as it finishes; a
/// step the server gives no total for has `of: None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    Connecting,
    Folders,
    Headers {
        mailbox: String,
        done: u32,
        of: Option<u32>,
    },
    Flags {
        mailbox: String,
    },
    Bodies {
        done: u32,
        of: Option<u32>,
    },
    Sending,
}

/// Where one account's pass reports progress.
pub(crate) type Emit<'a> = Option<&'a (dyn Fn(Progress) + Sync)>;

/// What a watch reports as it goes, for its caller to say.
///
/// A watch has no end to return a report from, so each thing it would have said is handed over
/// as it happens. The caller words them; none of them is a sentence yet.
#[derive(Debug, Clone)]
pub enum Watched {
    /// One account's pass ended.
    Pass(PassEnd),
    /// Waiting on the server failed. The watch connects again, further apart each time.
    WaitFailed { address: String, why: String },
    /// A pass could not start at all, for a reason that is not an account's (no client registry,
    /// a task that stopped). It is tried again at the account's interval, doubling.
    RunFailed { why: String },
    /// What a pass fetched could not be announced on the desktop.
    AnnounceFailed { address: String, why: String },
    /// The follow-up reminders could not be swept.
    RemindersFailed { why: String },
}

/// What a caller can hand a pass beyond the accounts it is to run.
#[derive(Default)]
pub struct Hooks {
    /// Told of each account's progress as the pass goes.
    ///
    /// Owned, and `Send + Sync`, so that a pass can run on a task of its own: what it does is
    /// send the step on to wherever it is wanted.
    pub progress: Option<Arc<dyn Fn(AccountId, Progress) + Send + Sync>>,
    /// A signal per account that ends its pass. An account with none runs to the end.
    pub cancel: BTreeMap<AccountId, CancellationToken>,
    /// What the window is about to read and fetching itself, which the pass's body fetches go
    /// first and around. Nothing, for a pass nobody's window is watching.
    pub wanted: crate::runtime::wanted::Wanted,
    /// When the pass began, as its caller counts it; the handle's clock when not said.
    pub now: Option<jiff::Timestamp>,
    pub look: Look,
}

impl std::fmt::Debug for Hooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hooks")
            .field("progress", &self.progress.as_ref().map(|_| "a sink"))
            .field("cancel", &self.cancel.keys().collect::<Vec<_>>())
            .field("now", &self.now)
            .field("look", &self.look)
            .finish()
    }
}

/// An error a pass can fail with, which says how to wait after it and can be kept as a
/// [`PassError`].
pub(crate) trait Cause: Retryable + Pauses + Sized {
    /// This error as the failure of a step, with `prefix` before what it says.
    fn into_error(self, prefix: &'static str) -> PassError;
}

impl Cause for RuntimeError {
    fn into_error(self, prefix: &'static str) -> PassError {
        PassError::Runtime {
            prefix,
            source: self,
        }
    }
}

impl Cause for mail_auth::CredentialError {
    fn into_error(self, prefix: &'static str) -> PassError {
        PassError::Credential {
            prefix,
            source: self,
        }
    }
}

impl Cause for mail_store::StoreError {
    fn into_error(self, prefix: &'static str) -> PassError {
        PassError::Store {
            prefix,
            source: self,
        }
    }
}

impl PassFailure {
    /// A failure that nothing waits out: asking again gets the same answer.
    pub fn fatal(error: PassError) -> Self {
        PassFailure {
            retry: Retry::Fatal,
            pause: Pause::ServerBusy { said: None },
            refused: None,
            error: Arc::new(error),
        }
    }

    /// A credential that is missing or refused: nothing to wait for, so the pause is not read.
    pub fn reauth(error: PassError) -> Self {
        PassFailure {
            retry: Retry::NeedsReauth,
            pause: Pause::ServerBusy { said: None },
            refused: None,
            error: Arc::new(error),
        }
    }

    /// A typed error, with `prefix` before what it says.
    pub fn of<E: Cause>(prefix: &'static str, e: E) -> Self {
        let (retry, pause, refused) = (e.retry(), e.pause(), e.refused());
        PassFailure {
            retry,
            pause,
            refused,
            error: Arc::new(e.into_error(prefix)),
        }
    }
}

/// What the passes of one account's steps gathered: [`Counts`] and the trouble so far.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Done {
    pub counts: Counts,
    pub trouble: Vec<Trouble>,
}

impl Done {
    /// Record a failure, worded for a person.
    pub fn trouble(&mut self, mailbox: Option<&str>, retry: Retry, why: String) {
        self.trouble.push(Trouble {
            mailbox: mailbox.map(str::to_owned),
            retry,
            why: Some(why),
        });
    }

    /// Record a note an engine worded itself. It carries no classification of its own: it is an
    /// operation given up on, which is what the engine surfaces rather than retries.
    pub fn notes(&mut self, mailbox: Option<&str>, notes: Vec<String>) {
        for note in notes {
            self.trouble(mailbox, Retry::Fatal, note);
        }
    }

    /// Record the refusals an engine's own report carries as flags.
    pub fn flags(&mut self, report: &SyncReport) {
        for retry in report.verdict.retries() {
            self.trouble.push(Trouble {
                mailbox: None,
                retry,
                why: None,
            });
        }
    }

    pub fn of(self, account: &super::Configured) -> AccountReport {
        AccountReport {
            account: account.id.clone(),
            address: account.address.clone(),
            counts: self.counts,
            trouble: self.trouble,
        }
    }
}

/// The first of `trouble` only the person can answer: a refused credential, or a grant gone.
pub(crate) fn person_asked(trouble: &[Trouble]) -> Option<&Trouble> {
    trouble.iter().find(|t| t.retry.needs_person())
}

/// Whether any of `trouble` is one only the person can answer.
pub(crate) fn needs_person(trouble: &[Trouble]) -> bool {
    person_asked(trouble).is_some()
}

/// The longest wait any of `trouble` asked for.
pub(crate) fn hold(trouble: &[Trouble]) -> Option<Duration> {
    Verdict::of(trouble.iter().map(|t| &t.retry)).hold
}

impl PassEnd {
    pub fn account(&self) -> AccountId {
        match self {
            PassEnd::Finished(report) => report.account.clone(),
            PassEnd::Failed { account, .. } | PassEnd::Cancelled { account, .. } => account.clone(),
        }
    }
}

mod event;
pub use event::outcome;
#[cfg(test)]
mod event_tests;
#[cfg(test)]
mod tests;
