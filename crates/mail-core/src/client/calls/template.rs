//! What the client calls in `crate::template`, over its store (file `template`).

use crate::client::CallError;
use crate::client::Client;
use crate::template::{Changed, Deleted};
use jiff::Timestamp;
use mail_domain::*;

/// What the client calls in `crate::template`.
#[derive(Clone, Copy, Debug)]
pub struct Templates<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::template`, over this client's store.
    pub fn template(&self) -> Templates<'_> {
        Templates(self)
    }
}

impl Templates<'_> {
    /// `crate::template::all`.
    pub async fn all(&self) -> Result<Vec<(String, Template)>, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(crate::template::all(&mut read).await?)
            })
            .await
    }

    /// `crate::template::delete`.
    pub async fn delete(&self, template: TemplateId) -> Result<Deleted, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                let had = crate::template::delete(&mut write, template).await?;
                write.commit().await?;
                Ok(had)
            })
            .await
    }

    /// `crate::template::restore`.
    pub async fn restore(&self, had: &Deleted) -> Result<(), CallError> {
        let had = had.clone();
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                crate::template::restore(&mut write, &had).await?;
                write.commit().await?;
                Ok(())
            })
            .await
    }

    /// `crate::template::start_signed`.
    pub async fn start_signed(
        &self,
        template: TemplateId,
        to: &[Address],
        now: Timestamp,
    ) -> Result<Draft, CallError> {
        let to = to.to_vec();
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                let started = crate::template::start_signed(&mut write, template, &to, now).await?;
                write.commit().await?;
                Ok(started)
            })
            .await
    }

    /// `crate::template::change`.
    pub async fn change(
        &self,
        template: TemplateId,
        changed: Changed,
        now: Timestamp,
    ) -> Result<Deleted, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                let had = crate::template::change(&mut write, template, &changed, now).await?;
                write.commit().await?;
                Ok(had)
            })
            .await
    }

    /// `crate::template::add_to`.
    pub async fn add_to(
        &self,
        template: TemplateId,
        draft: DraftId,
        now: Timestamp,
    ) -> Result<Draft, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                let with = crate::template::add_to(&mut write, template, draft, now).await?;
                write.commit().await?;
                Ok(with)
            })
            .await
    }

    /// `crate::template::save`.
    pub async fn save(
        &self,
        draft: DraftId,
        name: &str,
        now: Timestamp,
    ) -> Result<Template, CallError> {
        let name = name.to_owned();
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                let kept = crate::template::save(&mut write, draft, &name, now).await?;
                write.commit().await?;
                Ok(kept)
            })
            .await
    }

    /// `crate::template::start`.
    pub async fn start(
        &self,
        template: TemplateId,
        to: &[Address],
        now: Timestamp,
    ) -> Result<Draft, CallError> {
        let to = to.to_vec();
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                let started = crate::template::start(&mut write, template, &to, now).await?;
                write.commit().await?;
                Ok(started)
            })
            .await
    }
}
