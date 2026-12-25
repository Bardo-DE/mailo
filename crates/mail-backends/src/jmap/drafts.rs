//! The Drafts mailbox over JMAP: the emails there with `$draft`. An email's content never
//! changes (RFC 8621 §4), so a changed draft is another email, and a copy has no version.
//!
//! Listing is `Email/query` and `Email/get` in one request a page; putting a copy up is an upload
//! and an `Email/import`; removing one is an `Email/set` in a request of its own, asked only once
//! the new copy's import has been answered.

use super::remote::{imported, is_draft, permanent};
use super::{Client, Jmap, at};
use crate::{Answer, DraftFolder, Drafts, Error, Put, Removed};
use mail_domain::{JmapEmailId, JmapMailboxId, MailboxRole, RemoteRef};
use mail_logic::draft_copy::{Listed, Written};
use mail_proto::jmap::{self, CORE, EmailSummary, Ids, MAIL, QueryPage};
use mail_proto::{ProtoError, Refusal};
use tokio_util::sync::CancellationToken;

/// Most drafts asked for per page.
const PAGE: u64 = 256;

/// A listing that cannot be taken for the whole of the mailbox: a draft left out would read as
/// one removed elsewhere.
fn not_whole(what: &str) -> Error {
    Error::Proto(ProtoError::Refused {
        kind: Refusal::Transient,
        text: format!("the listing of drafts did not come whole: {what}"),
    })
}

impl Jmap {
    /// The Drafts mailbox spelled `folder`, when it is the server's.
    async fn drafts_mailbox(
        &self,
        client: &Client,
        folder: &str,
    ) -> Result<Option<JmapMailboxId>, Error> {
        let mailboxes = self.known_mailboxes(client).await?;
        Ok(mailboxes
            .id_for_path(folder)
            .filter(|id| mailboxes.id_for_role(MailboxRole::Drafts) == Some(*id))
            .cloned())
    }

    async fn listed_drafts(
        &self,
        folder: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<DraftFolder>, Error> {
        let client = self.session().await?;
        let Some(drafts) = self.drafts_mailbox(&client, folder).await? else {
            return Ok(None);
        };
        let account = &client.session.account;
        let limit = PAGE.min(client.session.limits.max_objects_in_get as u64);
        let mut found: Vec<Listed> = Vec::new();
        let mut state: Option<String> = None;
        let mut position = 0;
        loop {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            let calls = [
                jmap::drafts_query(account, &drafts, position, limit, "q"),
                jmap::email_get(
                    account,
                    Ids::ResultOf {
                        call: "q".to_owned(),
                        name: "Email/query",
                        path: "/ids",
                    },
                    &["id", "messageId"],
                    "g",
                ),
            ];
            let responses = client.call(&[CORE, MAIL], &calls).await?;
            let page = QueryPage::parse(responses.answer("q", "Email/query")?)?;
            if state.as_ref().is_some_and(|then| *then != page.query_state) {
                return Err(not_whole("it changed between two pages"));
            }
            state = Some(page.query_state);
            let emails = EmailSummary::parse_list(responses.answer("g", "Email/get")?)?;
            if emails.len() != page.ids.len() {
                return Err(not_whole("a draft went while it was listed"));
            }
            found.extend(emails.into_iter().map(|email| Listed {
                remote: at(&email.id),
                version: None,
                message_id: email.message_id.into_iter().next(),
            }));
            position += page.ids.len() as u64;
            match page.total {
                Some(total) if position >= total => break,
                _ if page.ids.is_empty() && page.total.is_none() => break,
                _ if page.ids.is_empty() => return Err(not_whole("a page came empty")),
                _ => {}
            }
        }
        Ok(Some(DraftFolder {
            uidvalidity: None,
            drafts: found,
        }))
    }

    /// The email at `remote` with `properties`, when the server still has it.
    async fn one_draft(
        &self,
        client: &Client,
        id: &JmapEmailId,
        properties: &[&str],
    ) -> Result<Option<EmailSummary>, Error> {
        let account = &client.session.account;
        let call = jmap::email_get(account, Ids::Listed(vec![id.clone()]), properties, "g");
        let responses = client.call(&[CORE, MAIL], &[call]).await?;
        Ok(EmailSummary::parse_list(responses.answer("g", "Email/get")?)?.pop())
    }

    async fn draft_bytes(&self, remote: &RemoteRef) -> Result<Option<Vec<u8>>, Error> {
        let RemoteRef::Jmap { email_id } = remote else {
            return Ok(None);
        };
        let client = self.session().await?;
        match self.one_draft(&client, email_id, &["id", "blobId"]).await? {
            Some(email) => Ok(Some(client.download(&email.blob_id).await?)),
            None => Ok(None),
        }
    }

    async fn put_draft(&self, folder: &str, raw: Vec<u8>) -> Result<Put, Error> {
        let client = self.session().await?;
        let Some(drafts) = self.drafts_mailbox(&client, folder).await? else {
            return Err(permanent(format!(
                "{folder:?} is not the server's Drafts mailbox, so no draft was kept in it"
            )));
        };
        let account = &client.session.account;
        let blob = client.upload(raw).await?;
        let call = jmap::email_import(account, &blob, &drafts, &["$draft", "$seen"], None, "i");
        let made = imported(&client, call, "keeping the draft on the server").await?;
        Ok(Put::Kept(made.map(|remote| (remote, None))))
    }

    async fn remove_draft(&self, remote: &RemoteRef) -> Result<Removed, Error> {
        let RemoteRef::Jmap { email_id } = remote else {
            return Ok(Removed::Stays);
        };
        let client = self.session().await?;
        let mailboxes = self.known_mailboxes(&client).await?;
        let Some(drafts) = mailboxes.id_for_role(MailboxRole::Drafts) else {
            return Ok(Removed::Stays);
        };
        let properties = ["id", "mailboxIds", "keywords"];
        let Some(email) = self.one_draft(&client, email_id, &properties).await? else {
            return Ok(Removed::Gone);
        };
        if !is_draft(&email, drafts) {
            return Ok(Removed::Stays);
        }
        self.set(&client, Vec::new(), vec![email.id], &mut Vec::new())
            .await?;
        Ok(Removed::Gone)
    }
}

impl Drafts for Jmap {
    fn list<'a>(
        &'a self,
        folder: &'a str,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Option<DraftFolder>, Error>> {
        Box::pin(async move { self.noted(self.listed_drafts(folder, cancel).await).await })
    }

    fn read<'a>(
        &'a self,
        remote: &'a RemoteRef,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Option<Vec<u8>>, Error>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            self.noted(self.draft_bytes(remote).await).await
        })
    }

    fn put<'a>(
        &'a self,
        folder: &'a str,
        _: &'a str,
        raw: Vec<u8>,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Put, Error>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            self.noted(self.put_draft(folder, raw).await).await
        })
    }

    fn remove<'a>(
        &'a self,
        remote: &'a RemoteRef,
        _: Option<&'a str>,
        _: Written,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Removed, Error>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            self.noted(self.remove_draft(remote).await).await
        })
    }
}
