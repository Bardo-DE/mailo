//! What the client calls in `crate::compose`, over its store (file `compose`).

use crate::client::CallError;
use crate::client::Client;
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::*;
use mail_logic::compose::*;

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
    /// `crate::compose::account_for`.
    pub async fn account_for(&self, wanted: Option<&str>) -> Result<AccountId, CallError> {
        crate::compose::account_for(self.0.store(), wanted).await
            .map_err(crate::client::CallError::from)
    }

    /// `crate::compose::attach_bytes`.
    pub async fn attach_bytes(
        &self,
        draft: DraftId,
        name: &str,
        bytes: &[u8],
        now: Timestamp,
    ) -> Result<Draft, CallError> {
        crate::compose::attach_bytes(self.0.store(), draft, name, bytes, now).await
            .map_err(crate::client::CallError::from)
    }

    /// `crate::compose::attached_to`.
    pub async fn attached_to(&self, draft: &Draft) -> Vec<(String, String)> {
        crate::compose::attached_to(self.0.store(), draft).await
    }

    /// `crate::compose::discard`.
    pub async fn discard(&self, draft: DraftId) -> Result<String, CallError> {
        crate::compose::discard(self.0.store(), draft).await.map_err(crate::client::CallError::from)
    }

    /// `crate::compose::draft_forward`.
    pub async fn draft_forward(
        &self,
        message: MessageId,
        to: &[Address],
        body: &str,
        now: Timestamp,
    ) -> Result<Draft, CallError> {
        crate::compose::draft_forward(self.0.store(), message, to, body, now).await
            .map_err(crate::client::CallError::from)
    }

    /// `crate::compose::draft_forward_attached`.
    pub async fn draft_forward_attached(
        &self,
        message: MessageId,
        to: &[Address],
        body: &str,
        now: Timestamp,
    ) -> Result<Draft, CallError> {
        crate::compose::draft_forward_attached(self.0.store(), message, to, body, now).await
            .map_err(crate::client::CallError::from)
    }

    /// `crate::compose::draft_mailto`.
    pub async fn draft_mailto(
        &self,
        account: AccountId,
        link: &email_headers::MailtoUri,
        now: Timestamp,
    ) -> Result<Draft, CallError> {
        crate::compose::draft_mailto(self.0.store(), account, link, now).await
            .map_err(crate::client::CallError::from)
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
        crate::compose::draft_new(self.0.store(), account, to, subject, body, now).await
            .map_err(crate::client::CallError::from)
    }

    /// `crate::compose::draft_reply`.
    pub async fn draft_reply(
        &self,
        message: MessageId,
        scope: ReplyScope,
        body: &str,
        now: Timestamp,
    ) -> Result<Draft, CallError> {
        crate::compose::draft_reply(self.0.store(), message, scope, body, now).await
            .map_err(crate::client::CallError::from)
    }

    /// `crate::compose::identity_of`.
    pub async fn identity_of(
        &self,
        account: AccountId,
        wanted: Option<IdentityId>,
    ) -> Result<Identity, CallError> {
        crate::compose::identity_of(self.0.store(), account, wanted).await
            .map_err(crate::client::CallError::from)
    }

    /// `crate::compose::move_draft_to`.
    pub async fn move_draft_to(
        &self,
        draft: DraftId,
        account: AccountId,
        now: Timestamp,
    ) -> Result<Draft, CallError> {
        crate::compose::move_draft_to(self.0.store(), draft, account, now).await
            .map_err(crate::client::CallError::from)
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
        crate::compose::save(self.0.store(), draft).await.map_err(crate::client::CallError::from)
    }

    /// `crate::compose::sending_accounts`.
    pub async fn sending_accounts(&self) -> Vec<(String, AccountId)> {
        crate::compose::sending_accounts(self.0.store())
    }

    /// `crate::compose::attach_inline`.
    pub async fn attach_inline(
        &self,
        draft: DraftId,
        name: &str,
        bytes: &[u8],
        now: Timestamp,
    ) -> Result<(Draft, mail_domain::ContentId), CallError> {
        crate::compose::attach_inline(self.0.store(), draft, name, bytes, now).await
            .map_err(crate::client::CallError::from)
    }

    /// `crate::compose::copy_myself`.
    pub async fn copy_myself(&self, draft: DraftId, to: Myself) -> Result<Draft, CallError> {
        crate::compose::copy_myself(self.0.store(), draft, to).await
            .map_err(crate::client::CallError::from)
    }

    /// `crate::compose::draft_again`.
    pub async fn draft_again(&self, message: MessageId, now: Timestamp) -> Result<Draft, CallError> {
        crate::compose::draft_again(self.0.store(), message, now).await
            .map_err(crate::client::CallError::from)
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
        crate::compose::draft_answer(self.0.store(), message, to, quote, now, placement).await
            .map_err(crate::client::CallError::from)
    }

    /// `crate::compose::inline_parts`.
    pub async fn inline_parts(&self, draft: &Draft) -> Vec<mail_domain::mime::ParsedPart> {
        crate::compose::inline_parts(self.0.store(), draft).await
    }

    /// `crate::compose::keep_on_server`.
    pub async fn keep_on_server(&self, draft: DraftId, now: Timestamp) -> Result<bool, CallError> {
        crate::compose::keep_on_server(self.0.store(), draft, now).await
            .map_err(crate::client::CallError::from)
    }

    /// `crate::compose::move_draft_to_identity`.
    pub async fn move_draft_to_identity(
        &self,
        draft: DraftId,
        identity: IdentityId,
        now: Timestamp,
    ) -> Result<Draft, CallError> {
        crate::compose::move_draft_to_identity(self.0.store(), draft, identity, now).await
            .map_err(crate::client::CallError::from)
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
        crate::compose::withdraw_redirect(self.0.store(), redirected).await
            .map_err(crate::client::CallError::from)
    }

    /// `crate::compose::written_as`.
    pub async fn written_as(&self, message: MessageId) -> Option<Written> {
        crate::compose::written_as(self.0.store(), message).await
    }

    /// `crate::compose::unsend`.
    pub async fn unsend(&self, draft: DraftId, now: Timestamp) -> Result<Draft, CallError> {
        crate::compose::unsend(self.0.store(), draft, now).await
            .map_err(crate::client::CallError::from)
    }
}
