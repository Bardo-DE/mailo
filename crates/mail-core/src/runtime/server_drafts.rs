//! A draft's copy in the server's Drafts mailbox: which accounts keep one, what goes in it, and
//! what is queued to make it.
//!
//! Apple Mail and Thunderbird keep the draft being written in Drafts on the server, replace it as
//! it changes and remove it once it is sent or thrown away, so a reply started on one device can
//! be finished on another. The draft held here stays the document; a link ties it to each copy,
//! and copies written elsewhere are brought in ([`crate::runtime::drafts`]).

use crate::runtime::Logged;
use crate::runtime::RuntimeError;
use jiff::Timestamp;
use mail_domain::{
    AccountCaps, ArchiveMeans, ChangeId, Draft, DraftId, Incoming, MailboxRef, MoveExt, Patch,
    RemoteIntent, SendState,
};
use mail_store::{Reads, Write};

/// Draft syncing built against fakes, which waits for a look at a real account before it is
/// switched on: Gmail's over IMAP, and Microsoft Graph's. [`Untried::Off`] everywhere but in a
/// test that turns it on for one engine.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Untried {
    #[default]
    Off,
    AwaitingARealAccount,
}

/// The Drafts folder an account on `incoming`, with these capabilities, keeps copies of its
/// drafts in: `None` when it keeps none.
///
/// The one rule of whether a draft is on the server at all, which keeping, removing and bringing
/// in all ask. It takes a protocol whose server keeps what a client uploads
/// ([`mail_domain::Caps::server_drafts`]: IMAP and JMAP, not POP3 or local folders) and a Drafts
/// folder the server named: a guessed path is how a copy is lost.
///
/// Two more only as `untried` allows. Graph, which changes a draft in place. And Gmail over IMAP
/// (an archive that drops the inbox label), where an `EXPUNGE` in `[Gmail]/Drafts` may only take
/// the Drafts label off an old copy and leave it in All Mail, so a copy is moved to Trash and
/// destroyed there, which takes `MOVE`. A JMAP server that names no archive has the same
/// capabilities as Gmail, and keeps drafts.
pub fn folder(incoming: &Incoming, caps: &AccountCaps, untried: Untried) -> Option<String> {
    let tried = untried == Untried::AwaitingARealAccount;
    let kept = match incoming {
        Incoming::Graph => tried,
        Incoming::Imap(_) if matches!(caps.archive, ArchiveMeans::DropInbox) => {
            tried && caps.move_ext == MoveExt::Supported
        }
        _ => incoming.caps().server_drafts,
    };
    if !kept {
        return None;
    }
    caps.folders
        .path(mail_domain::MailboxRole::Drafts)
        .map(str::to_owned)
}

/// Whether `draft` is to be signed or encrypted when it is sent, which no copy of it on a server
/// is: another device would send it in the clear.
pub fn protected(draft: &Draft) -> bool {
    draft.openpgp.is_some() || draft.smime.is_some()
}

/// The `Message-ID` every copy of `draft` carries, without angle brackets; `None` when the
/// identity it is written from is gone, and with it the domain the id was made with.
pub async fn message_id(
    reads: &mut impl Reads,
    draft: &Draft,
) -> Result<Option<String>, RuntimeError> {
    Ok(mail_store::account::identity(reads, draft.identity)
        .await?
        .map(|identity| mail_domain::mime::draft_message_id(draft, &identity)))
}

/// The bytes of the copy of `draft` for the server's Drafts mailbox, carrying `message_id`, made
/// from the draft as it stands now: when an upload runs, not when it was queued, so the outbox
/// holds no bytes for it and an upload that waited sends the latest.
///
/// `None` when there is nothing to put there any more: the draft is gone, or on its way out
/// (its copy goes when it is sent), or now asks to be signed or encrypted ([`protected`]), or
/// its identity is gone.
pub async fn copy(
    reads: &mut impl Reads,
    draft: DraftId,
    message_id: &str,
) -> Result<Option<Vec<u8>>, RuntimeError> {
    let Some(draft) = crate::read::draft(reads, draft).await? else {
        return Ok(None);
    };
    if draft.state != SendState::Editing || protected(&draft) {
        return Ok(None);
    }
    let Some(identity) = mail_store::account::identity(reads, draft.identity).await? else {
        return Ok(None);
    };
    // The messages it answers and forwards, for its headers; a copy without them is still a copy.
    let parent = match draft.in_reply_to {
        Some(id) => crate::read::message(reads, id)
            .await
            .or_log("the message a draft answers could not be read")
            .flatten(),
        None => None,
    };
    let forwarded = match draft.forward_of {
        Some(id) => crate::read::message(reads, id)
            .await
            .or_log("the message a draft forwards could not be read")
            .flatten(),
        None => None,
    };
    let mut parts = Vec::with_capacity(draft.attachments.len());
    for attachment in &draft.attachments {
        let blob = attachment.blob;
        parts.push((blob, crate::read::blob(reads, &blob).await?));
    }
    Ok(Some(mail_domain::mime::draft_copy(
        &draft,
        &identity,
        message_id,
        parent.as_ref(),
        forwarded.as_ref(),
        &parts,
    )?))
}

/// Queue the replacement of `draft`'s copy in the Drafts mailbox at `mailbox` with one made from
/// it when the upload runs ([`copy`]). An upload of it still waiting goes ([`crate::write::enqueue`]).
pub async fn queue_keep(
    write: &mut Write,
    draft: &Draft,
    mailbox: MailboxRef,
    now: Timestamp,
) -> Result<bool, RuntimeError> {
    let Some(message_id) = message_id(write, draft).await? else {
        return Ok(false);
    };
    queue(
        write,
        draft,
        RemoteIntent::KeepDraft {
            draft: draft.id,
            mailbox,
            message_id,
        },
        now,
    )
    .await
}

async fn queue(
    write: &mut Write,
    draft: &Draft,
    intent: RemoteIntent,
    now: Timestamp,
) -> Result<bool, RuntimeError> {
    let queued = crate::write::enqueue(
        write,
        &draft.account,
        intent,
        // Nothing to undo: the copy changes nothing here, before or after it is made.
        &Patch {
            id: ChangeId::generate(),
            changes: Vec::new(),
        },
        None,
        now,
    )
    .await?;
    Ok(queued.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::{
        Condstore, ConnectionBudget, Endpoint, ExpungeMeans, FolderRoles, MailboxRole,
        ServerLabels, ServerThreads, Supported, Tls, WatchMode,
    };

    fn caps(archive: ArchiveMeans) -> AccountCaps {
        AccountCaps {
            labels: ServerLabels::LocalOnly,
            threads: ServerThreads::Jwz,
            watch: WatchMode::Idle,
            archive,
            folders: FolderRoles(vec![("Drafts".to_owned(), MailboxRole::Drafts)]),
            condstore: Condstore::Absent,
            move_ext: MoveExt::Absent,
            expunge: ExpungeMeans::Forbidden,
            top: Supported::Absent,
            pipelining: Supported::Absent,
            connections: ConnectionBudget::default(),
            observed_at: jiff::Timestamp::from_second(1_790_000_000).unwrap(),
        }
    }

    fn imap() -> Incoming {
        Incoming::Imap(Endpoint {
            host: "imap.example.test".to_owned(),
            port: 993,
            tls: Tls::Implicit,
        })
    }

    /// Whether a draft is kept on the server at all, for every protocol and every archive.
    #[test]
    fn a_draft_is_kept_where_the_server_keeps_copies_and_named_a_drafts_folder() {
        let kept = Some("Drafts".to_owned());
        let plain = caps(ArchiveMeans::MoveToFolder("Archive".to_owned()));
        let gmail = AccountCaps {
            move_ext: MoveExt::Supported,
            ..caps(ArchiveMeans::DropInbox)
        };
        let off = Untried::Off;
        let on = Untried::AwaitingARealAccount;
        assert_eq!(folder(&imap(), &plain, off), kept);
        // Gmail and Graph wait for a real account.
        assert_eq!(folder(&imap(), &gmail, off), None);
        assert_eq!(folder(&imap(), &gmail, on), kept);
        assert_eq!(folder(&Incoming::Graph, &plain, off), None);
        assert_eq!(folder(&Incoming::Graph, &plain, on), kept);
        // Without MOVE, Gmail has nowhere to put an old copy.
        let no_move = caps(ArchiveMeans::DropInbox);
        assert_eq!(folder(&imap(), &no_move, on), None);
        // A local account has no server to keep anything.
        assert_eq!(folder(&Incoming::Local, &plain, on), None);
        // No folder named, nothing to keep a copy in: a guessed path is how a copy is lost.
        let nameless = AccountCaps {
            folders: FolderRoles::default(),
            ..plain
        };
        assert_eq!(folder(&imap(), &nameless, on), None);
    }
}
