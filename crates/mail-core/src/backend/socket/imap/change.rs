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
    fn carry_out<'a>(
        &'a self,
        action: Action,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Got<Did>> {
        Box::pin(async move {
            match action {
                Action::Flags {
                    remotes,
                    read,
                    star,
                } => {
                    let op = |remotes| ProtoOp::SetFlags {
                        remotes,
                        read,
                        star,
                    };
                    self.each(by_mailbox(remotes), op, cancel).await
                }
                Action::Hue { remotes, hue } => {
                    let op = |remotes| ProtoOp::SetFlag { remotes, hue };
                    self.each(by_mailbox(remotes), op, cancel).await
                }
                Action::Keyword { remotes, keyword } => {
                    let op = |remotes| ProtoOp::AddKeyword { remotes, keyword };
                    self.each(by_mailbox(remotes), op, cancel).await
                }
                Action::Role { remotes, role } => {
                    let op = |remotes| ProtoOp::SetMailbox { remotes, role };
                    self.each(by_mailbox(remotes), op, cancel).await
                }
                Action::Labels {
                    remotes,
                    add,
                    remove,
                } => {
                    let op = |remotes| ProtoOp::SetLabels {
                        remotes,
                        add: add.clone(),
                        remove: remove.clone(),
                    };
                    self.each(by_mailbox(remotes), op, cancel).await
                }
                Action::File { remotes, folder } => {
                    let op = |remotes| ProtoOp::File {
                        remotes,
                        folder: folder.clone(),
                    };
                    self.each(by_mailbox(remotes), op, cancel).await
                }
                Action::Copy { remotes, folder } => {
                    let op = |remotes| ProtoOp::Copy {
                        remotes,
                        folder: folder.clone(),
                    };
                    // One at a time: a copy made is not made again, so one that fails half way
                    // is to be known for the messages it did not reach.
                    let each = remotes.into_iter().map(|remote| vec![remote]).collect();
                    self.each(each, op, cancel).await
                }
                Action::Expunge { remotes } => {
                    let op = |remotes| ProtoOp::Expunge { remotes };
                    self.each(by_mailbox(remotes), op, cancel).await
                }
                Action::Destroy { remotes } => {
                    let op = |remotes| ProtoOp::Destroy { remotes };
                    self.each(by_mailbox(remotes), op, cancel).await
                }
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
                    self.whole(op, Some(raw), cancel).await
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
                    self.whole(op, raw, cancel).await
                }
                Action::Folder(work) => self.whole(ProtoOp::Folder(work), None, cancel).await,
            }
        })
    }
}

impl<B: Backend + Send> Imap<B> {
    /// Do one thing that is on no message held here.
    async fn whole(
        &self,
        op: ProtoOp,
        upload: Option<Vec<u8>>,
        cancel: &CancellationToken,
    ) -> Got<Did> {
        match self.run(op, upload, cancel).await {
            Ok(ProtoOutcome::Appended { remote }) => Got {
                got: vec![Did::Kept(remote)],
                end: Ok(()),
            },
            Ok(_) => Got::nothing(),
            Err(e) => Got {
                got: Vec::new(),
                end: Err(e),
            },
        }
    }

    /// Do `op` for each group of messages in turn, until one fails.
    async fn each(
        &self,
        groups: Vec<Vec<RemoteRef>>,
        op: impl Fn(Vec<RemoteRef>) -> ProtoOp,
        cancel: &CancellationToken,
    ) -> Got<Did> {
        let caps = self.believed().await;
        let mut got = Vec::new();
        for remotes in groups {
            let op = op(remotes.clone());
            let into = move_target(&caps, &op);
            match self.run(op, None, cancel).await {
                Ok(outcome) => got.extend(did(outcome, remotes, into.as_deref())),
                Err(e) => return Got { got, end: Err(e) },
            }
        }
        Got { got, end: Ok(()) }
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
}
