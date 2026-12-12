//! What the client calls in `crate::contacts`, over its store (file `contacts_people`).

use crate::client::CallError;
use crate::client::Client;
use crate::client::book::{Added, PersonError};
use mail_domain::pim::vcard::Details;
use mail_store::{CardId, PersonCard};

/// What the client calls in `crate::contacts::people`.
#[derive(Clone, Copy, Debug)]
pub struct ContactsPeople<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::contacts::people`, over this client's store.
    pub fn people(&self) -> ContactsPeople<'_> {
        ContactsPeople(self)
    }
}

impl ContactsPeople<'_> {
    /// `crate::contacts::people::add_sender`.
    pub async fn add_sender(&self, address: &str, name: &str) -> Result<Added, PersonError> {
        crate::contacts::people::add_sender(self.0.store(), address, name).await
            .map(Added::from)
            .map_err(PersonError::from)
    }

    /// `crate::contacts::people::create`.
    pub async fn create(&self, details: &Details) -> Result<PersonCard, PersonError> {
        crate::contacts::people::create(self.0.store(), details).await.map_err(PersonError::from)
    }

    /// `crate::contacts::people::forget`.
    pub async fn forget(&self, id: &CardId) -> Result<(), PersonError> {
        crate::contacts::people::forget(self.0.store(), id).await.map_err(PersonError::from)
    }

    /// `crate::contacts::people::listed`.
    pub async fn listed(&self, filter: &str) -> Result<Vec<PersonCard>, CallError> {
        crate::contacts::people::listed(self.0.store(), filter).await
            .map_err(crate::client::CallError::from)
    }

    /// `crate::contacts::people::photo_of`.
    pub async fn photo_of(&self, address: &str) -> Option<String> {
        crate::contacts::people::photo_of(self.0.store(), address).await
    }

    /// `crate::contacts::people::save`.
    pub async fn save(&self, id: &CardId, details: &Details) -> Result<PersonCard, PersonError> {
        crate::contacts::people::save(self.0.store(), id, details).await.map_err(PersonError::from)
    }
}
