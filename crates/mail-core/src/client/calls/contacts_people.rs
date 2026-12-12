//! What the client calls in `crate::contacts`, over its store (file `contacts_people`).

use crate::client::CallError;
use crate::client::Client;
use crate::client::book::{Added, PersonError};
use crate::error::Logged;
use mail_domain::pim::vcard::Details;
use mail_store::contact::{Card, CardId};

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
        let done = async {
            let mut write = self.0.store().write().await?;
            let done = crate::contacts::people::add_sender(&mut write, address, name).await?;
            write.commit().await?;
            Ok::<_, crate::contacts::people::PersonError>(done)
        }
        .await;
        done.map(Added::from).map_err(PersonError::from)
    }

    /// `crate::contacts::people::create`.
    pub async fn create(&self, details: &Details) -> Result<Card, PersonError> {
        let done = async {
            let mut write = self.0.store().write().await?;
            let done = crate::contacts::people::create(&mut write, details).await?;
            write.commit().await?;
            Ok::<_, crate::contacts::people::PersonError>(done)
        }
        .await;
        done.map_err(PersonError::from)
    }

    /// `crate::contacts::people::forget`.
    pub async fn forget(&self, id: &CardId) -> Result<(), PersonError> {
        let done = async {
            let mut write = self.0.store().write().await?;
            crate::contacts::people::forget(&mut write, id).await?;
            write.commit().await?;
            Ok::<_, crate::contacts::people::PersonError>(())
        }
        .await;
        done.map_err(PersonError::from)
    }

    /// `crate::contacts::people::listed`.
    pub async fn listed(&self, filter: &str) -> Result<Vec<Card>, CallError> {
        let mut read = self.0.store().read().await?;
        crate::contacts::people::listed(&mut read, filter)
            .await
            .map_err(crate::client::CallError::from)
    }

    /// `crate::contacts::people::photo_of`.
    pub async fn photo_of(&self, address: &str) -> Option<String> {
        let mut read = self
            .0
            .store()
            .read()
            .await
            .or_log("the store could not be read for a sender's photo")?;
        crate::contacts::people::photo_of(&mut read, address).await
    }

    /// `crate::contacts::people::save`.
    pub async fn save(&self, id: &CardId, details: &Details) -> Result<Card, PersonError> {
        let done = async {
            let mut write = self.0.store().write().await?;
            let done = crate::contacts::people::save(&mut write, id, details).await?;
            write.commit().await?;
            Ok::<_, crate::contacts::people::PersonError>(done)
        }
        .await;
        done.map_err(PersonError::from)
    }
}
