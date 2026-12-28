//! Changing: flags, moves, copies, deletions, uploads and folders. The copies of drafts are
//! [`super::drafts`]'s.

use super::client::{said, segment, unless_gone};
use super::error::{GraphError, Refused};
use super::{Asked, Graph, INBOX, refused_here, well_known};
use crate::{Action, Answer, Did, Drafts, Error, Got, Remote};
use base64::Engine as _;
use mail_domain::{FolderWork, Keyword, MailboxRole, Membership, ReadState, RemoteRef, Star};
use reqwest::{Method, header};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

/// One change, made of each message it is for on its own.
enum Change {
    Patch(Value),
    /// To the folder Graph knows as `id`, at `path` here.
    Move {
        id: String,
        path: String,
    },
    Copy {
        id: String,
        path: String,
    },
    /// `POST /me/messages/{id}/permanentDelete` with no body, the user's "Delete forever" of mail
    /// in Deleted Items or Junk Email.
    ///
    /// Not `DELETE /me/messages/{id}`, which Exchange treats as a soft delete: the message moves
    /// to Deleted Items, or from there to Recoverable Items, and a message deleted forever from
    /// Junk Email would come back in Deleted Items on the next sync. `permanentDelete` (Graph
    /// v1.0, `message: permanentDelete`) moves it to the Purges folder of the dumpster, out of
    /// every client's reach. Written from that description; it could not be checked against
    /// Microsoft's live documentation or a tenant from where this was built.
    Destroy,
    /// `POST /me/messages/{id}/reportMessage` (Graph v1.0, `message: reportMessage`), leaving
    /// the message where it is: the move to Junk Email is queued as its own change. The body is
    /// the action's `ReportAction`.
    Report(&'static str),
}

/// `Projects/2026` as its parent and its own name.
fn split_path(path: &str) -> (Option<&str>, &str) {
    match path.rsplit_once('/') {
        Some((parent, name)) => (Some(parent), name),
        None => (None, path),
    }
}

/// The message `answer` names, in the folder at `path`.
fn named(answer: &Value, path: &str) -> Option<RemoteRef> {
    answer
        .get("id")
        .and_then(Value::as_str)
        .map(|id| RemoteRef::Graph {
            mailbox: path.to_owned(),
            id: id.to_owned(),
        })
}

impl Graph {
    /// Make `change` of each Graph message in `remotes`, in order, until one is refused.
    async fn each(
        &self,
        remotes: &[RemoteRef],
        change: &Change,
        cancel: &CancellationToken,
    ) -> Got<Did> {
        let mut got = Vec::new();
        for remote in remotes {
            // Between messages and not within one: a move dropped on the way back is one whose
            // new address nobody heard.
            if cancel.is_cancelled() {
                return Got {
                    got,
                    end: Err(Error::Cancelled),
                };
            }
            match self.change(remote, change).await {
                Ok(did) => got.extend(did),
                Err(e) => return Got { got, end: Err(e) },
            }
        }
        Got { got, end: Ok(()) }
    }

    async fn change(&self, remote: &RemoteRef, change: &Change) -> Result<Option<Did>, Error> {
        let RemoteRef::Graph { id, mailbox } = remote else {
            return Ok(None);
        };
        let at = self.client.url(&format!("messages/{}", segment(id)));
        let (method, url, body) = match change {
            Change::Patch(patch) => (Method::PATCH, at.clone(), Some(patch.clone())),
            Change::Move { id, .. } => (
                Method::POST,
                format!("{at}/move"),
                Some(json!({ "destinationId": id })),
            ),
            // One already there is left alone: a copy beside it is not what was asked for.
            Change::Copy { path, .. } if mailbox == path => {
                return Ok(Some(Did::Changed(remote.clone())));
            }
            Change::Copy { id, .. } => (
                Method::POST,
                format!("{at}/copy"),
                Some(json!({ "destinationId": id })),
            ),
            Change::Destroy => (Method::POST, format!("{at}/permanentDelete"), None),
            Change::Report(action) => (
                Method::POST,
                format!("{at}/reportMessage"),
                Some(json!({ "IsMessageMoveRequested": false, "ReportAction": action })),
            ),
        };
        let answered = self
            .client
            .ask(Asked::Mail, method, &url, body.as_ref())
            .await;
        // A refused report only loses what Microsoft would have learned (some national clouds
        // have no such action): the message is in Junk Email and reported here regardless, which
        // failing the change would undo.
        let answered = match (change, answered) {
            (
                Change::Report(_),
                Err(
                    why @ Error::Graph(GraphError::Refused(Refused {
                        status: 400 | 403 | 501,
                        ..
                    })),
                ),
            ) => {
                log::warn!("Microsoft Graph took no report of a message: {why}");
                return Ok(Some(Did::Changed(remote.clone())));
            }
            (_, answered) => answered,
        };
        // Gone since it was listed: the next delta says where, and nothing is left to change here.
        // A move or a copy answers the same for a folder that has gone, and then nothing was done.
        let Some(answered) = unless_gone(answered)? else {
            if let Change::Move { path, .. } | Change::Copy { path, .. } = change
                && self.holds(&at).await?
            {
                self.known().folders.clear();
                return Err(refused_here(&format!(
                    "putting mail into {path}, which Microsoft Graph has no folder for now"
                )));
            }
            return Ok(Some(Did::Changed(remote.clone())));
        };
        let from = remote.clone();
        let to = match change {
            Change::Patch(_) | Change::Destroy | Change::Report(_) => None,
            Change::Move { path, .. } | Change::Copy { path, .. } => {
                named(&said(answered).await, path)
            }
        };
        Ok(Some(match (change, to) {
            (Change::Move { .. }, Some(to)) => Did::Moved { from, to },
            (Change::Copy { .. }, Some(to)) => Did::Copied { from, to },
            // Moved, and no word of where to: the old address is no longer its own.
            (Change::Move { path, .. }, None) => Did::Lost {
                from,
                into: Some(path.clone()),
            },
            // The next delta of its folder finds a copy no answer named.
            _ => Did::Changed(from),
        }))
    }

    /// Whether there is still a message at `at`.
    async fn holds(&self, at: &str) -> Result<bool, Error> {
        let url = format!("{at}?$select=id");
        let answered = self.client.ask(Asked::Mail, Method::GET, &url, None).await;
        Ok(unless_gone(answered)?.is_some())
    }

    /// Refuse to delete `remotes` when any of them is outside the account's Trash or Spam, so no
    /// request is made for any of them.
    fn destroyable(&self, remotes: &[RemoteRef]) -> Result<(), Error> {
        let known = self.known();
        for remote in remotes {
            let RemoteRef::Graph { mailbox, .. } = remote else {
                return Err(refused_here("deleting an address that is not Graph's"));
            };
            if !matches!(
                known.caps.folders.role(mailbox),
                Some(MailboxRole::Trash | MailboxRole::Spam)
            ) {
                return Err(refused_here(&format!(
                    "deleting forever outside Deleted Items and Junk Email: {mailbox} is \
                     neither, so nothing was deleted"
                )));
            }
        }
        Ok(())
    }

    /// Where this client keeps `role`'s mail, for a move to Graph's own folder for it.
    pub(super) fn path_for(&self, role: MailboxRole) -> String {
        match self.known().caps.folders.path(role) {
            Some(path) => path.to_owned(),
            None if role == MailboxRole::Inbox => INBOX.to_owned(),
            None => well_known(role).to_owned(),
        }
    }

    /// Upload `raw` as a draft. Graph creates a message from MIME only as a draft, in Drafts, so
    /// that is the one place an upload can go.
    async fn upload(&self, folder: &str, raw: &[u8]) -> Result<Did, Error> {
        let drafts = self.path_for(MailboxRole::Drafts);
        if folder != drafts && folder != well_known(MailboxRole::Drafts) {
            return Err(refused_here(
                "uploading into a folder other than Drafts; Microsoft Graph creates a message \
                 from MIME only as a draft",
            ));
        }
        let body = base64::engine::general_purpose::STANDARD.encode(raw);
        let url = self.client.url("messages");
        let made = self
            .client
            .send(Asked::Mail, |http| {
                http.post(&url)
                    .header(header::CONTENT_TYPE, "text/plain")
                    .body(body.clone())
            })
            .await?;
        Ok(Did::Kept(named(&said(made).await, &drafts)))
    }

    /// Create or rename a folder. Deleting one is refused: Graph moves a deleted folder, and
    /// everything in it, to Deleted Items, which is further than this client goes.
    async fn folder_work(&self, work: FolderWork) -> Result<(), Error> {
        let (method, url, name) = match &work {
            FolderWork::Create { path } => {
                let (parent, name) = split_path(path);
                let url = match parent {
                    Some(parent) => {
                        let parent = self.folder_id(parent).await?;
                        format!("mailFolders/{}/childFolders", segment(&parent))
                    }
                    None => "mailFolders".to_owned(),
                };
                (Method::POST, url, name)
            }
            FolderWork::Rename { from, to } => {
                let (old_parent, _) = split_path(from);
                let (new_parent, name) = split_path(to);
                if old_parent != new_parent {
                    return Err(refused_here(
                        "moving a folder under another one; rename it where it is",
                    ));
                }
                let id = self.folder_id(from).await?;
                (Method::PATCH, format!("mailFolders/{}", segment(&id)), name)
            }
            FolderWork::Delete { path, .. } => {
                return Err(refused_here(&format!(
                    "deleting {path}; delete it in Outlook, where it goes to Deleted Items"
                )));
            }
            // Graph has no subscriptions: every folder is listed, and following one is this
            // client's own choice.
            FolderWork::Subscribe { .. } => return Ok(()),
        };
        let body = json!({ "displayName": name });
        let answered = self
            .client
            .ask(Asked::Mail, method, &self.client.url(&url), Some(&body))
            .await;
        // Nothing there is the folder, or the one it was to be made under, gone since it was
        // listed: nothing was made or renamed.
        let done = unless_gone(answered)?;
        self.known().folders.clear();
        match done {
            Some(_) => Ok(()),
            None => Err(refused_here(&format!(
                "changing the folder {name}: Microsoft Graph has no such folder now"
            ))),
        }
    }

    async fn done(&self, action: Action, cancel: &CancellationToken) -> Result<Got<Did>, Error> {
        let (remotes, change) = match action {
            Action::Flags {
                remotes,
                read,
                star,
            } => {
                let mut patch = json!({});
                if let Some(read) = read {
                    patch["isRead"] = json!(read == ReadState::Read);
                }
                if let Some(star) = star {
                    let status = match star {
                        Star::Starred => "flagged",
                        Star::Unstarred => "notFlagged",
                    };
                    patch["flag"] = json!({ "flagStatus": status });
                }
                (remotes, Change::Patch(patch))
            }
            // Graph's flag has no colour. Outlook's categories have colours, but a category is
            // a named label on the mailbox's own list, not a flag's colour, so the colour stays
            // here and the server is told the message is flagged.
            Action::Hue { remotes, .. } => {
                let patch = json!({ "flag": { "flagStatus": "flagged" } });
                (remotes, Change::Patch(patch))
            }
            Action::Role { remotes, role } => {
                let (id, path) = (well_known(role).to_owned(), self.path_for(role));
                (remotes, Change::Move { id, path })
            }
            Action::File { remotes, folder } => {
                let id = self.folder_id(&folder).await?;
                (remotes, Change::Move { id, path: folder })
            }
            Action::Copy { remotes, folder } => {
                let id = self.folder_id(&folder).await?;
                (remotes, Change::Copy { id, path: folder })
            }
            Action::Destroy { remotes } => {
                self.destroyable(&remotes)?;
                (remotes, Change::Destroy)
            }
            Action::Expunge { .. } => {
                return Err(refused_here(
                    "deleting mail for good, which this client doesn’t do through Microsoft Graph",
                ));
            }
            Action::Append { folder, raw, .. } => {
                let kept = self.upload(&folder, &raw).await?;
                return Ok(Got {
                    got: vec![kept],
                    end: Ok(()),
                });
            }
            Action::Folder(work) => {
                self.folder_work(work).await?;
                return Ok(Got::nothing());
            }
            Action::Keyword {
                remotes,
                keyword: Keyword::Phishing,
                membership,
            } => {
                let action = match membership {
                    Membership::In => "phish",
                    Membership::Out => "notJunk",
                };
                (remotes, Change::Report(action))
            }
            // Labels and the other keywords stay here; see `super`.
            Action::Labels { .. } | Action::Keyword { .. } => return Ok(Got::nothing()),
            // Queued for a protocol that found copies by `Message-ID`, which this one does not:
            // each copy here is removed by its address ([`super::drafts`]).
            Action::DropDraft { .. } => return Ok(Got::nothing()),
        };
        Ok(self.each(&remotes, &change, cancel).await)
    }
}

impl Remote for Graph {
    fn drafts(&self) -> Option<&dyn Drafts> {
        Some(self)
    }

    fn carry_out<'a>(
        &'a self,
        action: Action,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Got<Did>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Got::none(Error::Cancelled);
            }
            self.done(action, cancel).await.unwrap_or_else(Got::none)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{caps, graph, requests};
    use super::*;
    use mail_domain::{AccountCaps, FolderRoles, Retry, Retryable};

    /// The account's folders as a listing would have found them, with Graph's display names.
    fn listed_caps() -> AccountCaps {
        AccountCaps {
            folders: FolderRoles(vec![
                ("INBOX".to_owned(), MailboxRole::Inbox),
                ("Archive".to_owned(), MailboxRole::Archive),
                ("Deleted Items".to_owned(), MailboxRole::Trash),
                ("Junk Email".to_owned(), MailboxRole::Spam),
            ]),
            ..caps()
        }
    }

    fn at(mailbox: &str, id: &str) -> RemoteRef {
        RemoteRef::Graph {
            mailbox: mailbox.to_owned(),
            id: id.to_owned(),
        }
    }

    async fn run(server: &Graph, action: Action) -> Got<Did> {
        server.carry_out(action, &CancellationToken::new()).await
    }

    /// A report is Graph's own call and moves nothing, as the move is queued as itself; a cloud
    /// without the action is not a failure, which would undo the report here.
    #[tokio::test]
    async fn a_report_is_told_to_microsoft_and_a_cloud_without_the_action_is_no_failure() {
        let (server, asked) = graph(listed_caps(), |line| match line {
            "POST /v1.0/me/messages/old/reportMessage" => ("400 Bad Request", "{}".to_owned()),
            _ => ("200 OK", "{}".to_owned()),
        })
        .await;
        let report = Action::Keyword {
            remotes: vec![at("INBOX", "G1"), at("INBOX", "old")],
            keyword: Keyword::Phishing,
            membership: Membership::In,
        };
        run(&server, report).await.end.unwrap();
        assert_eq!(
            requests(&asked),
            [
                "POST /v1.0/me/messages/G1/reportMessage",
                "POST /v1.0/me/messages/old/reportMessage",
            ]
        );
        for (_, request) in asked.lock().unwrap().iter() {
            assert!(request.contains(r#""ReportAction":"phish""#), "{request}");
            assert!(
                request.contains(r#""IsMessageMoveRequested":false"#),
                "{request}"
            );
        }
    }

    #[tokio::test]
    async fn expunging_in_general_is_refused() {
        let (server, asked) = graph(listed_caps(), |_| ("204 No Content", String::new())).await;
        let remotes = vec![at("INBOX", "G1")];
        let e = run(&server, Action::Expunge { remotes }).await.end;
        let e = e.expect_err("refused");
        assert!(matches!(e.retry(), Retry::Fatal), "{e}");
        assert!(requests(&asked).is_empty(), "nothing was asked at all");
    }

    /// `permanentDelete`, not `DELETE`: the latter is a soft delete into Deleted Items or
    /// Recoverable Items, and a message "deleted forever" from Junk Email would come back.
    #[tokio::test]
    async fn deleting_forever_is_a_permanent_delete_of_each_message() {
        let (server, asked) = graph(listed_caps(), |line| match line {
            "POST /v1.0/me/messages/gone/permanentDelete" => ("404 Not Found", "{}".to_owned()),
            _ => ("204 No Content", String::new()),
        })
        .await;
        // The last already gone there: what was asked for.
        let remotes = vec![
            at("Deleted Items", "AAMk-1"),
            at("Junk Email", "AAMk-2"),
            at("Deleted Items", "gone"),
        ];
        let destroy = Action::Destroy {
            remotes: remotes.clone(),
        };
        let Got { got, end } = run(&server, destroy).await;
        end.unwrap();
        let changed: Vec<Did> = remotes.into_iter().map(Did::Changed).collect();
        assert_eq!(got, changed);
        assert_eq!(
            requests(&asked),
            [
                "POST /v1.0/me/messages/AAMk-1/permanentDelete",
                "POST /v1.0/me/messages/AAMk-2/permanentDelete",
                "POST /v1.0/me/messages/gone/permanentDelete",
            ]
        );
        for (_, request) in asked.lock().unwrap().iter() {
            let request = request.to_ascii_lowercase();
            assert!(request.contains("content-length: 0\r\n"), "{request}");
            assert!(request.contains("authorization: bearer token-1"));
        }
    }

    /// A move whose answer cannot be read is not at its old address, and one into a folder that
    /// is gone did not happen.
    #[tokio::test]
    async fn a_move_is_done_only_where_the_server_says_it_was() {
        let (server, _) = graph(listed_caps(), |line| match line {
            "POST /v1.0/me/messages/G1/move" => ("201 Created", "not json".to_owned()),
            "POST /v1.0/me/messages/G2/move" => ("404 Not Found", "{}".to_owned()),
            "POST /v1.0/me/messages/gone/move" => ("404 Not Found", "{}".to_owned()),
            "GET /v1.0/me/messages/G2?$select=id" => ("200 OK", r#"{"id":"G2"}"#.to_owned()),
            _ => ("404 Not Found", "{}".to_owned()),
        })
        .await;
        let archive = |id: &str| Action::Role {
            remotes: vec![at("INBOX", id)],
            role: MailboxRole::Archive,
        };
        let Got { got, end } = run(&server, archive("G1")).await;
        end.unwrap();
        assert_eq!(
            got,
            [Did::Lost {
                from: at("INBOX", "G1"),
                into: Some("Archive".to_owned()),
            }]
        );
        let Got { got, end } = run(&server, archive("G2")).await;
        assert!(got.is_empty() && matches!(end.expect_err("refused").retry(), Retry::Fatal));
        let Got { got, end } = run(&server, archive("gone")).await;
        end.unwrap();
        assert_eq!(got, [Did::Changed(at("INBOX", "gone"))]);
    }

    #[tokio::test]
    async fn a_folder_that_is_not_there_is_not_made_or_renamed() {
        let (server, _) = graph(listed_caps(), |_| ("404 Not Found", "{}".to_owned())).await;
        let create = Action::Folder(FolderWork::Create {
            path: "Receipts".to_owned(),
        });
        let end = run(&server, create).await.end;
        assert!(matches!(end.expect_err("refused").retry(), Retry::Fatal));
    }

    /// One message outside them refuses the lot, before any request.
    #[tokio::test]
    async fn nothing_outside_deleted_items_and_junk_is_deleted_forever() {
        let (server, asked) = graph(listed_caps(), |_| ("204 No Content", String::new())).await;
        let remotes = vec![at("Deleted Items", "AAMk-1"), at("INBOX", "AAMk-2")];
        let e = run(&server, Action::Destroy { remotes }).await.end;
        let e = e.expect_err("refused");
        assert!(matches!(e.retry(), Retry::Fatal), "{e}");
        assert!(requests(&asked).is_empty(), "nothing was asked at all");
    }
}
