//! POP3: one mailbox, downloaded, with the server's copies removed afterwards where the account
//! says so.

use super::{Access, Answer, Pass, verdict};
use crate::error::CoreError;
use crate::runtime::Pop3Engine;
use crate::runtime::pop3::ServerCopies;
use crate::secrets::Credential;
use crate::secrets::tokens::Stored;
use crate::sync::report::{Done, PassFailure};
use crate::sync::run::{Run, Signed, signed_in};
use crate::sync::{Configured, Mode, PassError};
use mail_domain::{MailboxRef, Retryable};
use mail_logic::offline::Remove;
use mail_store::{Store, remote};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// POP3.
pub(crate) struct Pop3;

/// An engine for `run`'s account, signed in with its password.
async fn signed_engine(run: &Run<'_>, mode: Mode) -> Result<Pop3Engine, PassFailure> {
    let Signed { held, renewal } = signed_in(run, mode).await?;
    let account = run.account;
    if !matches!(held.current(), Credential::Password(_)) {
        return Err(PassFailure::fatal(PassError::Pop3NeedsPassword));
    }
    let tokens = renewal.unwrap_or_else(|| {
        Arc::new(Stored::new(
            account.id.clone(),
            &account.plan,
            run.secrets.clone(),
        ))
    });
    let copies = match account.remove {
        Remove::Never => ServerCopies::Kept,
        Remove::AfterDays(_) | Remove::WhenDeleted => ServerCopies::Removable,
    };
    let engine = Pop3Engine::new(
        account.id.clone(),
        account.plan.clone(),
        account.caps.clone(),
        copies,
        run.store.clone(),
        tokens,
    )
    .map_err(|e| PassFailure::of("", e))?;
    Ok(engine.with_wanted(run.wanted.clone()))
}

/// Most server copies one POP3 pass removes. The rest wait for the next pass.
const REMOVED_PER_PASS: u32 = 100;

/// Whose copies [`remove_copies`] removes, from what store, and when.
#[derive(Clone, Copy)]
struct Removing<'a> {
    store: &'a Store,
    account: &'a Configured,
    now: jiff::Timestamp,
}

/// After a POP3 pass, remove the server's copies the account no longer wants there
/// ([`mail_logic::offline::Remove`]): those held here in full and old enough, or those deleted here.
/// A failure is the pass's to say, beside what it fetched; the copies stay on the server, and the
/// next pass asks again.
async fn remove_copies(
    engine: &Pop3Engine,
    removing: &Removing<'_>,
    cancel: &CancellationToken,
    done: &mut Done,
) {
    let Removing {
        store,
        account,
        now,
    } = *removing;
    let inbox = MailboxRef {
        account: account.id.clone(),
        path: "INBOX".to_owned(),
    };
    if matches!(account.remove, Remove::Never) {
        return;
    }
    let chosen = async {
        let mut read = store.read().await?;
        match account.remove {
            Remove::Never => Ok(Vec::new()),
            Remove::AfterDays(days) => {
                let before = now - jiff::SignedDuration::from_hours(24 * i64::from(days.max(1)));
                remote::copies_held_before(&mut read, &inbox, before, REMOVED_PER_PASS).await
            }
            Remove::WhenDeleted => {
                remote::copies_deleted_here(&mut read, &inbox, REMOVED_PER_PASS).await
            }
        }
    }
    .await;
    let removed = match chosen {
        Ok(remotes) => engine.remove_copies(remotes, cancel).await,
        Err(e) => Err(e.into()),
    };
    if let Err(e) = removed {
        done.trouble(
            Some("INBOX"),
            e.retry(),
            format!("removing mail from the server: {e}"),
        );
    }
}

impl Access for Pop3 {
    fn pass<'a>(&'a self, run: &'a Run<'a>, pass: Pass<'a>) -> Answer<'a, Done> {
        Box::pin(async move {
            let mut engine = signed_engine(run, pass.mode)
                .await?
                .downloading_since(run.account.window.since(run.now));
            let mut done = crate::sync::pass(
                &mut engine,
                &pass.mailboxes,
                run.account,
                pass.cancel,
                run.now,
                pass.emit,
            )
            .await?;
            let removing = Removing {
                store: run.store,
                account: run.account,
                now: run.now,
            };
            remove_copies(&engine, &removing, pass.cancel, &mut done).await;
            Ok::<Done, PassFailure>(done)
        })
    }

    fn check_sign_in<'a>(&'a self, run: &'a Run<'a>) -> Answer<'a, (), CoreError> {
        Box::pin(async move {
            let mut engine = signed_engine(run, Mode::Once)
                .await
                .map_err(crate::sync::pass_error)?;
            let asked = engine
                .refresh_caps(&CancellationToken::new(), run.now)
                .await;
            verdict(run, asked)
        })
    }
}
