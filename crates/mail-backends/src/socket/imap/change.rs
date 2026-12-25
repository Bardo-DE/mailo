//! Changing an account over IMAP.
//!
//! What is on messages is done a mailbox at a time ([`by_mailbox`]).

use super::{Imap, by_mailbox};
use crate::{Action, Answer, Did, Got, Remote};
use mail_domain::RemoteRef;
use mail_proto::backend::{Ask, Moved, Told};
use tokio_util::sync::CancellationToken;

impl Remote for Imap {
    fn pieces(&self, action: Action) -> Vec<Action> {
        pieces(action)
    }

    fn carry_out<'a>(
        &'a self,
        action: Action,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Got<Did>> {
        Box::pin(async move {
            let mut got = Vec::new();
            for piece in pieces(action) {
                let op = self.asked(piece);
                let remotes = remotes_of(&op).to_vec();
                match self.run(op, cancel).await {
                    Ok(outcome) => got.extend(did(outcome, remotes)),
                    Err(e) => return Got { got, end: Err(e) },
                }
            }
            Got { got, end: Ok(()) }
        })
    }
}

impl Imap {
    /// `action` as the session is asked it.
    fn asked(&self, action: Action) -> Ask {
        match action {
            Action::Flags {
                remotes,
                read,
                star,
            } => Ask::SetFlags {
                remotes,
                read,
                star,
            },
            Action::Hue { remotes, hue } => Ask::SetFlag { remotes, hue },
            Action::Keyword {
                remotes,
                keyword,
                membership,
            } => Ask::Keyword {
                remotes,
                keyword,
                membership,
            },
            Action::Role { remotes, role } => Ask::SetMailbox { remotes, role },
            Action::Labels {
                remotes,
                add,
                remove,
            } => Ask::SetLabels {
                remotes,
                add,
                remove,
            },
            Action::File { remotes, folder } => Ask::File { remotes, folder },
            Action::Copy { remotes, folder } => Ask::Copy { remotes, folder },
            Action::Expunge { remotes } => Ask::Expunge { remotes },
            Action::Destroy { remotes } => Ask::Destroy { remotes },
            Action::Folder(work) => Ask::Folder(work),
            Action::Append {
                folder,
                flags,
                date,
                raw,
            } => Ask::Append {
                mailbox: self.mailbox(&folder),
                flags,
                date,
                raw,
            },
            Action::Draft {
                folder,
                message_id,
                raw,
            } => {
                let mailbox = self.mailbox(&folder);
                match raw {
                    Some(raw) => Ask::KeepDraft {
                        mailbox,
                        message_id,
                        raw,
                    },
                    None => Ask::DropDraft {
                        mailbox,
                        message_id,
                    },
                }
            }
        }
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
fn remotes_of(op: &Ask) -> &[RemoteRef] {
    match op {
        Ask::SetFlags { remotes, .. }
        | Ask::SetFlag { remotes, .. }
        | Ask::SetMailbox { remotes, .. }
        | Ask::SetLabels { remotes, .. }
        | Ask::File { remotes, .. }
        | Ask::Copy { remotes, .. }
        | Ask::Keyword { remotes, .. }
        | Ask::Expunge { remotes }
        | Ask::Destroy { remotes } => remotes,
        _ => &[],
    }
}

/// What `outcome` says was done to `remotes`.
fn did(outcome: Told, remotes: Vec<RemoteRef>) -> Vec<Did> {
    match outcome {
        Told::Moved { moved, into } => moved
            .into_iter()
            .map(|Moved { from, to }| match to {
                Some(to) => Did::Moved { from, to },
                None => Did::Lost {
                    from,
                    into: Some(into.clone()),
                },
            })
            .collect(),
        Told::Copied(copied) => copied
            .into_iter()
            .map(|Moved { from, to }| match to {
                Some(to) => Did::Copied { from, to },
                // The next sync of the folder finds the copy, by identity.
                None => Did::Changed(from),
            })
            .collect(),
        Told::Appended { remote } => vec![Did::Kept(remote)],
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
