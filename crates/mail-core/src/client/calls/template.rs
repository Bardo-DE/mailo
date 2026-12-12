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
        crate::template::all(self.0.store()).map_err(crate::client::CallError::from)
    }

    /// `crate::template::delete`.
    pub async fn delete(&self, template: TemplateId) -> Result<String, CallError> {
        crate::template::delete(self.0.store(), template).await
            .map_err(crate::client::CallError::from)
    }

    /// `crate::template::save`.
    pub async fn save(
        &self,
        draft: DraftId,
        name: &str,
        now: Timestamp,
    ) -> Result<Template, CallError> {
        crate::template::save(self.0.store(), draft, name, now).await
            .map_err(crate::client::CallError::from)
    }

    /// `crate::template::start`.
    pub async fn start(
        &self,
        template: TemplateId,
        to: &[Address],
        now: Timestamp,
    ) -> Result<Draft, CallError> {
        crate::template::start(self.0.store(), template, to, now).await
            .map_err(crate::client::CallError::from)
    }
}
