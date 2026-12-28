//! Reading: the folders, one folder's delta, and the messages named.

use super::client::{bytes, json as read_json, segment, unless_gone};
use super::entry::{self, EXPAND, SELECT};
use super::{Asked, Graph, GraphError, INBOX, WELL_KNOWN};
use crate::{Answer, Bytes, Depth, Error, Got, Listing, Message, Next, Page, Pull, Start};
use jiff::Timestamp;
use mail_domain::{
    ArchiveMeans, Folder, FolderRoles, Holds, MailboxRole, RemoteRef, SpecialUse, Subscription,
    SyncCursor, WatchMode, presets::graph_poll_every,
};
use mail_net::NetError;
use reqwest::Method;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Messages per delta page, asked for with `Prefer: odata.maxpagesize`.
const PAGE: usize = 100;

/// Most folders listed, and deepest nesting followed. A listing is not where a mailbox with ten
/// thousand folders should find out it has them.
const MAX_FOLDERS: usize = 2000;
const MAX_DEPTH: usize = 12;

/// Requests in one `$batch`, Graph's most.
const BATCH: usize = 20;

/// The objects in an answer's `value` list. An answer without one holds none.
pub(super) fn values(answer: &Value) -> impl Iterator<Item = &Value> {
    values_of(answer, "value")
}

/// The objects in the list `answer` has under `name`, if it has one.
fn values_of<'a>(answer: &'a Value, name: &str) -> impl Iterator<Item = &'a Value> {
    answer
        .get(name)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

/// The text `page` has under `name`.
fn text<'a>(page: &'a Value, name: &str) -> Option<&'a str> {
    page.get(name).and_then(Value::as_str)
}

impl Graph {
    /// One page of `path`'s delta.
    async fn delta(&self, path: &str, start: Start<'_>) -> Result<Page, Error> {
        // A page that resumes asks the link it was given and nothing else: the folder's id is in
        // it already, and looking the id up could cost a listing of every folder each pass.
        let (url, resumed) = match start {
            Start::Since(SyncCursor::Graph { delta_link }) => (delta_link.clone(), true),
            // Another protocol's place means nothing here.
            Start::Since(_) | Start::Beginning | Start::Onward(_) => {
                (self.first_delta(path).await?, false)
            }
        };
        let answered = self
            .client
            .send(Asked::Mail, |http| {
                http.get(&url)
                    .header("Prefer", format!("odata.maxpagesize={PAGE}"))
            })
            .await;
        let page = match answered {
            Ok(page) => read_json(page, "delta page").await?,
            // The link has expired: Graph wants the folder synced again from the start.
            Err(Error::Graph(GraphError::Refused(refused))) if refused.status == 410 => {
                if resumed {
                    return Ok(Page::only(Next::Expired));
                }
                return Err(GraphError::DeltaWontStart {
                    path: path.to_owned(),
                }
                .into());
            }
            Err(e) => return Err(e),
        };
        let mut gone = Vec::new();
        let mut described: Vec<(RemoteRef, Value)> = Vec::new();
        for item in values(&page) {
            let Some(id) = item.get("id").and_then(Value::as_str) else {
                continue;
            };
            let remote = RemoteRef::Graph {
                mailbox: path.to_owned(),
                id: id.to_owned(),
            };
            match item.get("@removed") {
                Some(_) => gone.push(remote),
                None => described.push((remote, item.clone())),
            }
        }
        self.complete(&mut described).await?;
        // What could not be read whole is never stored as a message, only its state where it
        // says all of that.
        let (described, partial): (Vec<_>, Vec<_>) = described
            .into_iter()
            .partition(|(_, item)| entry::whole(item));
        let cursor = |link: &str| SyncCursor::Graph {
            delta_link: link.to_owned(),
        };
        Ok(Page {
            came: described
                .into_iter()
                .map(|(remote, item)| entry::message(remote, &item))
                .collect(),
            gone,
            seen: partial
                .into_iter()
                .filter_map(|(remote, item)| entry::state(remote, &item))
                .collect(),
            next: match (
                text(&page, "@odata.deltaLink"),
                text(&page, "@odata.nextLink"),
            ) {
                (None, Some(next)) => Next::Since(cursor(next)),
                (Some(end), _) => Next::End {
                    cursor: cursor(end),
                    holds: None,
                },
                // Nowhere to go on from, and not the end of anything: this page is asked again.
                (None, None) => {
                    return Err(Error::Proto(mail_proto::ProtoError::Malformed(
                        "Microsoft Graph's delta page: no link to go on from".to_owned(),
                    )));
                }
            },
            ..Page::only(Next::Expired)
        })
    }

    /// Each delta entry made whole, with the message's size and threading headers.
    ///
    /// A delta gives only what changed of a message it has named before, and refuses to expand
    /// the extended properties Graph keeps those two as (`400 Parsing OData Select and Expand
    /// failed`), so each message is asked on its own, twenty to a `$batch`. Where that fails an
    /// entry keeps what the delta said, unless it is not whole and the failure may pass: then the
    /// page fails and is asked again. One that has gone since the delta named it keeps what was
    /// said, and the next delta says it left.
    async fn complete(&self, described: &mut [(RemoteRef, Value)]) -> Result<(), Error> {
        let url = self.client.batch();
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("$select", SELECT)
            .append_pair("$expand", EXPAND)
            .finish();
        for chunk in described.chunks_mut(BATCH) {
            let requests: Vec<Value> = chunk
                .iter()
                .enumerate()
                .filter_map(|(n, (remote, _))| {
                    let RemoteRef::Graph { id, .. } = remote else {
                        return None;
                    };
                    let relative = format!("/me/messages/{}?{query}", segment(id));
                    Some(json!({ "id": n.to_string(), "method": "GET", "url": relative }))
                })
                .collect();
            let body = json!({ "requests": requests });
            let answered = self
                .client
                .ask(Asked::Mail, Method::POST, &url, Some(&body))
                .await;
            let Some(answered) = unless_gone(answered)? else {
                continue;
            };
            let answered = read_json(answered, "batch answer").await?;
            for response in values_of(&answered, "responses") {
                let n = response
                    .get("id")
                    .and_then(Value::as_str)
                    // An id this batch did not send names no message here: there is nothing to fill.
                    .and_then(|n| n.parse::<usize>().ok());
                let Some((_, item)) = n.and_then(|n| chunk.get_mut(n)) else {
                    continue;
                };
                // A response with no status is no answer.
                let status = response
                    .get("status")
                    .and_then(Value::as_u64)
                    // a number that is no HTTP status is none
                    .and_then(|status| u16::try_from(status).ok());
                let found = response.get("body").and_then(Value::as_object);
                if let (Some(200), Some(found), Some(entry)) = (status, found, item.as_object_mut())
                {
                    for (name, value) in found {
                        entry.insert(name.clone(), value.clone());
                    }
                } else if let Some(status @ (429 | 500..=599)) = status
                    && !entry::whole(item)
                {
                    let after = response
                        .get("headers")
                        .and_then(|headers| headers.get("Retry-After"))
                        .and_then(Value::as_str)
                        // a wait that is no number of seconds is none given
                        .and_then(|seconds| seconds.parse().ok())
                        .map(Duration::from_secs);
                    let said = response.get("body").map(Value::to_string);
                    return Err(GraphError::refused(
                        Asked::Mail,
                        status,
                        // a refusal with no body says nothing more than its status
                        &said.unwrap_or_default(),
                        after,
                    )
                    .into());
                }
            }
        }
        Ok(())
    }

    /// The first request of a delta over `path`, naming everything wanted.
    async fn first_delta(&self, path: &str) -> Result<String, Error> {
        let folder = self.folder_id(path).await?;
        let url = self
            .client
            .url(&format!("mailFolders/{}/messages/delta", segment(&folder)));
        // No `$expand`: a delta refuses the extended properties, which `properties` asks for.
        let query = [
            ("$select", SELECT),
            // Newest first, so the first pass over a large folder fetches this week's mail.
            ("$orderby", "receivedDateTime desc"),
        ];
        with_query(&url, &query)
    }

    /// Graph's id for the folder at `path`, listing the folders if it is not known yet.
    pub(super) async fn folder_id(&self, path: &str) -> Result<String, Error> {
        if path.eq_ignore_ascii_case(INBOX) {
            return Ok("inbox".to_owned());
        }
        if let Some(id) = self.known().folders.get(path) {
            return Ok(id.clone());
        }
        // A well-known name, as a path from before the first listing may be.
        if WELL_KNOWN.iter().any(|(name, _)| *name == path) {
            return Ok(path.to_owned());
        }
        self.list().await?;
        self.known()
            .folders
            .get(path)
            .cloned()
            .ok_or_else(|| GraphError::NoFolder(path.to_owned()).into())
    }

    /// The id of each well-known folder the mailbox has, and its role.
    async fn roles(&self) -> Result<HashMap<String, MailboxRole>, Error> {
        let mut roles = HashMap::new();
        for (name, role) in WELL_KNOWN {
            let url = self.client.url(&format!("mailFolders/{name}?$select=id"));
            let answered = self.client.ask(Asked::Mail, Method::GET, &url, None).await;
            if let Some(answered) = unless_gone(answered)?
                && let Some(id) = text(&read_json(answered, "folder").await?, "id")
            {
                roles.insert(id.to_owned(), role);
            }
        }
        Ok(roles)
    }

    /// Every folder, with the roles of the well-known ones folded into what is known.
    pub(super) async fn list(&self) -> Result<Vec<Folder>, Error> {
        // The well-known folders first, so their children are named under them.
        let roles = self.roles().await?;
        let mut listed: Vec<(String, String)> = Vec::new();
        // Depth first, by an explicit stack: (parent path, url, depth).
        let mut pending = vec![(None::<String>, self.client.url("mailFolders?$top=100"), 0)];
        while let Some((parent, first, depth)) = pending.pop() {
            let mut next = Some(first);
            while let Some(url) = next.take() {
                let answered = self.client.ask(Asked::Mail, Method::GET, &url, None).await;
                let Some(answered) = unless_gone(answered)? else {
                    break;
                };
                let page = read_json(answered, "folder list").await?;
                for folder in values(&page) {
                    let (Some(id), Some(name)) = (
                        folder.get("id").and_then(Value::as_str),
                        folder.get("displayName").and_then(Value::as_str),
                    ) else {
                        continue;
                    };
                    if folder.get("isHidden").and_then(Value::as_bool) == Some(true) {
                        continue;
                    }
                    let path = match (&parent, roles.get(id)) {
                        (None, Some(MailboxRole::Inbox)) => INBOX.to_owned(),
                        (Some(parent), _) => format!("{parent}/{name}"),
                        (None, _) => name.to_owned(),
                    };
                    let children = folder
                        .get("childFolderCount")
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    if children > 0 && depth < MAX_DEPTH {
                        let url = self.client.url(&format!(
                            "mailFolders/{}/childFolders?$top=100",
                            segment(id)
                        ));
                        pending.push((Some(path.clone()), url, depth + 1));
                    }
                    listed.push((path, id.to_owned()));
                    if listed.len() >= MAX_FOLDERS {
                        pending.clear();
                        break;
                    }
                }
                next = text(&page, "@odata.nextLink")
                    .filter(|_| listed.len() < MAX_FOLDERS)
                    .map(str::to_owned);
            }
        }
        Ok(self.learn(listed, &roles))
    }

    /// Keep what a listing said, and give it as folders.
    fn learn(
        &self,
        listed: Vec<(String, String)>,
        roles: &HashMap<String, MailboxRole>,
    ) -> Vec<Folder> {
        let folders = listed
            .iter()
            .map(|(path, id)| Folder {
                account: self.account.clone(),
                path: path.clone(),
                delimiter: Some('/'),
                special: roles.get(id).copied().map(SpecialUse::from),
                subscription: Subscription::Subscribed,
                holds: Holds::Mail,
            })
            .collect();
        let mut known = self.known();
        known.caps.folders = FolderRoles(
            listed
                .iter()
                .filter_map(|(path, id)| roles.get(id).map(|role| (path.clone(), *role)))
                .collect(),
        );
        if let Some(archive) = known.caps.folders.path(MailboxRole::Archive) {
            known.caps.archive = ArchiveMeans::MoveToFolder(archive.to_owned());
        }
        known.folders = listed.into_iter().collect();
        folders
    }

    async fn listing(&self, now: Timestamp) -> Result<Listing, Error> {
        let folders = self.list().await?;
        // Every Exchange mailbox answers to the well-known `inbox`, so a list without it is one
        // that went wrong.
        if !folders.iter().any(|f| f.special == Some(SpecialUse::Inbox)) {
            return Err(Error::NoInbox);
        }
        let mut known = self.known();
        known.caps.observed_at = now;
        // Set from the folders each time, rather than kept from when the account was added: what
        // Graph offers is this client's to decide, and an interval stored before it changed would
        // otherwise stay for as long as the account does.
        known.caps.watch = WatchMode::Poll {
            every: graph_poll_every(folders.len()),
        };
        Ok(Listing {
            folders: Some(folders),
            caps: known.caps.clone(),
            send_limit: mail_proto::SizeLimit::Absent,
            version: None,
        })
    }

    /// The message at `remote`, or `None` where it has moved or been deleted since it was listed:
    /// the next delta says which.
    async fn one(&self, remote: &RemoteRef, depth: Depth) -> Result<Option<Message>, Error> {
        let RemoteRef::Graph { id, .. } = remote else {
            return Ok(None);
        };
        let at = self.client.url(&format!("messages/{}", segment(id)));
        let url = match depth {
            Depth::Whole => format!("{at}/$value"),
            Depth::State | Depth::Headers { .. } => {
                with_query(&at, &[("$select", SELECT), ("$expand", EXPAND)])?
            }
        };
        let answered = self.client.ask(Asked::Mail, Method::GET, &url, None).await;
        let Some(answered) = unless_gone(answered)? else {
            return Ok(None);
        };
        Ok(Some(match depth {
            Depth::Whole => Message {
                remote: remote.clone(),
                bytes: Bytes::Whole(bytes(answered).await?),
                seen: None,
                size: None,
            },
            Depth::State | Depth::Headers { .. } => {
                let described = read_json(answered, "message").await?;
                entry::message(remote.clone(), &described)
            }
        }))
    }
}

/// `url` with `query` after it.
pub(super) fn with_query(url: &str, query: &[(&str, &str)]) -> Result<String, Error> {
    let mut parsed = url::Url::parse(url).map_err(|source| NetError::NotAUrl {
        text: url.to_owned(),
        source,
    })?;
    parsed.query_pairs_mut().extend_pairs(query);
    Ok(parsed.into())
}

/// `asked`, unless `cancel` fires first. For reading alone: a request dropped part way asked for
/// nothing to change.
async fn unless_cancelled<T>(
    cancel: &CancellationToken,
    asked: impl Future<Output = Result<T, Error>>,
) -> Result<T, Error> {
    tokio::select! {
        answered = asked => answered,
        () = cancel.cancelled() => Err(Error::Cancelled),
    }
}

impl Pull for Graph {
    /// Always listed: Graph has no name for a list of folders that says whether it changed.
    fn folders<'a>(
        &'a self,
        _: Option<&'a str>,
        _: &'a CancellationToken,
        now: Timestamp,
    ) -> Answer<'a, Result<Option<Listing>, Error>> {
        Box::pin(async move { self.listing(now).await.map(Some) })
    }

    fn page<'a>(
        &'a self,
        mailbox: &'a str,
        start: Start<'a>,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Page, Error>> {
        Box::pin(unless_cancelled(cancel, self.delta(mailbox, start)))
    }

    /// One request each: Graph gives a message's bytes alone.
    fn fetch<'a>(
        &'a self,
        wanted: &'a [RemoteRef],
        depth: Depth,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Got<Message>> {
        Box::pin(async move {
            let mut got = Vec::new();
            for remote in wanted {
                match unless_cancelled(cancel, self.one(remote, depth)).await {
                    Ok(message) => got.extend(message),
                    Err(e) => return Got { got, end: Err(e) },
                }
            }
            Got { got, end: Ok(()) }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{caps, graph};
    use super::*;
    use mail_domain::{ReadState, Star};

    /// A delta entry for a message named before, carrying only what changed.
    const CHANGED: &str = r#"{"value":[{"id":"G1","isRead":true}],
        "@odata.deltaLink":"https://graph.invalid/delta?$deltatoken=d2"}"#;

    async fn page_after(batch: (&'static str, &'static str)) -> Result<Page, Error> {
        let (server, _) = graph(caps(), move |line| match line {
            "POST /v1.0/$batch" => (batch.0, batch.1.to_owned()),
            _ => ("200 OK", CHANGED.to_owned()),
        })
        .await;
        // The link is the fake's own, so the page is asked of it.
        let link = SyncCursor::Graph {
            delta_link: server.client.url("delta"),
        };
        server.delta(INBOX, Start::Since(&link)).await
    }

    /// A change that says only that a message was read does not say it is unflagged.
    #[tokio::test]
    async fn a_change_is_asked_whole_and_what_cannot_be_asked_is_not_guessed() {
        let whole = page_after((
            "200 OK",
            r#"{"responses":[{"id":"0","status":200,"body":{"id":"G1",
                "receivedDateTime":"2026-09-20T08:00:00Z","subject":"Numbers",
                "isRead":true,"flag":{"flagStatus":"flagged"}}}]}"#,
        ))
        .await
        .unwrap();
        let seen = whole.came[0].seen.as_ref().unwrap();
        assert_eq!((seen.read, seen.star), (ReadState::Read, Star::Starred));

        let refused = page_after((
            "200 OK",
            r#"{"responses":[{"id":"0","status":403,"body":{}}]}"#,
        ))
        .await
        .unwrap();
        assert!(refused.came.is_empty() && refused.seen.is_empty());

        let throttled = page_after((
            "200 OK",
            r#"{"responses":[{"id":"0","status":429,"body":{}}]}"#,
        ))
        .await;
        assert!(
            throttled.is_err(),
            "the change is asked for again: {throttled:?}"
        );
    }
}
