//! JMAP: HTTPS to a session URL, one request round for the whole account.

use super::{Access, Answer, Pass, Wait, verdict};
use crate::error::CoreError;
use crate::runtime::{JmapEngine, RuntimeError, Searched, Woke};
use crate::sync::live::{lost, pushes, unsupported};
use crate::sync::report::{Done, PassFailure};
use crate::sync::run::{Run, Signed, signed_in};
use crate::sync::{Mode, poll_floor};
use mail_domain::{Filter, Folder, JMAP_ALL, LabelId, MailboxRef, MessageId};
use mail_logic::accounts::Configured;
use mail_logic::schedule::Lost;
use mail_net::time::Clock;
use mail_proto::Storage;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// JMAP.
pub(crate) struct Jmap;

/// An engine for `run`'s account, signed in, with its tokens kept good for as long as it runs.
async fn engine(run: &Run<'_>, mode: Mode) -> Result<JmapEngine, PassFailure> {
    let Signed { held, renewal } = signed_in(run, mode).await?;
    JmapEngine::new(
        run.account.id.clone(),
        run.account.plan.clone(),
        run.store.clone(),
        renewal.unwrap_or_else(|| Arc::new(held)),
    )
    .map(|engine| {
        engine
            .with_wanted(run.wanted.clone())
            .downloading_since(run.account.window.since(run.now))
    })
    .map_err(|e| PassFailure::of("", e))
}

impl Access for Jmap {
    fn pass<'a>(&'a self, run: &'a Run<'a>, pass: Pass<'a>) -> Answer<'a, Done> {
        Box::pin(async move {
            let mut engine = engine(run, pass.mode).await?;
            crate::sync::pass(
                &mut engine,
                &pass.mailboxes,
                run.account,
                pass.cancel,
                run.now,
                pass.emit,
            )
            .await
        })
    }

    fn body<'a>(&'a self, run: &'a Run<'a>, message: MessageId) -> Answer<'a, ()> {
        Box::pin(async move {
            engine(run, Mode::Once)
                .await?
                .fetch_body(message, &CancellationToken::new(), run.now)
                .await
                .map_err(|e| PassFailure::of("cannot download the message: ", e))
        })
    }

    fn search<'a>(
        &'a self,
        run: &'a Run<'a>,
        filter: &'a Filter,
        labels: &'a [(LabelId, String)],
    ) -> Answer<'a, Searched> {
        Box::pin(async move {
            engine(run, Mode::Once)
                .await?
                .search_jmap(filter, labels, run.now)
                .await
                .map_err(|e| PassFailure::of("the server was not searched: ", e))
        })
    }

    fn quota<'a>(&'a self, run: &'a Run<'a>) -> Answer<'a, Option<Storage>> {
        Box::pin(async move {
            engine(run, Mode::Once)
                .await?
                .quota_jmap()
                .await
                .map_err(|e| {
                    PassFailure::of("the server did not say how much storage is used: ", e)
                })
        })
    }

    fn wait<'a>(
        &'a self,
        run: &'a Run<'a>,
        _: &'a str,
        clock: &'a Clock,
    ) -> Answer<'a, Box<dyn Wait>, Lost> {
        Box::pin(async move {
            if !pushes(run.account) {
                return Err(unsupported("this account has no push to wait on"));
            }
            let mut engine = engine(run, Mode::Watch).await?.with_clock(clock.clone());
            engine.connect().await.map_err(|e| lost(&e))?;
            // The stored capabilities said push; the server's own session is the authority.
            if !engine.pushes() {
                return Err(unsupported("the server offers no event source"));
            }
            let waiting: Box<dyn Wait> = Box::new(Pushing {
                engine: Box::new(engine),
                floor: poll_floor(&run.account.caps.watch),
            });
            Ok(waiting)
        })
    }

    fn check_sign_in<'a>(&'a self, run: &'a Run<'a>) -> Answer<'a, (), CoreError> {
        Box::pin(async move {
            let mut engine = engine(run, Mode::Once)
                .await
                .map_err(crate::sync::pass_error)?;
            let asked = engine.connect().await;
            verdict(run, asked)
        })
    }

    /// One mailbox, the whole account: JMAP reports changes across every mailbox at once.
    fn mailboxes(&self, account: &Configured, _: &[Folder]) -> Vec<MailboxRef> {
        vec![MailboxRef {
            account: account.id.clone(),
            path: JMAP_ALL.to_owned(),
        }]
    }
}

/// A JMAP session's event source.
struct Pushing {
    engine: Box<JmapEngine>,
    floor: Duration,
}

impl Wait for Pushing {
    fn wait<'a>(&'a mut self, cancel: &'a CancellationToken) -> Answer<'a, Woke, RuntimeError> {
        Box::pin(self.engine.wait(cancel, self.floor))
    }
}
