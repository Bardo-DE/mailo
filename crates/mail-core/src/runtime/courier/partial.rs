//! An operation refused after the server had done part of it.
//!
//! A server is asked for some things a folder or a message at a time. When an early part is
//! carried out and a later one refused for good, undoing the whole entry would show the first
//! part's messages back where the server no longer has them. So only the messages the server did
//! not act on are put back ([`mail_store::outbox::Settle::InPart`]), and the person is told which
//! part went.
//!
//! A message some part acted on is left as it is, even if another of its addresses was in the
//! refused part: the server has the change for it somewhere, and on Gmail, where one message is
//! at two addresses, it has it for the message. The next sync says what the server holds either
//! way.

use crate::backend::Did;
use crate::runtime::RuntimeError;
use mail_domain::{MessageId, ProtoOp, RemoteRef};
use mail_store::{Reads, StoreError, remote};

/// Where each message the server acted on was.
pub(super) fn acted_on(did: &[Did]) -> impl Iterator<Item = &RemoteRef> {
    did.iter().filter_map(|did| match did {
        Did::Changed(at)
        | Did::Moved { from: at, .. }
        | Did::Lost { from: at, .. }
        | Did::Copied { from: at, .. } => Some(at),
        Did::Kept(_) => None,
    })
}

/// The addresses a queued operation on messages names; none for any other.
fn remotes(op: &ProtoOp) -> &[RemoteRef] {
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

/// The folder an address names itself, for saying so.
fn folder_of(remote: &RemoteRef) -> Option<&str> {
    match remote {
        RemoteRef::Imap { mailbox, .. } => Some(mailbox),
        _ => None,
    }
}

/// Whether two paths name one folder: exactly, or `INBOX` in any case (RFC 9051 §5.1).
fn same_folder(a: &str, b: &str) -> bool {
    a == b || (a.eq_ignore_ascii_case("INBOX") && b.eq_ignore_ascii_case("INBOX"))
}

/// Of `messages`, those already where a move into `target` puts them, by the addresses they
/// have now or by where a move filed them without saying where: a move given up is not to take
/// them out of it.
pub(super) async fn already_there(
    reads: &mut impl Reads,
    messages: &[MessageId],
    target: &str,
) -> Result<Vec<MessageId>, StoreError> {
    let addresses = remote::addresses_of_each(reads, messages).await?;
    let mut out = Vec::new();
    for message in messages {
        let at: Vec<&RemoteRef> = addresses
            .iter()
            .filter(|(of, _)| of == message)
            .map(|(_, remote)| remote)
            .collect();
        let there = if at.is_empty() {
            remote::unplaced::into(reads, *message)
                .await?
                .is_some_and(|folder| same_folder(&folder, target))
        } else {
            at.iter()
                .all(|at| folder_of(at).is_some_and(|folder| same_folder(folder, target)))
        };
        if there && !out.contains(message) {
            out.push(*message);
        }
    }
    Ok(out)
}

/// What the person is told of `op` refused after the server did part of it for `done` messages:
/// where it did it, where it refused it and why, and that only the rest was undone.
pub(super) fn said(op: &ProtoOp, did: &[Did], done: usize, why: &RuntimeError) -> String {
    let mut went: Vec<&str> = Vec::new();
    for folder in acted_on(did).filter_map(folder_of) {
        if !went.contains(&folder) {
            went.push(folder);
        }
    }
    let refused = remotes(op)
        .iter()
        .filter_map(folder_of)
        .find(|folder| !went.contains(folder));
    let went = if went.is_empty() {
        format!("for {done} of the messages")
    } else {
        format!("in {}", went.join(", "))
    };
    let refused = refused.map_or_else(|| "the rest".to_owned(), |folder| format!("it in {folder}"));
    format!(
        "Done only in part: the server did this {went}, and refused {refused} ({why}). \
         What it did is kept here, and the rest has been undone."
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::MailboxRole;

    fn imap(mailbox: &str, uid: u32) -> RemoteRef {
        RemoteRef::Imap {
            mailbox: mailbox.to_owned(),
            uidvalidity: 1,
            uid,
        }
    }

    #[test]
    fn what_is_said_names_where_it_went_and_where_it_was_refused() {
        let op = |remotes| ProtoOp::SetMailbox {
            remotes,
            role: MailboxRole::Archive,
        };
        let why = RuntimeError::Net(crate::net::NetError::Unsupported("no".to_owned()));
        let gone = Did::Lost {
            from: imap("INBOX", 1),
            into: Some("Archive".to_owned()),
        };
        let both = op(vec![imap("INBOX", 1), imap("Work", 3)]);
        let text = said(&both, &[gone], 1, &why);
        assert!(text.contains("did this in INBOX"), "{text}");
        assert!(text.contains("refused it in Work"), "{text}");

        let one = op(vec![imap("INBOX", 1), imap("INBOX", 2)]);
        let text = said(&one, &[Did::Changed(imap("INBOX", 1))], 1, &why);
        assert!(text.contains("refused the rest"), "{text}");
    }
}
