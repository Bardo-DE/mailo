//! Changing an account over IMAP.
//!
//! A UID means something only in the mailbox it came from, and a command acts on the one mailbox
//! selected. A message is often at two addresses (Gmail's INBOX and Sent Mail; a copy in a
//! folder), and a conversation spans folders, so what is asked here is done a mailbox at a time.

use super::Imap;
use crate::backend::{Action, Answer, Did, Got, Remote};
use mail_domain::{BlobHash, DraftId, ProtoOp, RemoteRef};
use mail_proto::backend::imap::move_target;
use mail_proto::{Backend, Moved, ProtoOutcome};
use tokio_util::sync::CancellationToken;

impl<B: Backend + Send> Remote for Imap<B> {
    fn pieces(&self, action: Action) -> Vec<Action> {
        pieces(action)
    }

    fn carry_out<'a>(
        &'a self,
        action: Action,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Got<Did>> {
        Box::pin(async move {
            let caps = self.believed().await;
            let mut got = Vec::new();
            for piece in pieces(action) {
                let (op, upload) = self.asked(piece);
                let remotes = remotes_of(&op).to_vec();
                let into = move_target(&caps, &op);
                match self.run(op, upload, cancel).await {
                    Ok(outcome) => got.extend(did(outcome, remotes, into.as_deref())),
                    Err(e) => return Got { got, end: Err(e) },
                }
            }
            Got { got, end: Ok(()) }
        })
    }
}

impl<B: Backend + Send> Imap<B> {
    /// `action` as the session is asked it, and the bytes it uploads.
    fn asked(&self, action: Action) -> (ProtoOp, Option<Vec<u8>>) {
        let op = match action {
            Action::Flags {
                remotes,
                read,
                star,
            } => ProtoOp::SetFlags {
                remotes,
                read,
                star,
            },
            Action::Hue { remotes, hue } => ProtoOp::SetFlag { remotes, hue },
            Action::Keyword { remotes, keyword } => ProtoOp::AddKeyword { remotes, keyword },
            Action::Role { remotes, role } => ProtoOp::SetMailbox { remotes, role },
            Action::Labels {
                remotes,
                add,
                remove,
            } => ProtoOp::SetLabels {
                remotes,
                add,
                remove,
            },
            Action::File { remotes, folder } => ProtoOp::File { remotes, folder },
            Action::Copy { remotes, folder } => ProtoOp::Copy { remotes, folder },
            Action::Expunge { remotes } => ProtoOp::Expunge { remotes },
            Action::Destroy { remotes } => ProtoOp::Destroy { remotes },
            Action::Folder(work) => ProtoOp::Folder(work),
            Action::Append {
                folder,
                flags,
                date,
                raw,
            } => {
                let op = ProtoOp::Append {
                    mailbox: self.mailbox(&folder),
                    flags,
                    date,
                    raw: BlobHash::of(&raw),
                };
                return (op, Some(raw));
            }
            Action::Draft {
                folder,
                message_id,
                raw,
            } => {
                let mailbox = self.mailbox(&folder);
                // Not read: the copies are found by `message_id`.
                let draft = DraftId::generate();
                let op = match raw {
                    Some(_) => ProtoOp::KeepDraft {
                        draft,
                        mailbox,
                        message_id,
                    },
                    None => ProtoOp::DropDraft {
                        draft,
                        mailbox,
                        message_id,
                    },
                };
                return (op, raw);
            }
        };
        (op, None)
    }
}

/// `action` a mailbox at a time.
///
/// A copy is one message at a time: a copy made is not made again, so one that fails half way is
/// to be known for the messages it did not reach.
fn pieces(mut action: Action) -> Vec<Action> {
    let copying = matches!(action, Action::Copy { .. });
    let Some(remotes) = action.remotes_mut().map(std::mem::take) else {
        return vec![action];
    };
    let groups = if copying {
        remotes.into_iter().map(|remote| vec![remote]).collect()
    } else {
        by_mailbox(remotes)
    };
    groups
        .into_iter()
        .map(|group| {
            let mut piece = action.clone();
            if let Some(remotes) = piece.remotes_mut() {
                *remotes = group;
            }
            piece
        })
        .collect()
}

/// The addresses `op` acts on; none for one on no message.
fn remotes_of(op: &ProtoOp) -> &[RemoteRef] {
    match op {
        ProtoOp::SetFlags { remotes, .. }
        | ProtoOp::SetFlag { remotes, .. }
        | ProtoOp::SetMailbox { remotes, .. }
        | ProtoOp::SetLabels { remotes, .. }
        | ProtoOp::File { remotes, .. }
        | ProtoOp::Copy { remotes, .. }
        | ProtoOp::AddKeyword { remotes, .. }
        | ProtoOp::Expunge { remotes }
        | ProtoOp::Destroy { remotes } => remotes,
        _ => &[],
    }
}

/// `remotes` by the mailbox each is in, in the order each mailbox first appears.
fn by_mailbox(remotes: Vec<RemoteRef>) -> Vec<Vec<RemoteRef>> {
    let mut groups: Vec<(Option<String>, Vec<RemoteRef>)> = Vec::new();
    for remote in remotes {
        let mailbox = match &remote {
            RemoteRef::Imap { mailbox, .. } => Some(mailbox.clone()),
            _ => None,
        };
        match groups.iter_mut().find(|(at, _)| *at == mailbox) {
            Some((_, group)) => group.push(remote),
            None => groups.push((mailbox, vec![remote])),
        }
    }
    groups.into_iter().map(|(_, group)| group).collect()
}

/// What `outcome` says was done to `remotes`, which a move took into `into`.
fn did(outcome: ProtoOutcome, remotes: Vec<RemoteRef>, into: Option<&str>) -> Vec<Did> {
    match outcome {
        ProtoOutcome::Moved(moved) => moved
            .into_iter()
            .map(|Moved { from, to }| match to {
                Some(to) => Did::Moved { from, to },
                None => Did::Lost {
                    from,
                    into: into.map(str::to_owned),
                },
            })
            .collect(),
        ProtoOutcome::Copied(copied) => copied
            .into_iter()
            .map(|Moved { from, to }| match to {
                Some(to) => Did::Copied { from, to },
                // The next sync of the folder finds the copy, by identity.
                None => Did::Changed(from),
            })
            .collect(),
        ProtoOutcome::Appended { remote } => vec![Did::Kept(remote)],
        _ => remotes.into_iter().map(Did::Changed).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn imap(mailbox: &str, uid: u32) -> RemoteRef {
        RemoteRef::Imap {
            mailbox: mailbox.to_owned(),
            uidvalidity: 1,
            uid,
        }
    }

    #[test]
    fn messages_are_grouped_by_mailbox_in_the_order_each_first_appears() {
        let remotes = vec![imap("INBOX", 5), imap("Archive", 9), imap("INBOX", 6)];
        assert_eq!(
            by_mailbox(remotes),
            [
                vec![imap("INBOX", 5), imap("INBOX", 6)],
                vec![imap("Archive", 9)],
            ]
        );
        assert!(by_mailbox(Vec::new()).is_empty());
    }

    #[test]
    fn a_copy_is_made_a_message_at_a_time() {
        let copy = |remotes| Action::Copy {
            remotes,
            folder: "Done".to_owned(),
        };
        let both = pieces(copy(vec![imap("INBOX", 5), imap("INBOX", 6)]));
        assert_eq!(both.len(), 2, "{both:?}");
    }
}
