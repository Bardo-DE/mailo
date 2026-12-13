//! What the client calls in `crate::pgp`, over its store (file `pgp`).

use crate::client::Client;
use crate::protect::Seal;
use jiff::Timestamp;
use mail_domain::*;

/// What the client calls in `crate::pgp`.
#[derive(Clone, Copy, Debug)]
pub struct Pgp<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::pgp`, over this client's store.
    pub fn pgp(&self) -> Pgp<'_> {
        Pgp(self)
    }
}

impl Pgp<'_> {
    /// `crate::pgp::OpenPgp::check`.
    pub async fn check(
        &self,
        draft: &Draft,
        identity: &Identity,
        now: Timestamp,
    ) -> Result<(), crate::client::protect::PgpError> {
        let (draft, identity) = (draft.clone(), identity.clone());
        self.0
            .on_runtime(async move |client| {
                let mut read = client
                    .store()
                    .read()
                    .await
                    .map_err(crate::pgp::PgpError::from)?;
                crate::pgp::OpenPgp::check(&mut read, &draft, &identity, now)
                    .await
                    .map_err(crate::client::protect::PgpError::from)
            })
            .await
    }

    /// `crate::pgp::own_key`.
    pub async fn own_key(
        &self,
        address: &str,
    ) -> Result<Option<PgpKey>, crate::client::protect::PgpError> {
        let address = address.to_owned();
        self.0
            .on_runtime(async move |client| {
                crate::pgp::own_key(client.store(), &address)
                    .await
                    .map_err(crate::client::protect::PgpError::from)
            })
            .await
    }
}
