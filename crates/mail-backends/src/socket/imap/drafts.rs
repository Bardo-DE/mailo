//! The Drafts folder over IMAP. Each writing of a draft is a message of its own, so a copy has no
//! version: its address says which writing it is.
//!
//! On Gmail, where an `EXPUNGE` in Drafts may only take the Drafts label off a message and leave
//! it in All Mail, a copy is moved to Trash and destroyed there, and only one this client put up.
//! Without both `UIDPLUS` and `MOVE` nothing is done there at all. Neither has been seen on a
//! real account.

use super::Imap;
use super::read::unasked;
use crate::{Answer, Bytes, Depth, Described, DraftFolder, Drafts, Error, Pull as _, Put, Removed};
use mail_domain::{AccountCaps, ArchiveMeans, MailboxRole, MoveExt, RemoteRef};
use mail_logic::draft_copy::{Listed, Written};
use mail_proto::ProtoError;
use mail_proto::backend::{Ask, Told};
use tokio_util::sync::CancellationToken;

/// Gmail over IMAP: an archive that drops the inbox label.
fn labelled(caps: &AccountCaps) -> bool {
    matches!(caps.archive, ArchiveMeans::DropInbox)
}

/// Whether the walk stopped before sending anything that changes the server, for want of a
/// capability Gmail's drafts need.
fn not_offered(caps: &AccountCaps, error: &Error) -> bool {
    labelled(caps) && matches!(error, Error::Proto(ProtoError::Unsupported(_)))
}

/// The `Message-ID` in `header`, without angle brackets.
fn message_id(header: &[u8]) -> Option<String> {
    mail_domain::mime::parse(header)
        // Headers that cannot be read name no draft.
        .ok()
        .and_then(|parsed| parsed.rfc_message_id)
        .map(|id| id.as_str().to_owned())
}

impl Imap {
    async fn listed(
        &self,
        path: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<DraftFolder>, Error> {
        let op = Ask::ListDrafts {
            mailbox: self.mailbox(path),
        };
        let told = match self.run(op, cancel).await {
            Ok(told) => told,
            Err(e) if not_offered(&self.believed().await, &e) => return Ok(None),
            Err(e) => return Err(e),
        };
        let Told::Drafts {
            uidvalidity,
            listed,
        } = told
        else {
            return Err(unasked("a listing of drafts"));
        };
        Ok(Some(DraftFolder {
            uidvalidity: Some(uidvalidity),
            drafts: listed
                .into_iter()
                .map(|remote| Listed {
                    remote,
                    version: None,
                    message_id: None,
                })
                .collect(),
        }))
    }

    /// Gmail's removal: to Trash, then destroyed there, where the server said it landed.
    async fn trash_draft(
        &self,
        caps: &AccountCaps,
        remote: &RemoteRef,
        cancel: &CancellationToken,
    ) -> Result<Removed, Error> {
        let RemoteRef::Imap { mailbox, .. } = remote else {
            return Ok(Removed::Stays);
        };
        let Some(trash) = caps.folders.path(MailboxRole::Trash) else {
            return Ok(Removed::Stays);
        };
        if caps.move_ext != MoveExt::Supported {
            return Ok(Removed::Stays);
        }
        // Still a draft, at the same address under the same `UIDVALIDITY`.
        let Some(folder) = self.listed(mailbox, cancel).await? else {
            return Ok(Removed::Stays);
        };
        if !folder.drafts.iter().any(|draft| draft.remote == *remote) {
            return Ok(Removed::Gone);
        }
        let trashed = Ask::TrashDraft {
            remote: remote.clone(),
            trash: trash.to_owned(),
        };
        let Told::Moved { moved, .. } = self.run(trashed, cancel).await? else {
            return Err(unasked("a move of a draft"));
        };
        let trashed: Vec<RemoteRef> = moved.into_iter().filter_map(|moved| moved.to).collect();
        if !trashed.is_empty() {
            self.run(Ask::Destroy { remotes: trashed }, cancel).await?;
        }
        Ok(Removed::Gone)
    }
}

impl Drafts for Imap {
    fn list<'a>(
        &'a self,
        folder: &'a str,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Option<DraftFolder>, Error>> {
        Box::pin(self.listed(folder, cancel))
    }

    fn describe<'a>(
        &'a self,
        remotes: Vec<RemoteRef>,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Vec<Described>, Error>> {
        Box::pin(async move {
            match self.run(Ask::DescribeDrafts { remotes }, cancel).await? {
                Told::DraftHeaders(described) => Ok(described
                    .into_iter()
                    .map(|(remote, header)| (remote, message_id(&header)))
                    .collect()),
                _ => Err(unasked("the headers of drafts")),
            }
        })
    }

    fn read<'a>(
        &'a self,
        remote: &'a RemoteRef,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Option<Vec<u8>>, Error>> {
        Box::pin(async move {
            let got = self
                .fetch(std::slice::from_ref(remote), Depth::Whole, cancel)
                .await;
            got.end?;
            Ok(got.got.into_iter().find_map(|message| match message.bytes {
                Bytes::Whole(raw) if message.remote == *remote => Some(raw),
                _ => None,
            }))
        })
    }

    fn put<'a>(
        &'a self,
        folder: &'a str,
        message_id: &'a str,
        raw: Vec<u8>,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Put, Error>> {
        Box::pin(async move {
            let caps = self.believed().await;
            if labelled(&caps) && caps.move_ext != MoveExt::Supported {
                return Ok(Put::NotDone);
            }
            let op = Ask::KeepDraft {
                mailbox: self.mailbox(folder),
                message_id: message_id.to_owned(),
                raw,
            };
            match self.run(op, cancel).await {
                Ok(Told::Appended { remote }) => Ok(Put::Kept(remote.map(|remote| (remote, None)))),
                Ok(_) => Err(unasked("an upload of a draft")),
                Err(e) if not_offered(&caps, &e) => Ok(Put::NotDone),
                Err(e) => Err(e),
            }
        })
    }

    fn remove<'a>(
        &'a self,
        remote: &'a RemoteRef,
        _: Option<&'a str>,
        written: Written,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Removed, Error>> {
        Box::pin(async move {
            let caps = self.believed().await;
            if labelled(&caps) {
                return match written {
                    Written::Here => self.trash_draft(&caps, remote, cancel).await,
                    Written::Elsewhere => Ok(Removed::Stays),
                };
            }
            let op = Ask::RemoveDraft {
                remote: remote.clone(),
            };
            self.run(op, cancel).await?;
            Ok(Removed::Gone)
        })
    }
}
