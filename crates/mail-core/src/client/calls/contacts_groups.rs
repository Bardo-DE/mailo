//! What the client calls in `crate::contacts`, over its store (file `contacts_groups`).

use crate::client::CallError;
use crate::client::Client;
use crate::client::book::{GroupError, Labelled, Offer};
use mail_store::{Group, GroupId};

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
        crate::contacts::groups::offers(self.0.store(), typed).await
            .into_iter()
            .map(Offer::from)
            .collect()
    }

    /// `crate::contacts::groups::add`.
    pub async fn add(&self, id: &GroupId, typed: &str) -> Result<Group, GroupError> {
        crate::contacts::groups::add(self.0.store(), id, typed).await.map_err(GroupError::from)
    }

    /// `crate::contacts::groups::create`.
    pub async fn create(&self, name: &str) -> Result<Group, GroupError> {
        crate::contacts::groups::create(self.0.store(), name).await.map_err(GroupError::from)
    }

    /// `crate::contacts::groups::forget`.
    pub async fn forget(&self, id: &GroupId) -> Result<(), GroupError> {
        crate::contacts::groups::forget(self.0.store(), id).await.map_err(GroupError::from)
    }

    /// `crate::contacts::groups::listed`.
    pub async fn listed(&self, filter: &str) -> Result<Vec<Group>, CallError> {
        crate::contacts::groups::listed(self.0.store(), filter).await
            .map_err(crate::client::CallError::from)
    }

    /// `crate::contacts::groups::members`.
    pub async fn members(&self, group: &Group) -> Vec<(String, Labelled)> {
        crate::contacts::groups::members(self.0.store(), group).await
            .into_iter()
            .map(|(uri, labelled)| (uri, Labelled::from(labelled)))
            .collect()
    }

    /// `crate::contacts::groups::remove`.
    pub async fn remove(&self, id: &GroupId, uri: &str) -> Result<Group, GroupError> {
        crate::contacts::groups::remove(self.0.store(), id, uri).await.map_err(GroupError::from)
    }

    /// `crate::contacts::groups::rename`.
    pub async fn rename(&self, id: &GroupId, name: &str) -> Result<Group, GroupError> {
        crate::contacts::groups::rename(self.0.store(), id, name).await.map_err(GroupError::from)
    }
}
