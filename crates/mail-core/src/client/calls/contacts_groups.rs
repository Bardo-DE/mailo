//! What the client calls in `crate::contacts`, over its store (file `contacts_groups`).

use crate::client::CallError;
use crate::client::Client;
use crate::client::book::{GroupError, Labelled, Offer};
use crate::error::Logged;
use mail_store::contact::{Group, GroupId};

/// What the client calls in `crate::contacts::groups`.
#[derive(Clone, Copy, Debug)]
pub struct ContactsGroups<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::contacts::groups`, over this client's store.
    pub fn contacts_groups(&self) -> ContactsGroups<'_> {
        ContactsGroups(self)
    }
}

impl ContactsGroups<'_> {
    /// `crate::contacts::groups::offers`.
    pub async fn offers(&self, typed: &str) -> Vec<Offer> {
        let Some(mut read) = self
            .0
            .store()
            .read()
            .await
            .or_log("the store could not be read for the groups to offer")
        else {
            return Vec::new();
        };
        crate::contacts::groups::offers(&mut read, typed)
            .await
            .into_iter()
            .map(Offer::from)
            .collect()
    }

    /// `crate::contacts::groups::add`.
    pub async fn add(&self, id: &GroupId, typed: &str) -> Result<Group, GroupError> {
        let done = async {
            let mut write = self.0.store().write().await?;
            let done = crate::contacts::groups::add(&mut write, id, typed).await?;
            write.commit().await?;
            Ok::<_, crate::contacts::groups::GroupError>(done)
        }
        .await;
        done.map_err(GroupError::from)
    }

    /// `crate::contacts::groups::create`.
    pub async fn create(&self, name: &str) -> Result<Group, GroupError> {
        let done = async {
            let mut write = self.0.store().write().await?;
            let done = crate::contacts::groups::create(&mut write, name).await?;
            write.commit().await?;
            Ok::<_, crate::contacts::groups::GroupError>(done)
        }
        .await;
        done.map_err(GroupError::from)
    }

    /// `crate::contacts::groups::forget`.
    pub async fn forget(&self, id: &GroupId) -> Result<(), GroupError> {
        let done = async {
            let mut write = self.0.store().write().await?;
            crate::contacts::groups::forget(&mut write, id).await?;
            write.commit().await?;
            Ok::<_, crate::contacts::groups::GroupError>(())
        }
        .await;
        done.map_err(GroupError::from)
    }

    /// `crate::contacts::groups::listed`.
    pub async fn listed(&self, filter: &str) -> Result<Vec<Group>, CallError> {
        let mut read = self.0.store().read().await?;
        crate::contacts::groups::listed(&mut read, filter)
            .await
            .map_err(crate::client::CallError::from)
    }

    /// `crate::contacts::groups::members`.
    pub async fn members(&self, group: &Group) -> Vec<(String, Labelled)> {
        let Some(mut read) = self
            .0
            .store()
            .read()
            .await
            .or_log("the store could not be read for the members of a group")
        else {
            return Vec::new();
        };
        crate::contacts::groups::members(&mut read, group)
            .await
            .into_iter()
            .map(|(uri, labelled)| (uri, Labelled::from(labelled)))
            .collect()
    }

    /// `crate::contacts::groups::remove`.
    pub async fn remove(&self, id: &GroupId, uri: &str) -> Result<Group, GroupError> {
        let done = async {
            let mut write = self.0.store().write().await?;
            let done = crate::contacts::groups::remove(&mut write, id, uri).await?;
            write.commit().await?;
            Ok::<_, crate::contacts::groups::GroupError>(done)
        }
        .await;
        done.map_err(GroupError::from)
    }

    /// `crate::contacts::groups::rename`.
    pub async fn rename(&self, id: &GroupId, name: &str) -> Result<Group, GroupError> {
        let done = async {
            let mut write = self.0.store().write().await?;
            let done = crate::contacts::groups::rename(&mut write, id, name).await?;
            write.commit().await?;
            Ok::<_, crate::contacts::groups::GroupError>(done)
        }
        .await;
        done.map_err(GroupError::from)
    }
}
