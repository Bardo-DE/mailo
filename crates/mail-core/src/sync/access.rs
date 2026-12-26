//! What an account's incoming protocol *does*, as one trait with an implementor each.
//!
//! [`Incoming`] is the stored name of a protocol and stays an enum; what it can do is
//! [`Incoming::caps`], a table of plain facts. This is the other half: the thing that signs in,
//! builds the protocol's engine and drives it. The protocol is read from the stored plan at run
//! time, so it is a trait object, and [`access`] is the one place in this crate that matches on
//! [`Incoming`] to pick it.
//!
//! An operation a protocol cannot do is a method it does not override, and the default refuses
//! with one sentence that names the protocol ([`refuse`]).

#[cfg(test)]
pub(super) mod fake;
mod graph;
pub(super) mod imap;
mod jmap;
mod local;
mod pop3;

use super::error::{PassError, SyncError};
use super::report::{Done, Emit, PassFailure};
use super::run::Run;
use super::{Configured, Mode, inbox_and_sent};
use crate::error::CoreError;
use crate::runtime::{RuntimeError, Searched, Woke};
use mail_domain::{Filter, Incoming, LabelId, MailboxRef, MessageId};
use mail_logic::schedule::Lost;
use mail_net::time::Clock;
use mail_proto::Storage;
use std::future::Future;
use std::pin::Pin;
use tokio_util::sync::CancellationToken;

/// What an operation on a server answers with: a boxed future, `Send` so that a pass can run on
/// a task of its own.
pub(crate) type Answer<'a, T, E = PassFailure> =
    Pin<Box<dyn Future<Output = Result<T, E>> + Send + 'a>>;

/// What one pass is given beyond the [`Run`]: how long its `now` is good for, the mailboxes to
/// fetch, the signal that stops it, and where it says how far it has got.
pub(crate) struct Pass<'a> {
    pub mode: Mode,
    pub look: crate::runtime::pass::Look,
    pub mailboxes: Vec<MailboxRef>,
    pub cancel: &'a CancellationToken,
    pub emit: Emit<'a>,
}

/// One incoming protocol, driven from an account's stored plan.
///
/// Every method but [`pass`](Self::pass) is for what only some protocols do; the default says
/// the protocol cannot (or, for a quota, that there is none).
pub(crate) trait Access: Send + Sync {
    /// One pass over the account: sign in, fetch, settle the outbox.
    fn pass<'a>(&'a self, run: &'a Run<'a>, pass: Pass<'a>) -> Answer<'a, Done>;

    /// Download one message's body and store it.
    fn body<'a>(&'a self, run: &'a Run<'a>, _message: MessageId) -> Answer<'a, ()> {
        refuse(run, "fetch one message on its own")
    }

    /// Fetch one folder now.
    fn folder_now<'a>(&'a self, run: &'a Run<'a>, _path: &'a str) -> Answer<'a, Done> {
        refuse(run, "fetch one folder")
    }

    /// Search the server for `filter`, and keep what it finds. `labels` is the account's labels
    /// with their names, for `label:`.
    fn search<'a>(
        &'a self,
        run: &'a Run<'a>,
        _filter: &'a Filter,
        _labels: &'a [(LabelId, String)],
    ) -> Answer<'a, Searched> {
        refuse(run, "search the server")
    }

    /// How much storage the server says is used. `None` where it keeps no quota.
    fn quota<'a>(&'a self, _run: &'a Run<'a>) -> Answer<'a, Option<Storage>> {
        Box::pin(std::future::ready(Ok(None)))
    }

    /// Try the account's password against its server, as a pass would, and say what it
    /// answered. Only the two that sign in with one (IMAP, POP3) have anything to try.
    fn check_sign_in<'a>(&'a self, _run: &'a Run<'a>) -> Answer<'a, (), CoreError> {
        Box::pin(std::future::ready(Ok(())))
    }

    /// Sign in and open what waits on the server for news: IDLE, an event source, a push relay.
    /// `subscriptions` is where Graph's subscriptions are made, which a test points at its own
    /// listener. `clock` tells the time and times every wait the watch makes.
    fn wait<'a>(
        &'a self,
        run: &'a Run<'a>,
        _subscriptions: &'a str,
        _clock: &'a Clock,
    ) -> Answer<'a, Box<dyn Wait>, Lost> {
        refuse(run, "be waited on for new mail")
    }

    /// The mailboxes a pass fetches, in the order it fetches them, given the folders the store
    /// holds.
    fn mailboxes(&self, account: &Configured, folders: &[mail_domain::Folder]) -> Vec<MailboxRef> {
        inbox_and_sent(account, folders)
    }
}

/// An open wait on one account's server, which ends when the server has news, the outbox has
/// something due, the floor has passed, or `cancel` fires.
pub(crate) trait Wait: Send {
    fn wait<'a>(&'a mut self, cancel: &'a CancellationToken) -> Answer<'a, Woke, RuntimeError>;
}

/// The protocol `incoming` names. The only match on [`Incoming`] in this crate.
pub(crate) fn access(incoming: &Incoming) -> &'static dyn Access {
    match incoming {
        Incoming::Imap(_) => &imap::Imap,
        Incoming::Pop3 { .. } => &pop3::Pop3,
        Incoming::Graph => &graph::Graph,
        Incoming::Jmap { .. } => &jmap::Jmap,
        Incoming::Local => &local::Local,
    }
}

/// What a protocol that cannot do `what` answers, naming the account and the protocol.
pub(crate) fn refusal(run: &Run<'_>, what: &'static str) -> PassFailure {
    PassFailure::fatal(PassError::Unsupported {
        address: run.account.address.clone(),
        protocol: run.account.plan.incoming.caps().name,
        what,
    })
}

/// [`refusal`], as the answer of an operation.
fn refuse<'a, T: Send + 'a, E: From<PassFailure> + Send + 'a>(
    run: &Run<'_>,
    what: &'static str,
) -> Answer<'a, T, E> {
    Box::pin(std::future::ready(Err(refusal(run, what).into())))
}

/// What a server's answer to a sign-in check says, as the error the person is shown.
fn verdict(run: &Run<'_>, asked: Result<impl Sized, RuntimeError>) -> Result<(), CoreError> {
    let host = run
        .account
        .plan
        .incoming
        .host()
        // Only IMAP and POP3 check a sign-in, and both always name a host.
        .unwrap_or_default()
        .to_owned();
    let login = run.account.plan.username();
    match asked {
        Ok(_) => Ok(()),
        Err(RuntimeError::Proto(mail_proto::ProtoError::AuthRejected(said))) => {
            let login_has_domain = login.contains('@');
            Err(CoreError::from(SyncError::SignInRefused {
                host,
                login,
                said,
                login_has_domain,
            }))
        }
        Err(source) => Err(CoreError::from(SyncError::ServerUnreachable {
            host,
            source,
        })),
    }
}
