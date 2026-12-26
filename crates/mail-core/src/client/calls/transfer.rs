//! What the client calls in `crate::transfer`, over its store (file `transfer`).

use crate::client::CallError;
use crate::client::Client;
use crate::client::files::Source;
use crate::error::Logged;
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_logic::transfer::{Destination, Imported, Upload};

/// What the client calls in `crate::transfer`.
#[derive(Clone, Copy, Debug)]
pub struct Transfer<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::transfer`, over this client's store.
    pub fn transfer(&self) -> Transfer<'_> {
        Transfer(self)
    }
}

impl Transfer<'_> {
    /// `crate::transfer::import_into`.
    pub async fn import_into(
        &self,
        source: &Source,
        into: &Destination,
        now: Timestamp,
        mut progress: impl FnMut(&Imported) + Send + 'static,
    ) -> Result<(Imported, Option<AccountId>), CallError> {
        let (source, into) = (source.0.clone(), into.clone());
        self.0
            .on_runtime(async move |client| {
                let accounts = client.shared_mail().roster().await?;
                crate::transfer::import_into(
                    client.store(),
                    &accounts,
                    &source,
                    &into,
                    now,
                    &mut progress,
                )
                .await
                .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::transfer::selection_size`.
    pub async fn selection_size(
        &self,
        scope: &mail_logic::scope::Scope,
        what: &crate::export::What,
        now: Timestamp,
    ) -> Result<usize, CallError> {
        let (scope, what) = (scope.clone(), what.clone());
        self.0
            .on_runtime(async move |client| {
                crate::transfer::selection_size(client.store(), &scope, &what, now)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::transfer::upload_folders`.
    pub async fn upload_folders(&self) -> Vec<Upload> {
        self.0
            .on_runtime(async move |client| {
                let Some(mut read) = client
                    .store()
                    .read()
                    .await
                    .or_log("the store could not be read for the folders to upload into")
                else {
                    return Vec::new();
                };
                crate::transfer::upload_folders(&mut read).await
            })
            .await
    }
}
