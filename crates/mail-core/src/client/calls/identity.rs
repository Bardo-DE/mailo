//! What the client calls in `crate::identity`, over its store (file `identity`).
#![allow(
    unused_imports,
    reason = "the same imports open every call set; each uses only some of them"
)]

use crate::client::CallError;
use crate::client::Client;
use crate::identity::*;
use mail_domain::AccountId;
use mail_domain::account::Typed;
use mail_domain::*;
use mail_logic::accounts::Configured;
use mail_logic::editor::Doc;
use mail_store::*;

/// What the client calls in `crate::identity`.
#[derive(Clone, Copy, Debug)]
pub struct IdentityCalls<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::identity`, over this client's store.
    pub fn identities(&self) -> IdentityCalls<'_> {
        IdentityCalls(self)
    }
}

impl IdentityCalls<'_> {
    /// `crate::identity::of_account`.
    pub async fn of_account(&self, account: AccountId) -> Result<Vec<Identity>, CallError> {
        self.0
            .on_runtime(async move |client| {
                crate::identity::of_account(client.store(), account)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::identity::set_name`.
    pub async fn set_name(&self, account: AccountId, typed: &str) -> Result<Identity, CallError> {
        let typed = typed.to_owned();
        self.0
            .on_runtime(async move |client| {
                crate::identity::set_name(client.store(), account, &typed)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::identity::add_alias`.
    pub async fn add_alias(
        &self,
        account: AccountId,
        typed: &Typed,
    ) -> Result<Identity, CallError> {
        let typed = typed.clone();
        self.0
            .on_runtime(async move |client| {
                crate::identity::add_alias(client.store(), account, &typed)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::identity::edit`.
    pub async fn edit(&self, id: IdentityId, typed: &Typed) -> Result<Identity, CallError> {
        let typed = typed.clone();
        self.0
            .on_runtime(async move |client| {
                crate::identity::edit(client.store(), id, &typed)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }
}
