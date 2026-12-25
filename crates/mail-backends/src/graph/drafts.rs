//! The Drafts folder over Graph. A draft is changed in place, so which writing of it is meant is
//! its `changeKey`; its id is asked for as an immutable one (`Prefer: IdType="ImmutableId"`),
//! which a move does not change.
//!
//! A changed draft goes up from here as a new one, made from MIME, and the old one is moved to
//! Deleted Items, and only while its `changeKey` is still the one known. Whether Graph keeps an
//! uploaded draft's `Message-ID` is not documented: nothing here depends on it, as a copy is
//! known by the id the server answers. Not yet seen on a real account.

use super::client::{bytes, json as read_json, said, segment, unless_gone};
use super::pull::{values, with_query};
use super::{Asked, Graph, GraphError, refused_here};
use crate::{Answer, DraftFolder, Drafts, Error, Put, Removed};
use base64::Engine as _;
use mail_domain::{MailboxRole, RemoteRef};
use mail_logic::draft_copy::{Listed, Written};
use reqwest::{Method, header};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

/// The named property set on a draft made only to be sent (a message too large for `sendMail`),
/// so that no listing of drafts takes it for one. The GUID is this client's own.
pub(crate) const SENDING: &str = "String {8c1d4f4e-6a0b-4c55-9d0e-3a7f2b9c5e11} Name mailoSending";

const PREFER: &str = "IdType=\"ImmutableId\"";

/// Most pages of the Drafts folder followed: past it the listing is not whole.
const PAGES: usize = 100;

fn text<'a>(item: &'a Value, name: &str) -> Option<&'a str> {
    item.get(name).and_then(Value::as_str)
}

impl Graph {
    /// One request about drafts, their ids immutable.
    async fn draft_request(
        &self,
        method: Method,
        url: &str,
        body: Option<&Value>,
    ) -> Result<reqwest::Response, Error> {
        self.client
            .send(Asked::Mail, |http| {
                let request = http.request(method.clone(), url).header("Prefer", PREFER);
                match body {
                    Some(body) => request.json(body),
                    None => request,
                }
            })
            .await
    }

    async fn listed_drafts(&self, path: &str) -> Result<DraftFolder, Error> {
        let expand = format!("singleValueExtendedProperties($filter=id eq '{SENDING}')");
        let first = with_query(
            &self.client.url("mailFolders/drafts/messages"),
            &[
                ("$select", "id,changeKey,internetMessageId,isDraft"),
                ("$top", "100"),
                ("$expand", &expand),
            ],
        )?;
        let mut drafts = Vec::new();
        let mut next = Some(first);
        for _ in 0..PAGES {
            let Some(url) = next.take() else {
                return Ok(DraftFolder {
                    uidvalidity: None,
                    drafts,
                });
            };
            let answered = self.draft_request(Method::GET, &url, None).await?;
            let page = read_json(answered, "list of drafts").await?;
            // An answer with no list is not an empty folder.
            if page.get("value").and_then(Value::as_array).is_none() {
                return Err(GraphError::DraftsUnlisted.into());
            }
            for item in values(&page) {
                let sending = item
                    .get("singleValueExtendedProperties")
                    .and_then(Value::as_array)
                    .is_some_and(|set| !set.is_empty());
                if sending || item.get("isDraft").and_then(Value::as_bool) != Some(true) {
                    continue;
                }
                let Some(id) = text(item, "id") else {
                    return Err(GraphError::DraftsUnlisted.into());
                };
                drafts.push(Listed {
                    remote: RemoteRef::Graph {
                        mailbox: path.to_owned(),
                        id: id.to_owned(),
                    },
                    version: text(item, "changeKey").map(str::to_owned),
                    message_id: text(item, "internetMessageId")
                        .map(|id| id.trim_matches(['<', '>']).to_owned()),
                });
            }
            next = text(&page, "@odata.nextLink").map(str::to_owned);
        }
        match next {
            None => Ok(DraftFolder {
                uidvalidity: None,
                drafts,
            }),
            Some(_) => Err(GraphError::DraftsUnlisted.into()),
        }
    }

    async fn draft_bytes(&self, remote: &RemoteRef) -> Result<Option<Vec<u8>>, Error> {
        let RemoteRef::Graph { id, .. } = remote else {
            return Ok(None);
        };
        let url = self.client.url(&format!("messages/{}/$value", segment(id)));
        let answered = self.draft_request(Method::GET, &url, None).await;
        match unless_gone(answered)? {
            Some(answered) => Ok(Some(bytes(answered).await?)),
            None => Ok(None),
        }
    }

    async fn put_draft(&self, folder: &str, raw: &[u8]) -> Result<Put, Error> {
        if folder != self.path_for(MailboxRole::Drafts) {
            return Err(refused_here(
                "keeping a draft in a folder other than Drafts; Microsoft Graph creates a \
                 message from MIME only there",
            ));
        }
        let body = base64::engine::general_purpose::STANDARD.encode(raw);
        let url = self.client.url("messages");
        let made = self
            .client
            .send(Asked::Mail, |http| {
                http.post(&url)
                    .header("Prefer", PREFER)
                    .header(header::CONTENT_TYPE, "text/plain")
                    .body(body.clone())
            })
            .await?;
        let made = said(made).await;
        Ok(Put::Kept(text(&made, "id").map(|id| {
            let remote = RemoteRef::Graph {
                mailbox: folder.to_owned(),
                id: id.to_owned(),
            };
            (remote, text(&made, "changeKey").map(str::to_owned))
        })))
    }

    /// Move the draft to Deleted Items, when it is still the writing `version` names. Not a
    /// deletion forever, which stays refused outside Deleted Items and Junk Email.
    async fn remove_draft(
        &self,
        remote: &RemoteRef,
        version: Option<&str>,
    ) -> Result<Removed, Error> {
        let RemoteRef::Graph { id, .. } = remote else {
            return Ok(Removed::Stays);
        };
        let at = self.client.url(&format!("messages/{}", segment(id)));
        let url = with_query(&at, &[("$select", "changeKey,isDraft")])?;
        let answered = self.draft_request(Method::GET, &url, None).await;
        let Some(answered) = unless_gone(answered)? else {
            return Ok(Removed::Gone);
        };
        let now = read_json(answered, "draft").await?;
        if now.get("isDraft").and_then(Value::as_bool) != Some(true)
            || text(&now, "changeKey") != version
        {
            return Ok(Removed::Stays);
        }
        let body = json!({ "destinationId": "deleteditems" });
        let moved = self
            .draft_request(Method::POST, &format!("{at}/move"), Some(&body))
            .await;
        unless_gone(moved)?;
        Ok(Removed::Gone)
    }
}

/// `asked`, unless `cancel` has fired already. A request once sent is not dropped.
async fn unless_stopped<T>(
    cancel: &CancellationToken,
    asked: impl Future<Output = Result<T, Error>>,
) -> Result<T, Error> {
    if cancel.is_cancelled() {
        return Err(Error::Cancelled);
    }
    asked.await
}

impl Drafts for Graph {
    fn list<'a>(
        &'a self,
        folder: &'a str,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Option<DraftFolder>, Error>> {
        Box::pin(async move {
            unless_stopped(cancel, self.listed_drafts(folder))
                .await
                .map(Some)
        })
    }

    fn read<'a>(
        &'a self,
        remote: &'a RemoteRef,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Option<Vec<u8>>, Error>> {
        Box::pin(unless_stopped(cancel, self.draft_bytes(remote)))
    }

    fn put<'a>(
        &'a self,
        folder: &'a str,
        _: &'a str,
        raw: Vec<u8>,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Put, Error>> {
        Box::pin(async move { unless_stopped(cancel, self.put_draft(folder, &raw)).await })
    }

    fn remove<'a>(
        &'a self,
        remote: &'a RemoteRef,
        version: Option<&'a str>,
        _: Written,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Removed, Error>> {
        Box::pin(unless_stopped(cancel, self.remove_draft(remote, version)))
    }
}
