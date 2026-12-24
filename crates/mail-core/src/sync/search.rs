//! A search of one account's server, signed in as a sync signs in by the account's protocol
//! ([`super::access`]).

use super::access::access;
use super::run::Run;
use super::{connected_one, gone, pass_error};
use crate::account::AccountError;
use crate::error::CoreError;
use crate::runtime::Searched;
use mail_domain::AccountId;
use mail_domain::{Filter, LabelId};

impl crate::mail::SyncOps<'_> {
    /// Search `account`'s server for `filter`, and keep what it finds here.
    ///
    /// `labels` is the account's labels with their names, for `label:`.
    pub async fn search_server(
        &self,
        account: AccountId,
        filter: &Filter,
        labels: &[(LabelId, String)],
    ) -> Result<Searched, CoreError> {
        let mail = self.0;
        let registry = mail.clients()?;
        let Some(account) = connected_one(&mail.roster().await?, &account) else {
            return Err(gone(mail.store(), &account, CoreError::from(AccountError::Gone)).await);
        };
        let run = Run {
            store: mail.store(),
            secrets: mail.vault(),
            registry: &registry,
            now: mail.now(),
            account: &account,
            wanted: Default::default(),
        };
        access(&account.plan.incoming)
            .search(&run, filter, labels)
            .await
            .map_err(pass_error)
    }
}
