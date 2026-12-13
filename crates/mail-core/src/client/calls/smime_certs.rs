//! What the client calls in `crate::smime`, over its store (file `smime_certs`).

use crate::client::Client;
use crate::smime::certs::*;
use email_crypto::smime::Fingerprint;
use jiff::Timestamp;
use mail_domain::*;
use mail_logic::protection::WithSecret;

/// What the client calls in `crate::smime::certs`.
#[derive(Clone, Copy, Debug)]
pub struct SmimeCerts<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::smime::certs`, over this client's store.
    pub fn certs(&self) -> SmimeCerts<'_> {
        SmimeCerts(self)
    }
}

impl SmimeCerts<'_> {
    /// `crate::smime::certs::delete`.
    pub async fn delete(
        &self,
        secrets: &crate::secrets::Vault,
        cert: &SmimeCert,
        with_secret: WithSecret,
    ) -> Result<(), crate::client::protect::SmimeError> {
        let (secrets, cert) = (secrets.clone(), cert.clone());
        self.0
            .on_runtime(async move |client| {
                crate::smime::certs::delete(client.store(), &secrets, &cert, with_secret)
                    .await
                    .map_err(crate::client::protect::SmimeError::from)
            })
            .await
    }

    /// `crate::smime::certs::import`.
    pub async fn import(
        &self,
        secrets: &crate::secrets::Vault,
        bytes: &[u8],
        password: impl Fn() -> Option<String> + Send + Sync + 'static,
        now: Timestamp,
    ) -> Result<Vec<Imported>, crate::client::protect::SmimeError> {
        let (secrets, bytes) = (secrets.clone(), bytes.to_vec());
        self.0
            .on_runtime(async move |client| {
                crate::smime::certs::import(client.store(), &secrets, &bytes, &password, now)
                    .await
                    .map_err(crate::client::protect::SmimeError::from)
            })
            .await
    }

    /// `crate::smime::certs::restore`.
    pub async fn restore(
        &self,
        cert: &SmimeCert,
    ) -> Result<(), crate::client::protect::SmimeError> {
        let cert = cert.clone();
        self.0
            .on_runtime(async move |client| {
                crate::smime::certs::restore(client.store(), &cert)
                    .await
                    .map_err(crate::client::protect::SmimeError::from)
            })
            .await
    }

    /// `crate::smime::certs::trust`.
    pub async fn trust(
        &self,
        fingerprint: Fingerprint,
        trust: KeyTrust,
    ) -> Result<(), crate::client::protect::SmimeError> {
        self.0
            .on_runtime(async move |client| {
                crate::smime::certs::trust(client.store(), fingerprint, trust)
                    .await
                    .map_err(crate::client::protect::SmimeError::from)
            })
            .await
    }
}
