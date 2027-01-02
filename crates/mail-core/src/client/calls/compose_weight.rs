//! What the client calls in `crate::compose`, over its store (file `compose_weight`).
#![allow(
    unused_imports,
    reason = "the same imports open every call set; each uses only some of them"
)]

use crate::client::CallError;
use crate::compose::*;
use mail_domain::AccountId;
use mail_domain::*;
use mail_logic::accounts::Configured;
use mail_logic::compose::ATTACHMENT_BUDGET;
use mail_logic::compose::weight::{SendLimit, Weight};
use mail_logic::editor::Doc;
use mail_store::*;

impl super::compose::Compose<'_> {
    /// `crate::compose::send_limit`: the usual limit when the store cannot be read.
    pub async fn send_limit(&self, account: &AccountId) -> SendLimit {
        let account = account.clone();
        self.0
            .on_runtime(
                async move |client| match super::compose::snapshot(&client).await {
                    Some(mut read) => crate::compose::send_limit(&mut read, &account).await,
                    None => SendLimit::USUAL,
                },
            )
            .await
    }

    /// `crate::compose::attach_cap`: [`ATTACHMENT_BUDGET`] when the store cannot be read.
    pub async fn attach_cap(&self, account: &AccountId) -> u64 {
        let account = account.clone();
        self.0
            .on_runtime(
                async move |client| match super::compose::snapshot(&client).await {
                    Some(mut read) => crate::compose::attach_cap(&mut read, &account).await,
                    None => ATTACHMENT_BUDGET,
                },
            )
            .await
    }

    /// `crate::compose::left_behind`.
    pub async fn left_behind(&self, draft: &Draft) -> Result<Vec<String>, CallError> {
        let draft = draft.clone();
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(crate::compose::left_behind(&mut read, &draft).await?)
            })
            .await
    }

    /// `crate::compose::can_ask_delivery_report`: offered when the store cannot be read.
    pub async fn can_ask_delivery_report(&self, account: &AccountId) -> bool {
        let account = account.clone();
        self.0
            .on_runtime(
                async move |client| match super::compose::snapshot(&client).await {
                    Some(mut read) => {
                        crate::compose::can_ask_delivery_report(&mut read, &account).await
                    }
                    None => true,
                },
            )
            .await
    }

    /// `crate::compose::weigh`: nothing attached when the store cannot be read.
    pub async fn weigh(&self, draft: &Draft) -> Weight {
        let draft = draft.clone();
        self.0
            .on_runtime(
                async move |client| match super::compose::snapshot(&client).await {
                    Some(mut read) => crate::compose::weigh(&mut read, &draft).await,
                    None => Weight::of(
                        (draft.text.len() + draft.html.as_ref().map_or(0, String::len)) as u64,
                        &[],
                    ),
                },
            )
            .await
    }
}
