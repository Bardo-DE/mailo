//! Fetching one message's body on demand, for a reader that opened a message no sync had
//! reached yet.
//!
//! Modelled on [`SyncOps::fetch_part`](crate::SyncOps). It differs in what it returns. A part download reports
//! prose; this reports a [`Retry`] beside the prose, so the reader can offer "try again" for a
//! dropped connection and "sign in again" for a rejected credential, which are different
//! choices.
//!
//! IMAP, Graph and JMAP address one message by its own reference, so those work. POP3 does not: a
//! message is `RETR`ed by a number that only the session which listed it can resolve, and a
//! single-message fetch has no listing, so the account's sync is the only way a POP3 body
//! arrives. POP3 and local mail answer [`Retry::Fatal`] ([`super::access`]) rather than running
//! a whole pass the caller did not ask for.

use super::access::access;
use super::*;
use crate::error::Logged;
use mail_domain::Retry;

impl crate::mail::SyncOps<'_> {
    /// [`fetch_body`](Self::fetch_body) for a message held by its headers, and nothing for one
    /// whose body is here: what answering it needs, since only its body says whether it was
    /// encrypted.
    pub async fn ensure_body(
        &self,
        message: mail_domain::MessageId,
    ) -> Result<(), (Retry, String)> {
        let held = async {
            let mut read = self.0.store().read().await?;
            crate::read::message(&mut read, message)
                .await?
                .ok_or(StoreError::NotFound { what: "message" })
        }
        .await
        .map_err(|e| (Retry::Fatal, e.to_string()))?;
        match held.body {
            mail_domain::Body::Absent => self.fetch_body(message).await,
            mail_domain::Body::Present { .. } => Ok(()),
        }
    }

    /// Download what forwarding `message` passes on: its body ([`ensure_body`](Self::ensure_body)),
    /// then the files left on the server that the forward can carry. A file that cannot be
    /// downloaded is left there and logged, and the forward says it went without it
    /// ([`crate::compose::left_behind`]). An error is the body's: there is nothing to forward.
    pub async fn ensure_to_forward(
        &self,
        message: mail_domain::MessageId,
    ) -> Result<(), (Retry, String)> {
        self.ensure_body(message).await?;
        let sections = async {
            let mut read = self.0.store().read().await?;
            crate::compose::forward_fetches(&mut read, message).await
        }
        .await
        .map_err(|e| (Retry::Fatal, e.to_string()))?;
        for section in sections {
            self.fetch_part(message, &section)
                .await
                .or_log("a file to forward could not be downloaded");
        }
        Ok(())
    }

    /// Download one message's body and store it, so the reader's next read shows it.
    pub async fn fetch_body(&self, message: mail_domain::MessageId) -> Result<(), (Retry, String)> {
        let mail = self.0;
        let registry = mail.clients().map_err(|e| (Retry::Fatal, e.to_string()))?;
        let accounts = mail
            .roster()
            .await
            .map_err(|e| (Retry::Fatal, e.to_string()))?;
        let (store, secrets, now) = (mail.store(), mail.vault(), mail.now());
        let fatal = |why: String| (Retry::Fatal, why);
        let owner = async {
            let mut read = store.read().await?;
            mail_store::message::get(&mut read, message)
                .await?
                .ok_or(StoreError::NotFound { what: "message" })
        }
        .await
        .map_err(|e| fatal(e.to_string()))?
        .record
        .account;
        let account = reached(store, &accounts, &owner)
            .await
            .map_err(|why| fatal(why.to_string()))?;
        let run = Run {
            store,
            secrets,
            registry: &registry,
            now,
            account: &account,
            wanted: Default::default(),
        };
        access(&account.plan.incoming)
            .body(&run, message)
            .await
            .map_err(|f| (f.retry, f.error.to_string()))
    }
}
