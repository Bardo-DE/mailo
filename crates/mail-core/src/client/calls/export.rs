//! What the client calls in `crate::export`, over its store (file `export`).

use crate::client::CallError;
use crate::client::Client;
use crate::client::files::Target;
use jiff::Timestamp;
use mail_domain::*;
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
    // Runs in the caller's task: `progress` is a borrowed callback.
    pub async fn export(
        &self,
        messages: &[MessageId],
        target: &Target,
        now: Timestamp,
        progress: &mut dyn FnMut(&Exported),
    ) -> Result<Exported, CallError> {
        crate::export::export(
            self.0.store(),
            &self.0.net().environment(),
            messages,
            &target.core(),
            now,
            progress,
        )
        .await
        .map_err(crate::client::CallError::from)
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
    pub async fn select(&self, query: &str, now: Timestamp) -> Result<Vec<MessageId>, CallError> {
        let query = query.to_owned();
        self.0
            .on_runtime(async move |client| {
                crate::export::select(client.store(), &query, now)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }
}
