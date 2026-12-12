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
        crate::export::raw_head(self.0.store(), id, limit)
            .await
            .map_err(crate::client::CallError::from)
    }

    /// `crate::export::save_eml`.
    pub async fn save_eml(&self, id: MessageId, dir: &Path) -> Result<Option<PathBuf>, CallError> {
        crate::export::save_eml(self.0.store(), id, dir)
            .await
            .map_err(crate::client::CallError::from)
    }

    /// `crate::export::select`.
    pub async fn select(&self, query: &str, now: Timestamp) -> Result<Vec<MessageId>, CallError> {
        crate::export::select(self.0.store(), query, now)
            .await
            .map_err(crate::client::CallError::from)
    }
}
