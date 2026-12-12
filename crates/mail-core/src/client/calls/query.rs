//! What the client calls in `crate::query`, over its store (file `query`).

use crate::client::Client;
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
        crate::query::known_labels(self.0.store())
    }

    /// `crate::vip::read`.
    pub async fn vips(&self) -> mail_logic::vip::Vips {
        crate::vip::read(self.0.store())
    }

    /// `crate::vip::listed`.
    pub async fn listed_vips(&self) -> Result<Vec<crate::vip::Vip>, crate::client::CallError> {
        crate::vip::listed(self.0.store()).map_err(crate::client::CallError::from)
    }

    /// `crate::vip::set`.
    pub async fn set_vip(
        &self,
        address: &str,
        name: Option<&str>,
        mark: mail_logic::vip::Mark,
    ) -> Result<(), crate::client::CallError> {
        crate::vip::set(self.0.store(), address, name, mark).await
            .map_err(crate::client::CallError::from)
    }

    /// `crate::query::known_accounts`.
    pub async fn known_accounts(&self) -> Vec<(String, mail_domain::AccountId)> {
        crate::query::known_accounts(self.0.store())
    }
}
