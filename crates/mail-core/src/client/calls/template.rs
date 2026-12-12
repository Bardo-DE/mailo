//! What the client calls in `crate::template`, over its store (file `template`).

use crate::client::CallError;
use crate::client::Client;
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
        let mut read = self.0.store().read().await?;
        Ok(crate::template::all(&mut read).await?)
    }

    /// `crate::template::delete`.
    pub async fn delete(&self, template: TemplateId) -> Result<String, CallError> {
        let mut write = self.0.store().write().await?;
        let name = crate::template::delete(&mut write, template).await?;
        write.commit().await?;
        Ok(name)
    }

    /// `crate::template::save`.
    pub async fn save(
        &self,
        draft: DraftId,
        name: &str,
        now: Timestamp,
    ) -> Result<Template, CallError> {
        let mut write = self.0.store().write().await?;
        let kept = crate::template::save(&mut write, draft, name, now).await?;
        write.commit().await?;
        Ok(kept)
    }

    /// `crate::template::start`.
    pub async fn start(
        &self,
        template: TemplateId,
        to: &[Address],
        now: Timestamp,
    ) -> Result<Draft, CallError> {
        let mut write = self.0.store().write().await?;
        let started = crate::template::start(&mut write, template, to, now).await?;
        write.commit().await?;
        Ok(started)
    }
}
