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
use mail_domain::Retry;

impl crate::mail::SyncOps<'_> {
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
        let Some(account) = connected_one(&accounts, &owner) else {
            return Err(fatal(
                match crate::gather::unreadable(store, &owner).await {
                    Some(why) => why.to_string(),
                    None => {
                        "the account this message belongs to is no longer configured".to_owned()
                    }
                },
            ));
        };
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
