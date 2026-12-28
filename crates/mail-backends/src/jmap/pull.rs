//! Reading a JMAP account: `Mailbox/get`, `Email/changes`, `Email/query` and `Email/get`.

use super::{Client, Jmap, at, email_ids};
use crate::{Answer, Bytes, Depth, Error, Got, Listing, Message, Next, Page, Pull, Seen, Start};
use jiff::Timestamp;
use mail_domain::{
    AccountCaps, ArchiveMeans, Condstore, ConnectionBudget, ExpungeMeans, JmapEmailId,
    JmapMailboxId, MailboxRole, MoveExt, RemoteRef, ServerLabels, ServerThreads, Supported,
    SyncCursor, WatchMode,
};
use mail_proto::jmap::{
    self, CORE, Changes, EmailSummary, Filing, Ids, Limits, MAIL, Mailboxes, MethodError, More,
    QueryPage,
};
use mail_proto::{ProtoError, Refusal, SizeLimit};
use serde_json::json;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Most changes asked for in one call. The server may cap it lower.
const CHANGES_PER_CALL: u64 = 256;
/// Ids asked for per page of a full listing. The server may return fewer.
const PAGE: u64 = 1024;
/// How many times a listing starts over because its results changed between two pages.
const RESTARTS: u32 = 3;

/// Where a listing has got to, carried between its pages.
#[derive(Debug)]
struct Walk {
    position: u64,
    /// The email state as of just before the first page of the first try.
    state: String,
    /// `queryState` of the pages of this try, none before its first.
    query: Option<String>,
    restarts: u32,
}

impl Walk {
    /// As [`Next::Onward`] carries it.
    fn note(&self) -> String {
        json!([self.position, self.state, self.query, self.restarts]).to_string()
    }

    fn noted(note: &str) -> Result<Self, Error> {
        let (position, state, query, restarts) = serde_json::from_str(note)
            .map_err(|e| ProtoError::Malformed(format!("not a page: {note:?}: {e}")))?;
        Ok(Self {
            position,
            state,
            query,
            restarts,
        })
    }
}

/// What the server says of `email`, or `None` when it is in no mailbox this client follows.
fn seen(email: &EmailSummary, mailboxes: &Mailboxes) -> Option<Seen> {
    match jmap::filing(&email.mailbox_ids, mailboxes) {
        // Only in Drafts or Junk now.
        Filing::Unfollowed => None,
        Filing::Filed { role, labels } => Some(Seen {
            remote: at(&email.id),
            read: email.read(),
            star: email.star(),
            hue: Some(email.hue()),
            marks: email.reply_marks().to_vec(),
            labels: Some(labels),
            role: Some(role),
            thread: None,
        }),
    }
}

/// What the server supports, from the session and the mailbox list.
fn caps(client: &Client, mailboxes: &Mailboxes, now: Timestamp) -> AccountCaps {
    let roles = mailboxes.roles();
    AccountCaps {
        labels: ServerLabels::Supported,
        threads: ServerThreads::Jwz,
        watch: match client.session.event_source_url {
            Some(_) => WatchMode::Idle,
            None => WatchMode::Poll {
                every: Duration::from_secs(300),
            },
        },
        // Where there is no Archive mailbox, archiving is leaving the inbox, until the first
        // mail archived makes one.
        archive: match roles.path(MailboxRole::Archive) {
            Some(path) => ArchiveMeans::MoveToFolder(path.to_owned()),
            None => ArchiveMeans::DropInbox,
        },
        folders: roles,
        condstore: Condstore::Absent,
        // Moving is a patch of `mailboxIds`: atomic, and never a copy and a delete.
        move_ext: MoveExt::Supported,
        // Nothing is destroyed but mail the user put in the Trash and emptied; see `remote`.
        expunge: ExpungeMeans::Forbidden,
        top: Supported::Absent,
        pipelining: Supported::Absent,
        connections: ConnectionBudget { max: 2 },
        observed_at: now,
    }
}

impl Jmap {
    /// The mailbox list, fetched again only when `Mailbox/changes` says it changed.
    pub(super) async fn current_mailboxes(&self, client: &Client) -> Result<Mailboxes, Error> {
        let account = &client.session.account;
        let mut held = self.mailboxes.lock().await;
        if let Some(cached) = &*held {
            let responses = client
                .call(
                    &[CORE, MAIL],
                    &[jmap::mailbox_changes(account, &cached.state, "m")],
                )
                .await?;
            // Any trouble asking is answered by listing them again, which is always right.
            if let Ok(args) = responses.answer("m", "Mailbox/changes")
                && Changes::<JmapMailboxId>::parse(args).is_ok_and(|c| c.is_empty())
            {
                return Ok(cached.clone());
            }
        }
        let responses = client
            .call(&[CORE, MAIL], &[jmap::mailbox_get(account, "m")])
            .await?;
        let mailboxes = Mailboxes::parse(responses.answer("m", "Mailbox/get")?)?;
        *held = Some(mailboxes.clone());
        Ok(mailboxes)
    }

    /// The mailbox list as last fetched, or fetched now if it never was.
    pub(super) async fn known_mailboxes(&self, client: &Client) -> Result<Mailboxes, Error> {
        let held = self.mailboxes.lock().await.clone();
        match held {
            Some(mailboxes) => Ok(mailboxes),
            None => self.current_mailboxes(client).await,
        }
    }

    async fn listed(&self, known: Option<&str>, now: Timestamp) -> Result<Option<Listing>, Error> {
        let client = self.session().await?;
        let mailboxes = self.current_mailboxes(&client).await?;
        if known == Some(mailboxes.state.as_str()) {
            return Ok(None);
        }
        Ok(Some(Listing {
            folders: Some(mailboxes.folders(self.account.clone())),
            caps: caps(&client, &mailboxes, now),
            send_limit: send_limit(&client.session.limits),
            version: Some(mailboxes.state),
        }))
    }

    async fn paged(&self, start: Start<'_>) -> Result<Page, Error> {
        let client = self.session().await?;
        let mailboxes = self.known_mailboxes(&client).await?;
        match start {
            Start::Beginning => self.list(&client, &mailboxes, None).await,
            Start::Onward(walk) => {
                let walk = Walk::noted(walk)?;
                self.list(&client, &mailboxes, Some(walk)).await
            }
            Start::Since(SyncCursor::Jmap { email_state, .. }) => {
                self.changes(&client, &mailboxes, email_state).await
            }
            // Another protocol's, from before the account was moved to JMAP: nothing to go on from.
            Start::Since(_) => Ok(Page::only(Next::Expired)),
        }
    }

    /// One `Email/changes`, and what the changed emails are now, in the same round trip
    /// (RFC 8620 §3.7).
    async fn changes(
        &self,
        client: &Client,
        mailboxes: &Mailboxes,
        since: &str,
    ) -> Result<Page, Error> {
        let account = &client.session.account;
        let calls = [
            jmap::email_changes(account, since, CHANGES_PER_CALL, "c"),
            jmap::email_get(
                account,
                Ids::ResultOf {
                    call: "c".to_owned(),
                    name: "Email/changes",
                    path: "/updated",
                },
                &["id", "mailboxIds", "keywords"],
                "u",
            ),
        ];
        let responses = client.call(&[CORE, MAIL], &calls).await?;
        let changes = match responses.answer("c", "Email/changes") {
            Err(MethodError::CannotCalculateChanges) => return Ok(Page::only(Next::Expired)),
            Err(e) => return Err(ProtoError::from(e).into()),
            Ok(args) => Changes::<JmapEmailId>::parse(args)?,
        };
        let cursor = SyncCursor::Jmap {
            email_state: changes.new_state,
            mailbox_state: mailboxes.state.clone(),
        };
        let mut page = Page::only(match changes.more {
            More::No => Next::End {
                cursor,
                holds: Some(self.total(client, mailboxes).await?),
            },
            More::Yes => Next::Since(cursor),
        });
        for email in EmailSummary::parse_list(responses.answer("u", "Email/get")?)? {
            match seen(&email, mailboxes) {
                // Filed and perhaps not held: moved out of Drafts, or beyond an earlier budget.
                Some(state) => {
                    page.named.push(at(&email.id).into());
                    page.seen.push(state);
                }
                None => page.gone.push(at(&email.id)),
            }
        }
        page.gone.extend(changes.destroyed.iter().map(at));
        page.named
            .extend(changes.created.iter().map(|id| at(id).into()));
        Ok(page)
    }

    /// How many followed emails the server holds.
    async fn total(&self, client: &Client, mailboxes: &Mailboxes) -> Result<u64, Error> {
        let account = &client.session.account;
        let responses = client
            .call(
                &[CORE, MAIL],
                &[jmap::total_query(account, &mailboxes.unfollowed(), "t")],
            )
            .await?;
        Ok(QueryPage::parse(responses.answer("t", "Email/query")?)?
            .total
            // a server that will not count is one to list, which a count of none leads to
            .unwrap_or(0))
    }

    /// One page of every followed email's id, newest first. The cursor it ends in is the state
    /// as of just before the first page: what changes after it is reported by the next changes,
    /// even if the listing saw it too.
    ///
    /// Pages are by position, so results that change between two of them may pass one over: the
    /// listing then starts again, from the same email state, a few times at most.
    async fn list(
        &self,
        client: &Client,
        mailboxes: &Mailboxes,
        walk: Option<Walk>,
    ) -> Result<Page, Error> {
        let account = &client.session.account;
        let mut calls = Vec::new();
        if walk.is_none() {
            calls.push(jmap::email_get(
                account,
                Ids::Listed(Vec::new()),
                &["id"],
                "s",
            ));
        }
        calls.push(jmap::email_query(
            account,
            &mailboxes.unfollowed(),
            walk.as_ref().map_or(0, |walk| walk.position),
            PAGE,
            "q",
        ));
        let responses = client.call(&[CORE, MAIL], &calls).await?;
        let mut walk = match walk {
            Some(walk) => walk,
            None => Walk {
                position: 0,
                state: jmap::state_of(responses.answer("s", "Email/get")?)?,
                query: None,
                restarts: 0,
            },
        };
        let page = QueryPage::parse(responses.answer("q", "Email/query")?)?;
        if walk
            .query
            .as_ref()
            .is_some_and(|then| *then != page.query_state)
        {
            if walk.restarts >= RESTARTS {
                return Err(ProtoError::Refused {
                    kind: Refusal::Transient,
                    text: "the mail kept changing while it was listed".to_owned(),
                }
                .into());
            }
            walk = Walk {
                position: 0,
                query: None,
                restarts: walk.restarts + 1,
                ..walk
            };
            return Ok(Page::only(Next::Onward(walk.note())));
        }
        let count = page.ids.len() as u64;
        let onward = page.position + count;
        let last = count == 0 || page.total.is_some_and(|total| onward >= total);
        Ok(Page {
            named: page.ids.iter().map(|id| at(id).into()).collect(),
            next: match last {
                false => Next::Onward(
                    Walk {
                        position: onward,
                        query: Some(page.query_state),
                        ..walk
                    }
                    .note(),
                ),
                true => Next::End {
                    cursor: SyncCursor::Jmap {
                        email_state: walk.state,
                        mailbox_state: mailboxes.state.clone(),
                    },
                    holds: None,
                },
            },
            seen: Vec::new(),
            came: Vec::new(),
            gone: Vec::new(),
        })
    }

    /// Fetch `wanted` into `got`, as many as each request may name.
    async fn fetched(
        &self,
        wanted: &[RemoteRef],
        depth: Depth,
        cancel: &CancellationToken,
        got: &mut Vec<Message>,
    ) -> Result<(), Error> {
        let client = self.session().await?;
        let mailboxes = self.known_mailboxes(&client).await?;
        let account = &client.session.account;
        for chunk in email_ids(wanted).chunks(client.session.limits.max_objects_in_get) {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            let call = match depth {
                Depth::State => jmap::email_get(
                    account,
                    Ids::Listed(chunk.to_vec()),
                    &["id", "mailboxIds", "keywords"],
                    "h",
                ),
                Depth::Headers { .. } => {
                    jmap::email_get(account, Ids::Listed(chunk.to_vec()), jmap::SUMMARY, "h")
                }
                Depth::Whole => jmap::blob_ids(account, chunk.to_vec(), "h"),
            };
            let responses = client.call(&[CORE, MAIL], &[call]).await?;
            for email in EmailSummary::parse_list(responses.answer("h", "Email/get")?)? {
                let state = match depth {
                    // Only its blob was asked for, so its filing is unsaid.
                    Depth::Whole => None,
                    _ => match seen(&email, &mailboxes) {
                        Some(state) => Some(state),
                        None => continue,
                    },
                };
                let bytes = match depth {
                    Depth::State => Bytes::None,
                    Depth::Headers { or_whole: false } if email.headers.is_empty() => continue,
                    Depth::Headers { .. } if !email.headers.is_empty() => {
                        Bytes::Headers(email.raw_headers())
                    }
                    // The whole message where the server gave no header block, which costs more
                    // and is always right.
                    Depth::Headers { .. } | Depth::Whole => {
                        if cancel.is_cancelled() {
                            return Err(Error::Cancelled);
                        }
                        Bytes::Whole(client.download(&email.blob_id).await?)
                    }
                };
                got.push(Message {
                    remote: at(&email.id),
                    bytes,
                    seen: state,
                    size: None,
                });
            }
        }
        Ok(())
    }
}

impl Pull for Jmap {
    fn folders<'a>(
        &'a self,
        known: Option<&'a str>,
        _: &'a CancellationToken,
        now: Timestamp,
    ) -> Answer<'a, Result<Option<Listing>, Error>> {
        Box::pin(async move { self.noted(self.listed(known, now).await).await })
    }

    /// The account is one mailbox here: JMAP reports changes across every mailbox at once.
    fn page<'a>(
        &'a self,
        _: &'a str,
        start: Start<'a>,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Page, Error>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            self.noted(self.paged(start).await).await
        })
    }

    fn fetch<'a>(
        &'a self,
        wanted: &'a [RemoteRef],
        depth: Depth,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Got<Message>> {
        Box::pin(async move {
            let mut got = Vec::new();
            let end = self.fetched(wanted, depth, cancel, &mut got).await;
            Got {
                got,
                end: self.noted(end).await,
            }
        })
    }
}

/// The largest message a JMAP server takes, in octets on the wire: the message is uploaded whole,
/// so no more than `maxSizeUpload`, and its attachments, base64 as they go, no more than
/// `maxSizeAttachmentsPerEmail`. No limit when the server states neither.
fn send_limit(limits: &Limits) -> SizeLimit {
    let upload = (limits.max_size_upload > 0).then_some(limits.max_size_upload);
    let attachments = (limits.max_size_attachments > 0)
        .then(|| mail_domain::mime::base64_len(limits.max_size_attachments));
    upload
        .into_iter()
        .chain(attachments)
        .min()
        .map_or(SizeLimit::Unlimited, SizeLimit::Limited)
}

#[cfg(test)]
mod tests {
    use super::send_limit;
    use mail_proto::SizeLimit;
    use mail_proto::jmap::Limits;

    #[test]
    fn the_send_limit_is_the_lower_of_what_the_session_states() {
        let limits = |upload, attachments| Limits {
            max_objects_in_get: 256,
            max_calls_in_request: 16,
            max_size_upload: upload,
            max_size_attachments: attachments,
        };
        let cases = [
            ("neither stated", limits(0, 0), SizeLimit::Unlimited),
            (
                "upload alone",
                limits(50_000_000, 0),
                SizeLimit::Limited(50_000_000),
            ),
            (
                "attachments alone, as they go in base64",
                limits(0, 57_000),
                SizeLimit::Limited(78_000),
            ),
            (
                "the upload is lower",
                limits(10_000, 57_000),
                SizeLimit::Limited(10_000),
            ),
            (
                "the attachments are lower",
                limits(1_000_000, 57),
                SizeLimit::Limited(78),
            ),
        ];
        for (case, limits, expected) in cases {
            assert_eq!(send_limit(&limits), expected, "{case}");
        }
    }
}
