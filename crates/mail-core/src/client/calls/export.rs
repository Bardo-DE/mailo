//! What the client calls in `crate::export`, over its store (file `export`).

use crate::client::CallError;
use crate::client::Client;
use crate::client::files::Target;
use crate::export::What;
use jiff::Timestamp;
use mail_domain::*;
use mail_logic::scope::Scope;
use mail_logic::transfer::{Exported, RawHead};
use std::path::{Path, PathBuf};

/// What the client calls in `crate::export`.
#[derive(Clone, Copy, Debug)]
pub struct Export<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::export`, over this client's store.
    pub fn export(&self) -> Export<'_> {
        Export(self)
    }
}

impl Export<'_> {
    /// `crate::export::export`.
    pub async fn export(
        &self,
        messages: &[MessageId],
        target: &Target,
        now: Timestamp,
        mut progress: impl FnMut(&Exported) + Send + 'static,
    ) -> Result<Exported, CallError> {
        let (messages, target) = (messages.to_vec(), target.core());
        self.0
            .on_runtime(async move |client| {
                crate::export::export(
                    client.store(),
                    &client.net().environment(),
                    &messages,
                    &target,
                    now,
                    &mut progress,
                )
                .await
                .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::export::raw_head`.
    pub async fn raw_head(
        &self,
        id: MessageId,
        limit: usize,
    ) -> Result<Option<RawHead>, CallError> {
        self.0
            .on_runtime(async move |client| {
                crate::export::raw_head(client.store(), id, limit)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::export::save_eml`.
    pub async fn save_eml(&self, id: MessageId, dir: &Path) -> Result<Option<PathBuf>, CallError> {
        let dir = dir.to_path_buf();
        self.0
            .on_runtime(async move |client| {
                crate::export::save_eml(client.store(), id, &dir)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::export::select`.
    pub async fn select(
        &self,
        scope: &Scope,
        what: &What,
        now: Timestamp,
    ) -> Result<Vec<MessageId>, CallError> {
        let (scope, what) = (scope.clone(), what.clone());
        self.0
            .on_runtime(async move |client| {
                crate::export::select(client.store(), &scope, &what, now)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }
}
