//! Microsoft Graph: HTTPS to a fixed host, with a Graph token beside the sign-in's own.

use super::{Access, Answer, Pass, Wait, refuse};
use crate::engine::AccountEngine;
use crate::error::Logged;
use crate::net::time::Clock;
use crate::runtime::graph::push::Listener;
use crate::runtime::graph::read::OverHttp;
use crate::runtime::{RuntimeError, Searched, Woke};
use crate::sync::error::PassError;
use crate::sync::graph_push::relayed;
use crate::sync::live::{lost, unsupported};
use crate::sync::report::{Done, PassFailure};
use crate::sync::run::{Run, Signed, signed_in};
use crate::sync::{Mode, fetch_folder, graph_engine, poll_floor, sending_token};
use mail_domain::AuthPlan;
use mail_domain::{Filter, LabelId, MessageId};
use mail_logic::schedule::Lost;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Microsoft Graph.
pub(crate) struct Graph;

/// An engine for `run`'s account, signed in. The Graph token it reads with is the caller's to
/// have made sure of ([`sending_token`]).
async fn built(run: &Run<'_>, mode: Mode) -> Result<AccountEngine<OverHttp>, PassFailure> {
    let Signed { renewal, .. } = signed_in(run, mode).await?;
    let engine = graph_engine(run.store, run.account, run.secrets.clone())
        .map_err(|e| PassFailure::of("", e))?
        .with_wanted(run.wanted.clone());
    Ok(match renewal {
        Some(source) => engine.with_tokens(source),
        None => engine,
    })
}

/// [`built`], after making sure of a Graph token valid now.
async fn signed_engine(run: &Run<'_>) -> Result<AccountEngine<OverHttp>, PassFailure> {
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
            let mut engine = signed_engine(run).await?;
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
            let client = crate::secrets::clients::client(
                run.registry,
                mail_accounts::issuer_to_service(*issuer),
            )
            .ok_or_else(|| {
                Lost::from(PassFailure::reauth(PassError::NoClientId {
                    issuer: *issuer,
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
