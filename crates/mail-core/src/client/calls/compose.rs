//! What the client calls in `crate::compose`, over its store (file `compose`).

use crate::client::CallError;
use crate::client::Client;
use crate::error::Logged;
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::*;
use mail_logic::compose::*;
use mail_store::{Read, StoreError, Write};

/// What the client calls in `crate::compose`.
#[derive(Clone, Copy, Debug)]
pub struct Compose<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::compose`, over this client's store.
    pub fn compose(&self) -> Compose<'_> {
        Compose(self)
    }
}

impl Compose<'_> {
    /// Read in a snapshot of its own.
    pub(super) async fn read<T, E>(
        &self,
        read: impl AsyncFnOnce(&mut Read) -> Result<T, E>,
    ) -> Result<T, CallError>
    where
        CallError: From<E>,
    {
        let mut snapshot = self.0.store().read().await?;
        Ok(read(&mut snapshot).await?)
    }

    /// Write in a transaction of its own, committed when `write` succeeds.
    pub(super) async fn write<T, E>(
        &self,
        write: impl AsyncFnOnce(&mut Write) -> Result<T, E>,
    ) -> Result<T, CallError>
    where
        CallError: From<E>,
    {
        let mut transaction = self.0.store().write().await?;
        let done = write(&mut transaction).await?;
        transaction.commit().await?;
        Ok(done)
    }

    /// A snapshot for a call that has no error to say: `None`, after saying why, when there is
    /// none to be had.
    pub(super) async fn snapshot(&self) -> Option<Read> {
        self.0
            .store()
            .read()
            .await
            .or_log("the store could not be read")
    }

    /// `crate::compose::account_for`.
    pub async fn account_for(&self, wanted: Option<&str>) -> Result<AccountId, CallError> {
        self.read(async |read| crate::compose::account_for(read, wanted).await)
            .await
    }

    /// `crate::compose::attach_bytes`.
    pub async fn attach_bytes(
        &self,
        draft: DraftId,
        name: &str,
        bytes: &[u8],
        now: Timestamp,
    ) -> Result<Draft, CallError> {
        self.write(async |write| {
            crate::compose::attach_bytes(write, draft, name, bytes, now).await
        })
        .await
    }

    /// `crate::compose::attached_to`.
    pub async fn attached_to(&self, draft: &Draft) -> Vec<(String, String)> {
        match self.snapshot().await {
            Some(mut read) => crate::compose::attached_to(&mut read, draft).await,
            None => Vec::new(),
        }
    }

    /// `crate::compose::discard`.
    pub async fn discard(&self, draft: DraftId) -> Result<String, CallError> {
        self.write(async |write| crate::compose::discard(write, draft).await)
            .await
    }

    /// `crate::compose::draft_forward`.
    pub async fn draft_forward(
        &self,
        message: MessageId,
        to: &[Address],
        body: &str,
        now: Timestamp,
    ) -> Result<Draft, CallError> {
        self.write(async |write| {
            crate::compose::draft_forward(write, message, to, body, now).await
        })
        .await
    }

    /// `crate::compose::draft_forward_attached`.
    pub async fn draft_forward_attached(
        &self,
        message: MessageId,
        to: &[Address],
        body: &str,
        now: Timestamp,
    ) -> Result<Draft, CallError> {
        self.write(async |write| {
            crate::compose::draft_forward_attached(write, message, to, body, now).await
        })
        .await
    }

    /// `crate::compose::draft_mailto`.
    pub async fn draft_mailto(
        &self,
        account: AccountId,
        link: &email_headers::MailtoUri,
        now: Timestamp,
    ) -> Result<Draft, CallError> {
        self.write(async |write| {
            crate::compose::draft_mailto(write, account, link, now).await
        })
        .await
    }

    /// `crate::compose::draft_new`.
    pub async fn draft_new(
        &self,
        account: AccountId,
        to: &[Address],
        subject: &str,
        body: &str,
        now: Timestamp,
    ) -> Result<Draft, CallError> {
        self.write(async |write| {
            crate::compose::draft_new(write, account, to, subject, body, now).await
        })
        .await
    }

    /// `crate::compose::draft_reply`.
    pub async fn draft_reply(
        &self,
        message: MessageId,
        scope: ReplyScope,
        body: &str,
        now: Timestamp,
    ) -> Result<Draft, CallError> {
        self.write(async |write| {
            crate::compose::draft_reply(write, message, scope, body, now).await
        })
        .await
    }

    /// `crate::compose::identity_of`.
    pub async fn identity_of(
        &self,
        account: AccountId,
        wanted: Option<IdentityId>,
    ) -> Result<Identity, CallError> {
        self.read(async |read| crate::compose::identity_of(read, account, wanted).await)
            .await
    }

    /// `crate::compose::move_draft_to`.
    pub async fn move_draft_to(
        &self,
        draft: DraftId,
        account: AccountId,
        now: Timestamp,
    ) -> Result<Draft, CallError> {
        self.write(async |write| {
            crate::compose::move_draft_to(write, draft, account, now).await
        })
        .await
    }

    /// `crate::compose::queue_with`.
    pub async fn queue_with(
        &self,
        secrets: &crate::secrets::Vault,
        ask: mail_logic::protection::Ask<'_>,
        draft: DraftId,
        leaves: Leaves,
        now: Timestamp,
    ) -> Result<(Draft, mail_domain::mime::Posting), crate::client::protect::SendError>
    {
        crate::compose::queue_with(self.0.store(), secrets, ask, draft, leaves, now).await
            .map_err(crate::client::protect::SendError::from)
    }

    /// `crate::compose::save`.
    pub async fn save(&self, draft: &Draft) -> Result<(), CallError> {
        self.write(async |write| crate::compose::save(write, draft).await)
            .await
    }

    /// `crate::compose::sending_accounts`.
    pub async fn sending_accounts(&self) -> Vec<(String, AccountId)> {
        match self.snapshot().await {
            Some(mut read) => crate::compose::sending_accounts(&mut read).await,
            None => Vec::new(),
        }
    }

    /// `crate::compose::attach_inline`.
    pub async fn attach_inline(
        &self,
        draft: DraftId,
        name: &str,
        bytes: &[u8],
        now: Timestamp,
    ) -> Result<(Draft, mail_domain::ContentId), CallError> {
        self.write(async |write| {
            crate::compose::attach_inline(write, draft, name, bytes, now).await
        })
        .await
    }

    /// `crate::compose::copy_myself`.
    pub async fn copy_myself(&self, draft: DraftId, to: Myself) -> Result<Draft, CallError> {
        self.write(async |write| crate::compose::copy_myself(write, draft, to).await)
            .await
    }

    /// `crate::compose::draft_again`.
    pub async fn draft_again(&self, message: MessageId, now: Timestamp) -> Result<Draft, CallError> {
        self.write(async |write| crate::compose::draft_again(write, message, now).await)
            .await
    }

    /// `crate::compose::draft_answer`.
    pub async fn draft_answer(
        &self,
        message: MessageId,
        to: Answer,
        quote: Quote<'_>,
        now: Timestamp,
        placement: mail_logic::signature::Placement,
    ) -> Result<Draft, CallError> {
        self.write(async |write| {
            crate::compose::draft_answer(write, message, to, quote, now, placement).await
        })
        .await
    }

    /// `crate::compose::inline_parts`.
    pub async fn inline_parts(&self, draft: &Draft) -> Vec<mail_domain::mime::ParsedPart> {
        match self.snapshot().await {
            Some(mut read) => crate::compose::inline_parts(&mut read, draft).await,
            None => Vec::new(),
        }
    }

    /// `crate::compose::keep_on_server`.
    pub async fn keep_on_server(&self, draft: DraftId, now: Timestamp) -> Result<bool, CallError> {
        self.write(async |write| crate::compose::keep_on_server(write, draft, now).await)
            .await
    }

    /// `crate::compose::move_draft_to_identity`.
    pub async fn move_draft_to_identity(
        &self,
        draft: DraftId,
        identity: IdentityId,
        now: Timestamp,
    ) -> Result<Draft, CallError> {
        self.write(async |write| {
            crate::compose::move_draft_to_identity(write, draft, identity, now).await
        })
        .await
    }

    /// `crate::compose::queue_sized`.
    pub async fn queue_sized(
        &self,
        secrets: &crate::secrets::Vault,
        ask: mail_logic::protection::Ask<'_>,
        draft: DraftId,
        leaves: Leaves,
        pictures: mail_logic::picture::PictureSize,
        now: Timestamp,
    ) -> Result<(Draft, mail_domain::mime::Posting), crate::client::protect::SendError>
    {
        crate::compose::queue_sized(self.0.store(), secrets, ask, draft, leaves, pictures, now).await
            .map_err(crate::client::protect::SendError::from)
    }

    /// `crate::compose::queue_reminding`.
    pub async fn queue_reminding(
        &self,
        secrets: &crate::secrets::Vault,
        ask: mail_logic::protection::Ask<'_>,
        (draft, pictures): (DraftId, mail_logic::picture::PictureSize),
        (leaves, remind): (Leaves, Option<Timestamp>),
        now: Timestamp,
    ) -> Result<(Draft, mail_domain::mime::Posting), crate::client::protect::SendError>
    {
        crate::compose::queue_reminding(
            self.0.store(),
            secrets,
            ask,
            (draft, pictures),
            (leaves, remind),
            now,
        ).await
        .map_err(crate::client::protect::SendError::from)
    }

    /// `crate::compose::withdraw_redirect`.
    pub async fn withdraw_redirect(&self, redirected: &Redirected) -> Result<(), CallError> {
        self.write(async |write| crate::compose::withdraw_redirect(write, redirected).await)
            .await
    }

    /// `crate::compose::written_as`.
    pub async fn written_as(&self, message: MessageId) -> Option<Written> {
        let mut read = self.snapshot().await?;
        crate::compose::written_as(&mut read, message).await
    }

    /// `crate::compose::unsend`.
    pub async fn unsend(&self, draft: DraftId, now: Timestamp) -> Result<Draft, CallError> {
        self.write(async |write| crate::compose::unsend(write, draft, now).await)
            .await
    }
}
