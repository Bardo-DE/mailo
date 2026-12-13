//! What the client calls in `crate::compose`, over its store (file `compose_more`).
#![allow(
    unused_imports,
    reason = "the same imports open every call set; each uses only some of them"
)]

use crate::client::CallError;
use crate::compose::*;
use mail_domain::AccountId;
use mail_domain::*;
use mail_logic::accounts::Configured;
use mail_logic::editor::Doc;
use mail_store::*;

impl super::compose::Compose<'_> {
    /// `crate::compose::sending_identities`.
    pub async fn sending_identities(&self) -> Vec<Identity> {
        self.0
            .on_runtime(
                async move |client| match super::compose::snapshot(&client).await {
                    Some(mut read) => crate::compose::sending_identities(&mut read).await,
                    None => Vec::new(),
                },
            )
            .await
    }
}
