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
        secrets: &crate::secrets::Vault,
        key: &PgpKey,
        with_secret: WithSecret,
    ) -> Result<(), crate::client::protect::PgpError> {
        crate::pgp::keys::delete(self.0.store(), secrets, key, with_secret)
            .await
            .map_err(crate::client::protect::PgpError::from)
    }

    /// `crate::pgp::keys::export_secret`.
    pub async fn export_secret(
        &self,
        secrets: &crate::secrets::Vault,
        key: &PgpKey,
    ) -> Result<String, crate::client::protect::PgpError> {
        crate::pgp::keys::export_secret(self.0.store(), secrets, key)
            .await
            .map_err(crate::client::protect::PgpError::from)
    }

    /// `crate::pgp::keys::generate`.
    pub async fn generate(
        &self,
        secrets: &crate::secrets::Vault,
        address: &str,
        now: Timestamp,
    ) -> Result<PgpKey, crate::client::protect::PgpError> {
        crate::pgp::keys::generate(self.0.store(), secrets, address, now)
            .await
            .map_err(crate::client::protect::PgpError::from)
    }

    /// `crate::pgp::keys::import`.
    pub async fn import(
        &self,
        secrets: &crate::secrets::Vault,
        bytes: &[u8],
        now: Timestamp,
    ) -> Result<Vec<Imported>, crate::client::protect::PgpError> {
        crate::pgp::keys::import(self.0.store(), secrets, bytes, now)
            .await
            .map_err(crate::client::protect::PgpError::from)
    }

    /// `crate::pgp::keys::restore`.
    pub async fn restore(&self, key: &PgpKey) -> Result<(), crate::client::protect::PgpError> {
        crate::pgp::keys::restore(self.0.store(), key)
            .await
            .map_err(crate::client::protect::PgpError::from)
    }

    /// `crate::pgp::keys::verify`.
    pub async fn verify(
        &self,
        fingerprint: Fingerprint,
    ) -> Result<(), crate::client::protect::PgpError> {
        crate::pgp::keys::verify(self.0.store(), fingerprint)
            .await
            .map_err(crate::client::protect::PgpError::from)
    }
}
