//! A search of one account's server, signed in as a sync signs in by the account's protocol
//! ([`super::access`]).

use super::access::access;
use super::run::Run;
use super::{ClientRegistry, Configured, connected_one, gone, pass_error};
use crate::account::AccountError;
use crate::error::CoreError;
use crate::runtime::Searched;
use mail_domain::AccountId;
use mail_domain::{Filter, LabelId};
use mail_store::Store;
use std::sync::Arc;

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
        search_server_with(
            mail.store(),
            mail.vault(),
            &registry,
            &account,
            filter,
            labels,
            mail.now(),
        )
        .await
    }
}

/// [`SyncOps::search_server`](crate::SyncOps), with the secret store named, so a test can run it.
pub async fn search_server_with(
    store: &Arc<Store>,
    secrets: crate::secrets::Vault,
    registry: &ClientRegistry,
    account: &Configured,
    filter: &Filter,
    labels: &[(LabelId, String)],
    now: jiff::Timestamp,
) -> Result<Searched, CoreError> {
    let run = Run {
        store,
        secrets,
        registry,
        now,
        account,
        wanted: Default::default(),
    };
    access(&account.plan.incoming)
        .search(&run, filter, labels)
        .await
        .map_err(pass_error)
}
