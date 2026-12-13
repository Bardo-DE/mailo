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
    // Runs in the caller's task: `progress` is a borrowed callback.
    pub async fn import_into(
        &self,
        source: &Source,
        into: &Destination,
        now: Timestamp,
        progress: &mut dyn FnMut(&Imported),
    ) -> Result<(Imported, Option<AccountId>), CallError> {
        let accounts = self.0.shared_mail().roster().await?;
        crate::transfer::import_into(self.0.store(), &accounts, &source.0, into, now, progress)
            .await
            .map_err(crate::client::CallError::from)
    }

    /// `crate::transfer::selection_size`.
    pub async fn selection_size(&self, query: &str, now: Timestamp) -> Result<usize, CallError> {
        let query = query.to_owned();
        self.0
            .on_runtime(async move |client| {
                crate::transfer::selection_size(client.store(), &query, now)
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
