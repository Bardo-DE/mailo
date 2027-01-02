//! What the client calls in `crate::contacts`, over its store (file `contacts_people`).

use crate::client::CallError;
use crate::client::Client;
use crate::client::book::{Added, MergeError, PersonError};
use crate::contacts::merge::Merged;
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
        let (address, name) = (address.to_owned(), name.to_owned());
        self.0
            .on_runtime(async move |client| {
                let done = async {
                    let mut write = client.store().write().await?;
                    let done =
                        crate::contacts::people::add_sender(&mut write, &address, &name).await?;
                    write.commit().await?;
                    Ok::<_, crate::contacts::people::PersonError>(done)
                }
                .await;
                done.map(Added::from).map_err(PersonError::from)
            })
            .await
    }

    /// `crate::contacts::people::create`.
    pub async fn create(&self, details: &Details) -> Result<Card, PersonError> {
        let details = details.clone();
        self.0
            .on_runtime(async move |client| {
                let done = async {
                    let mut write = client.store().write().await?;
                    let done = crate::contacts::people::create(&mut write, &details).await?;
                    write.commit().await?;
                    Ok::<_, crate::contacts::people::PersonError>(done)
                }
                .await;
                done.map_err(PersonError::from)
            })
            .await
    }

    /// `crate::contacts::people::deletable`.
    pub async fn deletable(&self, card: &Card) -> Result<bool, CallError> {
        let card = card.clone();
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                crate::contacts::people::deletable(&mut read, &card)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::contacts::people::forget`.
    pub async fn forget(&self, id: &CardId) -> Result<(), PersonError> {
        let id = id.clone();
        self.0
            .on_runtime(async move |client| {
                let done = async {
                    let mut write = client.store().write().await?;
                    crate::contacts::people::forget(&mut write, &id).await?;
                    write.commit().await?;
                    Ok::<_, crate::contacts::people::PersonError>(())
                }
                .await;
                done.map_err(PersonError::from)
            })
            .await
    }

    /// `crate::contacts::people::listed`.
    pub async fn listed(&self, filter: &str) -> Result<Vec<Card>, CallError> {
        let filter = filter.to_owned();
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                crate::contacts::people::listed(&mut read, &filter)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::contacts::people::photo_of`.
    pub async fn photo_of(&self, address: &str) -> Option<String> {
        let address = address.to_owned();
        self.0
            .on_runtime(async move |client| {
                let mut read = client
                    .store()
                    .read()
                    .await
                    .or_log("the store could not be read for a sender's photo")?;
                crate::contacts::people::photo_of(&mut read, &address).await
            })
            .await
    }

    /// `crate::contacts::people::save`.
    pub async fn save(&self, id: &CardId, details: &Details) -> Result<Card, PersonError> {
        let (id, details) = (id.clone(), details.clone());
        self.0
            .on_runtime(async move |client| {
                let done = async {
                    let mut write = client.store().write().await?;
                    let done = crate::contacts::people::save(&mut write, &id, &details).await?;
                    write.commit().await?;
                    Ok::<_, crate::contacts::people::PersonError>(done)
                }
                .await;
                done.map_err(PersonError::from)
            })
            .await
    }

    /// `crate::contacts::merge::duplicates`.
    pub async fn duplicates(&self) -> Result<Vec<Vec<Card>>, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                crate::contacts::merge::duplicates(&mut read)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::contacts::merge::merge`.
    pub async fn merge(&self, ids: &[CardId]) -> Result<Merged, MergeError> {
        let ids = ids.to_vec();
        self.0
            .on_runtime(async move |client| {
                let done = async {
                    let mut write = client.store().write().await?;
                    let done = crate::contacts::merge::merge(&mut write, &ids).await?;
                    write.commit().await?;
                    Ok::<_, crate::contacts::merge::MergeError>(done)
                }
                .await;
                done.map_err(MergeError::from)
            })
            .await
    }

    /// `crate::contacts::merge::unmerge`.
    pub async fn unmerge(&self, done: &Merged) -> Result<(), CallError> {
        let done = done.clone();
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                crate::contacts::merge::unmerge(&mut write, &done)
                    .await
                    .map_err(crate::client::CallError::from)?;
                write.commit().await?;
                Ok(())
            })
            .await
    }
}
