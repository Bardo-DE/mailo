//! What the client calls in `crate::attach`, over its store (file `attach`).

use crate::client::CallError;
use crate::client::Client;
use mail_domain::*;
use std::path::{Path, PathBuf};

/// What the client calls in `crate::attach`.
#[derive(Clone, Copy, Debug)]
pub struct Attach<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::attach`, over this client's store.
    pub fn attach(&self) -> Attach<'_> {
        Attach(self)
    }
}

impl Attach<'_> {
    /// `crate::attach::save`.
    pub async fn save(
        &self,
        message: MessageId,
        index: usize,
        dir: &Path,
    ) -> Result<PathBuf, CallError> {
        let dir = dir.to_path_buf();
        self.0
            .on_runtime(async move |client| {
                crate::attach::save(client.store(), message, index, &dir)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }
}
