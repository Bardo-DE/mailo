//! What the client calls in `crate::contacts`, over its store (file `contacts`).

use crate::client::CallError;
use crate::client::Client;
use mail_logic::contacts::*;

/// What the client calls in `crate::contacts`.
#[derive(Clone, Copy, Debug)]
pub struct Contacts<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::contacts`, over this client's store.
    pub fn book(&self) -> Contacts<'_> {
        Contacts(self)
    }
}

impl Contacts<'_> {
    /// `crate::contacts::dismiss`.
    pub async fn dismiss(&self, address: &str) -> Result<(), CallError> {
        let address = address.to_owned();
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                crate::contacts::dismiss(&mut write, &address)
                    .await
                    .map_err(crate::client::CallError::from)?;
                write.commit().await?;
                Ok(())
            })
            .await
    }

    /// `crate::contacts::restore`.
    pub async fn restore(&self, address: &str) -> Result<(), CallError> {
        let address = address.to_owned();
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                crate::contacts::restore(&mut write, &address)
                    .await
                    .map_err(crate::client::CallError::from)?;
                write.commit().await?;
                Ok(())
            })
            .await
    }

    /// `crate::contacts::export`.
    pub async fn export(&self) -> Result<String, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                crate::contacts::export(&mut read)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::contacts::import`.
    pub async fn import(&self, bytes: &[u8]) -> Result<Imported, CallError> {
        let bytes = bytes.to_vec();
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                let imported = crate::contacts::import(&mut write, &bytes)
                    .await
                    .map_err(crate::client::CallError::from)?;
                write.commit().await?;
                Ok(imported)
            })
            .await
    }
}
