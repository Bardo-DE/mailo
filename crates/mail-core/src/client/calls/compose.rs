//! What the client calls in `crate::compose`, over its store (file `compose`).

use crate::client::CallError;
use crate::client::Client;
use crate::compose::Carried;
use crate::error::Logged;
use email_crypto::openpgp::Fingerprint;
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::*;
use mail_logic::compose::*;
use mail_store::Read;
use mail_store::Store;

/// What the client calls in `crate::compose`.
#[derive(Clone, Copy, Debug)]
pub struct Compose<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::compose`, over this client's store.
    pub fn compose(&self) -> Compose<'_> {
        Compose(self)
    }
}

/// A snapshot for a call that has no error to say: `None`, after saying why, when there is
/// none to be had.
pub(super) async fn snapshot(client: &Client) -> Option<Read> {
    client
        .store()
        .read()
        .await
        .or_log("the store could not be read")
}

/// Read the stored draft, and write what `edit` makes of it, in one transaction. When it is
/// gone and `apart` says what it last was, that is written instead, as a draft of its own.
async fn rewritten(
    store: &Store,
    draft: DraftId,
    apart: Option<Draft>,
    edit: impl FnOnce(&Draft) -> Draft,
) -> Result<Option<Draft>, CallError> {
    let mut write = store.write().await?;
    let base = match (crate::read::draft(&mut write, draft).await?, apart) {
        (Some(base), _) => base,
        (None, Some(last)) => Draft {
            id: DraftId::generate(),
            state: SendState::Editing,
            ..last
        },
        (None, None) => return Ok(None),
    };
    let edited = edit(&base);
    crate::compose::save(&mut write, &edited).await?;
    write.commit().await?;
    Ok(Some(edited))
}

impl Compose<'_> {
    /// `crate::compose::account_for`.
    pub async fn account_for(
        &self,
        wanted: Option<&str>,
        writing: &Writing,
    ) -> Result<AccountId, CallError> {
        let (wanted, writing) = (wanted.map(str::to_owned), writing.clone());
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(crate::compose::account_for(&mut read, wanted.as_deref(), &writing).await?)
            })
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
        let (name, bytes) = (name.to_owned(), bytes.to_vec());
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                let done =
                    crate::compose::attach_bytes(&mut write, draft, &name, &bytes, now).await?;
                write.commit().await?;
                Ok(done)
            })
            .await
    }

    /// `crate::compose::detach_file`.
    pub async fn detach_file(
        &self,
        draft: DraftId,
        file: Carried,
        copies: usize,
        now: Timestamp,
    ) -> Result<Draft, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                let done =
                    crate::compose::detach_file(&mut write, draft, &file, copies, now).await?;
                write.commit().await?;
                Ok(done)
            })
            .await
    }

    /// Rewrite the stored draft `draft` as `edit` says. It is read and written in one
    /// transaction, so `edit` is made over what is there, and a draft on its way or sent is
    /// refused ([`crate::compose::save`]). A draft that is gone is not written back: `None`, or,
    /// when `apart` says what it last was, the words go into a new draft, which is returned.
    pub async fn rewrite(
        &self,
        draft: DraftId,
        apart: Option<Draft>,
        edit: impl FnOnce(&Draft) -> Draft + Send + 'static,
    ) -> Result<Option<Draft>, CallError> {
        self.0
            .on_runtime(async move |client| rewritten(client.store(), draft, apart, edit).await)
            .await
    }

    /// [`Compose::rewrite`] in a task of the client's own: nothing waits for it here, the caller
    /// going away cannot cancel it, and a stop of the client waits for it. `turn` is awaited
    /// first and its value held while the draft is written; `None` from it writes nothing.
    /// `wrote` is told what was written, while that value is still held.
    pub fn save_behind<T: Send + 'static>(
        &self,
        draft: DraftId,
        turn: impl Future<Output = Option<T>> + Send + 'static,
        apart: Option<Draft>,
        edit: impl FnOnce(&Draft) -> Draft + Send + 'static,
        wrote: impl FnOnce(&Draft) + Send + 'static,
    ) {
        self.0.task(move |shared| async move {
            let Some(_turn) = turn.await else {
                return;
            };
            if let Some(Some(written)) = rewritten(shared.store(), draft, apart, edit)
                .await
                .or_log("a draft could not be written as its page closed")
            {
                wrote(&written);
            }
        });
    }

    /// `crate::compose::attached_to`.
    pub async fn attached_to(&self, draft: &Draft) -> Vec<Carried> {
        let draft = draft.clone();
        self.0
            .on_runtime(async move |client| match snapshot(&client).await {
                Some(mut read) => crate::compose::attached_to(&mut read, &draft).await,
                None => Vec::new(),
            })
            .await
    }

    /// `crate::compose::abandoned`; one that cannot be told is kept.
    pub async fn abandoned(&self, draft: DraftId) -> bool {
        self.0
            .on_runtime(async move |client| {
                let Some(mut read) = snapshot(&client).await else {
                    return false;
                };
                crate::compose::abandoned(&mut read, draft)
                    .await
                    .or_log("whether anything was put in a draft could not be read")
                    .unwrap_or(false) // kept, not thrown away
            })
            .await
    }

    /// `crate::compose::discard`.
    pub async fn discard(&self, draft: DraftId) -> Result<String, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                let done = crate::compose::discard(&mut write, draft).await?;
                write.commit().await?;
                Ok(done)
            })
            .await
    }

    /// `crate::compose::draft_forward`.
    pub async fn draft_forward(
        &self,
        message: MessageId,
        to: &[Address],
        body: &str,
        now: Timestamp,
        writing: &Writing,
    ) -> Result<Draft, CallError> {
        let writing = writing.clone();
        let (to, body) = (to.to_vec(), body.to_owned());
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                let done =
                    crate::compose::draft_forward(&mut write, message, &to, &body, now, &writing)
                        .await?;
                write.commit().await?;
                Ok(done)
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
        writing: &Writing,
    ) -> Result<Draft, CallError> {
        let writing = writing.clone();
        let (to, body) = (to.to_vec(), body.to_owned());
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                let done = crate::compose::draft_forward_attached(
                    &mut write, message, &to, &body, now, &writing,
                )
                .await?;
                write.commit().await?;
                Ok(done)
            })
            .await
    }

    /// `crate::compose::draft_mailto`.
    pub async fn draft_mailto(
        &self,
        account: AccountId,
        link: &email_headers::MailtoUri,
        now: Timestamp,
        writing: &Writing,
    ) -> Result<Draft, CallError> {
        let writing = writing.clone();
        let link = link.clone();
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                let done =
                    crate::compose::draft_mailto(&mut write, account, &link, now, &writing).await?;
                write.commit().await?;
                Ok(done)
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
        writing: &Writing,
    ) -> Result<Draft, CallError> {
        let writing = writing.clone();
        let (to, subject, body) = (to.to_vec(), subject.to_owned(), body.to_owned());
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                let done = crate::compose::draft_new(
                    &mut write, account, &to, &subject, &body, now, &writing,
                )
                .await?;
                write.commit().await?;
                Ok(done)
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
        writing: &Writing,
    ) -> Result<Draft, CallError> {
        let writing = writing.clone();
        let body = body.to_owned();
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                let done =
                    crate::compose::draft_reply(&mut write, message, scope, &body, now, &writing)
                        .await?;
                write.commit().await?;
                Ok(done)
            })
            .await
    }

    /// `crate::compose::identity_of`.
    pub async fn identity_of(
        &self,
        account: AccountId,
        wanted: Option<IdentityId>,
    ) -> Result<Identity, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(crate::compose::identity_of(&mut read, account, wanted).await?)
            })
            .await
    }

    /// `crate::compose::move_draft_to`.
    pub async fn move_draft_to(
        &self,
        draft: DraftId,
        account: AccountId,
        now: Timestamp,
    ) -> Result<Draft, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                let done = crate::compose::move_draft_to(&mut write, draft, account, now).await?;
                write.commit().await?;
                Ok(done)
            })
            .await
    }

    /// `crate::compose::sending_accounts`.
    pub async fn sending_accounts(&self) -> Vec<(String, AccountId)> {
        self.0
            .on_runtime(async move |client| match snapshot(&client).await {
                Some(mut read) => crate::compose::sending_accounts(&mut read).await,
                None => Vec::new(),
            })
            .await
    }

    /// `crate::compose::attach_inline`.
    pub async fn attach_inline(
        &self,
        draft: DraftId,
        name: &str,
        bytes: &[u8],
        now: Timestamp,
    ) -> Result<(Draft, mail_domain::ContentId), CallError> {
        let (name, bytes) = (name.to_owned(), bytes.to_vec());
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                let done =
                    crate::compose::attach_inline(&mut write, draft, &name, &bytes, now).await?;
                write.commit().await?;
                Ok(done)
            })
            .await
    }

    /// `crate::compose::draft_again`.
    pub async fn draft_again(
        &self,
        message: MessageId,
        now: Timestamp,
        writing: &Writing,
    ) -> Result<Draft, CallError> {
        let writing = writing.clone();
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                let done = crate::compose::draft_again(&mut write, message, now, &writing).await?;
                write.commit().await?;
                Ok(done)
            })
            .await
    }

    /// `crate::compose::draft_answer`.
    pub async fn draft_answer(
        &self,
        message: MessageId,
        to: Answer,
        quote: Quote<'_>,
        now: Timestamp,
        writing: &Writing,
    ) -> Result<Draft, CallError> {
        let writing = writing.clone();
        let selection = match quote {
            Quote::Whole => None,
            Quote::Selection(text) => Some(text.to_owned()),
        };
        self.0
            .on_runtime(async move |client| {
                let quote = match &selection {
                    None => Quote::Whole,
                    Some(text) => Quote::Selection(text),
                };
                let mut write = client.store().write().await?;
                let done =
                    crate::compose::draft_answer(&mut write, message, to, quote, now, &writing)
                        .await?;
                write.commit().await?;
                Ok(done)
            })
            .await
    }

    /// `crate::compose::inline_parts`.
    pub async fn inline_parts(&self, draft: &Draft) -> Vec<mail_domain::mime::ParsedPart> {
        let draft = draft.clone();
        self.0
            .on_runtime(async move |client| match snapshot(&client).await {
                Some(mut read) => crate::compose::inline_parts(&mut read, &draft).await,
                None => Vec::new(),
            })
            .await
    }

    /// `crate::compose::passed_on_parts`.
    pub async fn passed_on(
        &self,
        original: &mail_domain::Original,
    ) -> Option<(String, Vec<mail_domain::mime::ParsedPart>)> {
        let original = original.clone();
        self.0
            .on_runtime(async move |client| match snapshot(&client).await {
                Some(mut read) => crate::compose::passed_on_parts(&mut read, &original).await,
                None => None,
            })
            .await
    }

    /// `crate::compose::copies_now`.
    pub async fn copies_now(&self, draft: DraftId, now: Timestamp) -> Result<(), CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                crate::compose::copies_now(&mut write, draft, now).await?;
                write.commit().await?;
                Ok(())
            })
            .await
    }

    /// `crate::compose::move_draft_to_identity`.
    pub async fn move_draft_to_identity(
        &self,
        draft: DraftId,
        identity: IdentityId,
        now: Timestamp,
    ) -> Result<Draft, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                let done = crate::compose::move_draft_to_identity(&mut write, draft, identity, now)
                    .await?;
                write.commit().await?;
                Ok(done)
            })
            .await
    }

    /// `crate::compose::queue_reminding`.
    pub async fn queue_reminding(
        &self,
        secrets: &mail_auth::Vault,
        ask: impl Fn(Fingerprint) -> Option<String> + Send + Sync + 'static,
        (draft, pictures): (DraftId, mail_logic::picture::PictureSize),
        (leaves, remind): (Leaves, Option<Timestamp>),
        now: Timestamp,
    ) -> Result<(Draft, mail_domain::mime::Posting), crate::client::protect::SendError> {
        let secrets = secrets.clone();
        self.0
            .on_runtime(async move |client| {
                crate::compose::queue_reminding(
                    client.store(),
                    &secrets,
                    &ask,
                    (draft, pictures),
                    (leaves, remind),
                    now,
                )
                .await
                .map_err(crate::client::protect::SendError::from)
            })
            .await
    }

    /// `crate::compose::withdraw_redirect`.
    pub async fn withdraw_redirect(&self, redirected: &Redirected) -> Result<(), CallError> {
        let redirected = redirected.clone();
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                crate::compose::withdraw_redirect(&mut write, &redirected).await?;
                write.commit().await?;
                Ok(())
            })
            .await
    }

    /// `crate::compose::written_as`.
    pub async fn written_as(&self, message: MessageId) -> Option<Written> {
        self.0
            .on_runtime(async move |client| {
                let mut read = snapshot(&client).await?;
                crate::compose::written_as(&mut read, message).await
            })
            .await
    }

    /// `crate::compose::unsend`.
    pub async fn unsend(&self, draft: DraftId, now: Timestamp) -> Result<Draft, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                let done = crate::compose::unsend(&mut write, draft, now).await?;
                write.commit().await?;
                Ok(done)
            })
            .await
    }
}
