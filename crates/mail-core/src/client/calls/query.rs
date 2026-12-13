//! What the client calls in `crate::query`, over its store (file `query`).

use crate::client::Client;
use crate::error::Logged;
use mail_domain::*;

/// What the client calls in `crate::query`.
#[derive(Clone, Copy, Debug)]
pub struct Query<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::query`, over this client's store.
    pub fn query(&self) -> Query<'_> {
        Query(self)
    }
}

impl Query<'_> {
    /// `crate::query::known_labels`.
    pub async fn known_labels(&self) -> Vec<(String, LabelId)> {
        self.0
            .on_runtime(async move |client| {
                let Some(mut read) = client
                    .store()
                    .read()
                    .await
                    .or_log("the store could not be read for its labels")
                else {
                    return Vec::new();
                };
                crate::query::known_labels(&mut read).await
            })
            .await
    }

    /// `crate::vip::read`.
    pub async fn vips(&self) -> mail_logic::vip::Vips {
        self.0
            .on_runtime(async move |client| {
                let Some(mut read) = client
                    .store()
                    .read()
                    .await
                    .or_log("the store could not be read for the VIPs")
                else {
                    return mail_logic::vip::Vips::default();
                };
                crate::vip::read(&mut read).await
            })
            .await
    }

    /// `crate::vip::listed`.
    pub async fn listed_vips(&self) -> Result<Vec<crate::vip::Vip>, crate::client::CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                crate::vip::listed(&mut read)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::vip::set`.
    pub async fn set_vip(
        &self,
        address: &str,
        name: Option<&str>,
        mark: mail_logic::vip::Mark,
    ) -> Result<(), crate::client::CallError> {
        let (address, name) = (address.to_owned(), name.map(str::to_owned));
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                crate::vip::set(&mut write, &address, name.as_deref(), mark)
                    .await
                    .map_err(crate::client::CallError::from)?;
                write.commit().await?;
                Ok(())
            })
            .await
    }

    /// `crate::query::known_accounts`.
    pub async fn known_accounts(&self) -> Vec<(String, mail_domain::AccountId)> {
        self.0
            .on_runtime(async move |client| {
                let Some(mut read) = client
                    .store()
                    .read()
                    .await
                    .or_log("the store could not be read for its accounts")
                else {
                    return Vec::new();
                };
                crate::query::known_accounts(&mut read).await
            })
            .await
    }
}
