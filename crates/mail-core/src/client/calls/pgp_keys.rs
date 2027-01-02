//! What the client calls in `crate::pgp`, over its store (file `pgp_keys`).

use crate::client::Client;
use crate::pgp::keys::*;
use email_crypto::openpgp::Fingerprint;
use jiff::Timestamp;
use mail_domain::*;
use mail_logic::protection::WithSecret;

/// What the client calls in `crate::pgp::keys`.
#[derive(Clone, Copy, Debug)]
pub struct PgpKeys<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::pgp::keys`, over this client's store.
    pub fn keys(&self) -> PgpKeys<'_> {
        PgpKeys(self)
    }
}

impl PgpKeys<'_> {
    /// `crate::pgp::keys::delete`.
    pub async fn delete(
        &self,
        secrets: &mail_auth::Vault,
        key: &PgpKey,
        with_secret: WithSecret,
    ) -> Result<(), crate::client::protect::PgpError> {
        let (secrets, key) = (secrets.clone(), key.clone());
        self.0
            .on_runtime(async move |client| {
                crate::pgp::keys::delete(client.store(), &secrets, &key, with_secret)
                    .await
                    .map_err(crate::client::protect::PgpError::from)
            })
            .await
    }

    /// `crate::pgp::keys::export_secret`.
    pub async fn export_secret(
        &self,
        secrets: &mail_auth::Vault,
        key: &PgpKey,
    ) -> Result<String, crate::client::protect::PgpError> {
        let (secrets, key) = (secrets.clone(), key.clone());
        self.0
            .on_runtime(async move |client| {
                crate::pgp::keys::export_secret(client.store(), &secrets, &key)
                    .await
                    .map_err(crate::client::protect::PgpError::from)
            })
            .await
    }

    /// `crate::pgp::keys::generate`.
    pub async fn generate(
        &self,
        secrets: &mail_auth::Vault,
        address: &str,
        now: Timestamp,
    ) -> Result<PgpKey, crate::client::protect::PgpError> {
        let (secrets, address) = (secrets.clone(), address.to_owned());
        self.0
            .on_runtime(async move |client| {
                crate::pgp::keys::generate(client.store(), &secrets, &address, now)
                    .await
                    .map_err(crate::client::protect::PgpError::from)
            })
            .await
    }

    /// `crate::pgp::keys::import`.
    pub async fn import(
        &self,
        secrets: &mail_auth::Vault,
        bytes: &[u8],
        now: Timestamp,
    ) -> Result<Vec<Imported>, crate::client::protect::PgpError> {
        let (secrets, bytes) = (secrets.clone(), bytes.to_vec());
        self.0
            .on_runtime(async move |client| {
                crate::pgp::keys::import(client.store(), &secrets, &bytes, now)
                    .await
                    .map_err(crate::client::protect::PgpError::from)
            })
            .await
    }

    /// `crate::pgp::keys::restore`.
    pub async fn restore(&self, key: &PgpKey) -> Result<(), crate::client::protect::PgpError> {
        let key = key.clone();
        self.0
            .on_runtime(async move |client| {
                crate::pgp::keys::restore(client.store(), &key)
                    .await
                    .map_err(crate::client::protect::PgpError::from)
            })
            .await
    }

    /// `crate::pgp::keys::keep`.
    pub async fn keep(&self, found: &PgpKey) -> Result<PgpKey, crate::client::protect::PgpError> {
        let found = found.clone();
        self.0
            .on_runtime(async move |client| {
                crate::pgp::keys::keep(client.store(), found)
                    .await
                    .map_err(crate::client::protect::PgpError::from)
            })
            .await
    }

    /// `crate::pgp::keys::set_trust`.
    pub async fn set_trust(
        &self,
        fingerprint: Fingerprint,
        trust: KeyTrust,
    ) -> Result<(), crate::client::protect::PgpError> {
        self.0
            .on_runtime(async move |client| {
                crate::pgp::keys::set_trust(client.store(), fingerprint, trust)
                    .await
                    .map_err(crate::client::protect::PgpError::from)
            })
            .await
    }
}
