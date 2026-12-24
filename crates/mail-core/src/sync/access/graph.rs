//! Microsoft Graph: HTTPS to a fixed host, with a Graph token beside the sign-in's own.

use super::{Access, Answer, Pass, Wait, refuse};
use crate::error::Logged;
use crate::net::time::Clock;
use crate::runtime::graph::push::Listener;
use crate::runtime::{GraphEngine, RuntimeError, Searched, Woke};
use crate::secrets::{Entry, Held, Slot};
use crate::sync::error::PassError;
use crate::sync::graph_push::relayed;
use crate::sync::live::{lost, unsupported};
use crate::sync::report::{Done, PassFailure};
use crate::sync::run::{Run, signed_in};
use crate::sync::{Mode, fetch_folder, poll_floor, sending_token};
use mail_domain::{AuthPlan, Filter, LabelId, MessageId};
use mail_logic::schedule::Lost;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Microsoft Graph.
pub(crate) struct Graph;

/// An engine for `run`'s account, signed in. The Graph token it reads with is the caller's to
/// have made sure of ([`sending_token`]).
async fn built(run: &Run<'_>, mode: Mode) -> Result<GraphEngine, PassFailure> {
    let account = run.account;
    let tokens = match signed_in(run, mode).await?.renewal {
        Some(tokens) => tokens,
        // No client id to renew with: the token kept is presented until it expires.
        None => {
            let kept = Entry::new(&account.id, Slot::OutgoingPassword);
            let token = run
                .secrets
                .get(&kept)
                .await
                .map_err(|e| PassFailure::of("", RuntimeError::from(e)))?;
            Arc::new(Held::new(token))
        }
    };
    GraphEngine::new(
        account.id.clone(),
        &account.plan,
        account.caps.clone(),
        run.store.clone(),
        tokens,
    )
    .map(|engine| engine.with_wanted(run.wanted.clone()))
    .map_err(|e| PassFailure::of("", e))
}

/// [`built`], after making sure of a Graph token valid now.
async fn signed_engine(run: &Run<'_>) -> Result<GraphEngine, PassFailure> {
    sending_token(run.account, &run.secrets, run.registry, run.now).await?;
    built(run, Mode::Once).await
}

impl Access for Graph {
    fn pass<'a>(&'a self, run: &'a Run<'a>, pass: Pass<'a>) -> Answer<'a, Done> {
        Box::pin(async move {
            let mut engine = built(run, pass.mode)
                .await?
                .downloading_since(run.account.window.since(run.now));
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
            let cancel = CancellationToken::new();
            let engine = signed_engine(run).await?;
            engine
                .fetch_body(message, &cancel, run.now)
                .await
                .map_err(|e| PassFailure::of("cannot download the message: ", e))
        })
    }

    fn folder_now<'a>(&'a self, run: &'a Run<'a>, path: &'a str) -> Answer<'a, Done> {
        Box::pin(async move {
            let mut engine = signed_engine(run).await?;
            fetch_folder(&mut engine, run, path).await
        })
    }

    fn search<'a>(
        &'a self,
        run: &'a Run<'a>,
        filter: &'a Filter,
        _: &'a [(LabelId, String)],
    ) -> Answer<'a, Searched> {
        Box::pin(async move {
            signed_engine(run)
                .await?
                .search_graph(filter, run.now)
                .await
                .map_err(|e| PassFailure::of("the server was not searched: ", e))
        })
    }

    /// Through the account's push relay, where it names one: see `crate::runtime::graph::push`.
    /// Without one it is polled, and there is nothing to wait on.
    fn wait<'a>(
        &'a self,
        run: &'a Run<'a>,
        subscriptions: &'a str,
        clock: &'a Clock,
    ) -> Answer<'a, Box<dyn Wait>, Lost> {
        Box::pin(async move {
            let relay = async {
                let mut read = run.store.read().await?;
                Ok::<_, mail_store::StoreError>(relayed(&mut read, run.account).await)
            }
            .await
            .or_log_default("whether Graph is pushed to could not be read");
            if !relay {
                return refuse(run, "be waited on without a push relay").await;
            }
            let AuthPlan::OAuth { issuer, .. } = &run.account.plan.auth else {
                return Err(unsupported("a Graph account signs in with Microsoft"));
            };
            let client = crate::secrets::clients::client(run.registry, issuer)
                .ok_or_else(|| {
                    Lost::from(PassFailure::reauth(PassError::NoClientId {
                        issuer: issuer.clone(),
                    }))
                })?
                .clone();
            let listener = Listener::open(
                run.account.id.clone(),
                &run.account.plan,
                run.store.clone(),
                run.secrets.clone(),
                client,
                subscriptions,
                clock.clone(),
            )
            .await
            .map_err(|e| lost(&e))?;
            let waiting: Box<dyn Wait> = Box::new(Relayed {
                listener: Box::new(listener),
                floor: poll_floor(&run.account.caps.watch),
            });
            Ok(waiting)
        })
    }
}

/// A Graph account's relay.
struct Relayed {
    listener: Box<Listener>,
    floor: Duration,
}

impl Wait for Relayed {
    fn wait<'a>(&'a mut self, cancel: &'a CancellationToken) -> Answer<'a, Woke, RuntimeError> {
        Box::pin(self.listener.wait(cancel, self.floor))
    }
}
