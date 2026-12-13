//! What the client calls in `crate::smime`, over its store (file `smime`).

use crate::client::Client;
use crate::protect::Seal;
use jiff::Timestamp;
use mail_domain::*;

/// What the client calls in `crate::smime`.
#[derive(Clone, Copy, Debug)]
pub struct Smime<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::smime`, over this client's store.
    pub fn smime(&self) -> Smime<'_> {
        Smime(self)
    }
}

impl Smime<'_> {
    /// `crate::smime::Smime::check`.
    pub async fn check(
        &self,
        draft: &Draft,
        identity: &Identity,
        now: Timestamp,
    ) -> Result<(), crate::client::protect::SmimeError> {
        let (draft, identity) = (draft.clone(), identity.clone());
        self.0
            .on_runtime(async move |client| {
                let mut read = client
                    .store()
                    .read()
                    .await
                    .map_err(crate::smime::SmimeError::from)?;
                crate::smime::Smime::check(&mut read, &draft, &identity, now)
                    .await
                    .map_err(crate::client::protect::SmimeError::from)
            })
            .await
    }

    /// `crate::smime::own_cert`.
    pub async fn own_cert(
        &self,
        address: &str,
        now: Timestamp,
    ) -> Result<Option<SmimeCert>, crate::client::protect::SmimeError> {
        let address = address.to_owned();
        self.0
            .on_runtime(async move |client| {
                crate::smime::own_cert(client.store(), &address, now)
                    .await
                    .map_err(crate::client::protect::SmimeError::from)
            })
            .await
    }
}
