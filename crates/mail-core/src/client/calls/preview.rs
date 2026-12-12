//! What the client calls in `crate::preview`, over its store (file `preview`).

use crate::client::Client;
use mail_domain::*;
use mail_logic::attachment_image::*;

/// What the client calls in `crate::attachment_image`.
#[derive(Clone, Copy, Debug)]
pub struct Preview<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::attachment_image`, over this client's store.
    pub fn preview(&self) -> Preview<'_> {
        Preview(self)
    }
}

impl Preview<'_> {
    /// `crate::attachment_image::load`.
    pub async fn load(
        &self,
        message: MessageId,
        index: usize,
    ) -> Result<(Kind, Vec<u8>), Unavailable> {
        crate::attachment_image::load(self.0.store(), message, index).await
    }
}
