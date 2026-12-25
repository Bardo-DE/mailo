//! Addressing a queued operation at the moment it is sent.
//!
//! A queued operation names local messages, and the server addresses it is sent to are looked
//! up when it leaves rather than when it was queued. Looked up at queue time, a second move of a
//! message queued behind a first named the address the first moved it away from: `UID MOVE` of
//! a UID no longer in the mailbox is not an error (RFC 9051), so the second move answered OK,
//! settled, and was lost.

use mail_domain::{JMAP_ALL, MessageId, ProtoOp, RemoteIntent, RemoteRef};
use std::collections::{HashMap, HashSet};

/// Where one message is on the server now.
pub type Lookup<'a, E> = &'a dyn Fn(MessageId) -> Result<Place, E>;

/// Complete syncs of the folder a move put a message in that may miss it before an operation
/// waiting on it is given up ([`Dispatch::Lost`]).
///
/// One ought to be enough: a server answers `MOVE` only once the message is in its destination,
/// under a UID at or above the `UIDNEXT` the next `SELECT` reports, and the next sync of that
/// folder fetches every UID it does not hold. Three leaves room for a server whose front ends see
/// a mailbox a moment late, and for a sync that stopped short without saying so, while a message
/// deleted elsewhere is given up within a few minutes of the app running rather than never.
pub const SYNCS_TO_FIND: u32 = 3;

/// Passes of the account that did not sync that folder in full, after which the wait is given up
/// all the same.
///
/// These are not syncs that should have found it, and a folder that fails a pass or two is not a
/// reason to give up on it. But a folder this client does not sync at all — one the user does not
/// follow, or `Spam` — is never synced, and without this the wait would again be for good. A pass
/// is a minute to five while the app runs, so this is somewhere between twenty minutes and an hour
/// and a half of running, and no time at all while it does not.
pub const PASSES_TO_FIND: u32 = 20;

/// What a queued operation asks of the server at the moment it is sent.
///
/// Its messages' server addresses are looked up then, not when it was queued: an earlier
/// operation may have moved a message since, and the address it was queued with names where the
/// message was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dispatch {
    /// Send this: the queued operation, pointed at where its messages are now.
    Send(ProtoOp),
    /// Not yet. A message it names is held here at no server address — moved by a server that
    /// did not say where to — or an earlier queued operation on one of its messages is waiting.
    /// Left queued as it is, its attempts and its next attempt untouched, so the pass after the
    /// sync that finds the message sends it; it is not a failure and costs no backoff. Also the
    /// answer for an entry no longer queued, for which there is equally nothing to send.
    Wait,
    /// Nothing to send: every message it named has gone from this client. Settle it as
    /// confirmed, which drops it.
    Moot,
    /// Given up: a message it names has waited as [`Dispatch::Wait`] through the syncs that
    /// should have found it ([`SYNCS_TO_FIND`], [`PASSES_TO_FIND`]). Settle it as failed for
    /// good with this reason, in words for the user: its undo puts back what the server has, and
    /// the rest of the queue is no longer held behind it.
    Lost(String),
}

/// Where a message an operation names is, as the moment it is sent sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// No longer held by this client.
    Gone,
    /// Held, at these addresses. None means held at no address a sync is looking for.
    At(Vec<RemoteRef>),
    /// Held at no address: the server moved it without saying where, and a sync is to find it.
    Unplaced(Unplaced),
}

/// A message the server moved without saying where, and how long it has been looked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unplaced {
    /// The folder the move filed it into, where that was kept.
    pub mailbox: Option<String>,
    /// Complete syncs of that folder since, none of which found it.
    pub syncs: u32,
    /// Passes since that did not sync that folder in full.
    pub passes: u32,
}

impl Unplaced {
    /// Why an operation on this message is given up, or `None` while it is still worth waiting.
    pub fn given_up(&self) -> Option<String> {
        let told = "The server moved this message without saying where it put it";
        let undone = "so this change was not sent and has been undone here";
        match &self.mailbox {
            Some(folder) if self.syncs >= SYNCS_TO_FIND => Some(format!(
                "{told}, and {} syncs of {folder} since have not found it there, {undone}.",
                self.syncs
            )),
            Some(folder) if self.passes >= PASSES_TO_FIND => Some(format!(
                "{told}, into {folder}, and {folder} has not been synced in the {} passes \
                 since, {undone}.",
                self.passes
            )),
            None if self.passes >= PASSES_TO_FIND => Some(format!(
                "{told}, and {} passes since have not found it, {undone}.",
                self.passes
            )),
            _ => None,
        }
    }

    /// This row after one pass of its account that synced `synced` in full: a sync of its folder
    /// that did not find it, or a pass that did not look.
    pub fn after_pass(&mut self, synced: &[String]) {
        let looked = self
            .mailbox
            .as_deref()
            .is_some_and(|folder| synced.iter().any(|s| same_folder(s, folder)));
        if looked {
            self.syncs += 1;
        } else {
            self.passes += 1;
        }
    }
}

/// How the server answered a deletion forever, queued as one outbox entry: what becomes of the
/// addresses the store kept for it (migration 0025).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answered {
    /// Deleted, or deleted here only (POP3): the addresses stay counted as held until a sync no
    /// longer finds them, so the message is not fetched again meanwhile.
    Done,
    /// Refused: the addresses go, so the next sync finds the message where the server still has
    /// it and it comes back here as it is there.
    Refused,
}

/// Whether two paths name one folder: exactly, or `INBOX` in any case (RFC 9051 §5.1).
pub fn same_folder(a: &str, b: &str) -> bool {
    a == b || (a.eq_ignore_ascii_case("INBOX") && b.eq_ignore_ascii_case("INBOX"))
}

/// The messages an intent is about: none for one that names no message already held.
fn messages_of(intent: &RemoteIntent) -> &[MessageId] {
    match intent {
        RemoteIntent::SetFlags { messages, .. }
        | RemoteIntent::SetFlag { messages, .. }
        | RemoteIntent::SetMailbox { messages, .. }
        | RemoteIntent::SetLabels { messages, .. }
        | RemoteIntent::File { messages, .. }
        | RemoteIntent::Copy { messages, .. }
        | RemoteIntent::SetKeyword { messages, .. }
        | RemoteIntent::Destroy { messages } => messages,
        RemoteIntent::Send { .. }
        | RemoteIntent::Folder(_)
        | RemoteIntent::Append { .. }
        | RemoteIntent::KeepDraft { .. }
        | RemoteIntent::DropDraft { .. } => &[],
    }
}

/// The wire operation of an intent that addresses no message this client holds, as it is: a
/// submission, folder work, an upload, or a draft's copy on the server. `None` for one that
/// names messages, which only `remote_map` can address.
pub fn unaddressed(intent: &RemoteIntent) -> Option<ProtoOp> {
    Some(match intent {
        RemoteIntent::Send {
            draft,
            raw,
            mail_from,
            rcpt_to,
            delivery,
        } => ProtoOp::Submit {
            draft: *draft,
            raw: *raw,
            mail_from: mail_from.clone(),
            rcpt_to: rcpt_to.clone(),
            delivery: *delivery,
        },
        RemoteIntent::Folder(work) => ProtoOp::Folder(work.clone()),
        RemoteIntent::Append {
            mailbox,
            flags,
            date,
            raw,
        } => ProtoOp::Append {
            mailbox: mailbox.clone(),
            flags: flags.clone(),
            date: *date,
            raw: *raw,
        },
        RemoteIntent::KeepDraft {
            draft,
            mailbox,
            message_id,
        } => ProtoOp::KeepDraft {
            draft: *draft,
            mailbox: mailbox.clone(),
            message_id: message_id.clone(),
        },
        RemoteIntent::DropDraft {
            draft,
            mailbox,
            message_id,
        } => ProtoOp::DropDraft {
            draft: *draft,
            mailbox: mailbox.clone(),
            message_id: message_id.clone(),
        },
        RemoteIntent::SetFlags { .. }
        | RemoteIntent::SetMailbox { .. }
        | RemoteIntent::SetLabels { .. }
        | RemoteIntent::SetFlag { .. }
        | RemoteIntent::File { .. }
        | RemoteIntent::Copy { .. }
        | RemoteIntent::SetKeyword { .. }
        | RemoteIntent::Destroy { .. } => return None,
    })
}

/// The draft whose server copy an intent replaces or removes: what an upload of it still queued
/// is taken out of the outbox for, since the bytes it would put there are already stale.
pub fn draft_copy_of(intent: &RemoteIntent) -> Option<mail_domain::DraftId> {
    match intent {
        RemoteIntent::KeepDraft { draft, .. } | RemoteIntent::DropDraft { draft, .. } => {
            Some(*draft)
        }
        _ => None,
    }
}

/// The messages of `intent` the server holds, each once: what a queued entry keeps, to be
/// addressed again when it is sent. `on_server` says whether one has a server address now, or
/// is waiting for a sync to find where a move put it. A message that is neither is left out for
/// good, as it always was: it is mail the server has never held.
pub fn addressed<E>(
    intent: &RemoteIntent,
    on_server: &dyn Fn(MessageId) -> Result<bool, E>,
) -> Result<Vec<MessageId>, E> {
    let mut out: Vec<MessageId> = Vec::new();
    for message in messages_of(intent) {
        if !out.contains(message) && on_server(*message)? {
            out.push(*message);
        }
    }
    Ok(out)
}

/// `op` pointed at `remotes`, when it is an operation on messages; anything else as it is.
pub fn readdress(op: ProtoOp, remotes: Vec<RemoteRef>) -> ProtoOp {
    match op {
        ProtoOp::SetFlags { read, star, .. } => ProtoOp::SetFlags {
            remotes,
            read,
            star,
        },
        ProtoOp::SetFlag { hue, .. } => ProtoOp::SetFlag { remotes, hue },
        ProtoOp::SetMailbox { role, .. } => ProtoOp::SetMailbox { remotes, role },
        ProtoOp::SetLabels { add, remove, .. } => ProtoOp::SetLabels {
            remotes,
            add,
            remove,
        },
        ProtoOp::File { folder, .. } => ProtoOp::File { remotes, folder },
        ProtoOp::Copy { folder, .. } => ProtoOp::Copy { remotes, folder },
        ProtoOp::SetKeyword {
            keyword,
            membership,
            ..
        } => ProtoOp::SetKeyword {
            remotes,
            keyword,
            membership,
        },
        ProtoOp::Destroy { .. } => ProtoOp::Destroy { remotes },
        other => other,
    }
}

/// What one entry, about `messages`, asks of the server now, on its own account.
///
/// No messages means an operation that names none — a send, an upload, folder work, or a row
/// queued before the outbox kept its messages — and is sent as it was queued. A message no
/// longer held is left out; when that is every one, there is nothing to say. A held message
/// with no address makes the whole entry wait: sending it to the rest would settle it, and the
/// change would never reach the one that is waiting. Once the syncs that should have found that
/// message have not, the whole entry is given up, for the same reason ([`Unplaced::given_up`]).
pub fn own<E>(
    op: ProtoOp,
    messages: &[MessageId],
    addresses: Lookup<'_, E>,
) -> Result<Dispatch, E> {
    if messages.is_empty() {
        return Ok(Dispatch::Send(op));
    }
    let mut remotes: Vec<RemoteRef> = Vec::new();
    let mut held = false;
    let mut waits = false;
    for message in messages {
        match addresses(*message)? {
            Place::Gone => {}
            Place::Unplaced(unplaced) => match unplaced.given_up() {
                Some(why) => return Ok(Dispatch::Lost(why)),
                None => waits = true,
            },
            Place::At(found) if found.is_empty() => waits = true,
            Place::At(found) => {
                held = true;
                for remote in copied_from(&op, found) {
                    if !remotes.contains(&remote) {
                        remotes.push(remote);
                    }
                }
            }
        }
    }
    if waits {
        return Ok(Dispatch::Wait);
    }
    if !held {
        return Ok(Dispatch::Moot);
    }
    Ok(Dispatch::Send(readdress(op, remotes)))
}

/// The mailbox a server address is in.
fn mailbox_of(remote: &RemoteRef) -> &str {
    match remote {
        RemoteRef::Imap { mailbox, .. } | RemoteRef::Graph { mailbox, .. } => mailbox,
        RemoteRef::Pop { .. } => "INBOX",
        RemoteRef::Jmap { .. } => JMAP_ALL,
    }
}

/// The addresses of one message `op` is sent to: every one, except for a copy.
///
/// A copy names one address of each message, the first, since copying from each would put as
/// many copies in the folder as the message has places; and none of a message the folder holds
/// already, which needs no copy there.
fn copied_from(op: &ProtoOp, found: Vec<RemoteRef>) -> Vec<RemoteRef> {
    let ProtoOp::Copy { folder, .. } = op else {
        return found;
    };
    if found
        .iter()
        .any(|remote| same_folder(mailbox_of(remote), folder))
    {
        return Vec::new();
    }
    found.into_iter().take(1).collect()
}

/// What an entry asks of the server now, given the messages of every entry queued before it on
/// its account, in queue order.
///
/// As [`own`], and it also waits behind an earlier entry that waits and shares a message with it, however that
/// one came to wait: two operations on one message reach the server in the order they were
/// made, or the earlier one, sent later, undoes the later one. Only the messages of the entries
/// before it are read, never their operations. An entry naming a message that has been given up
/// waits for nothing: it is refused at its turn, whatever is ahead of it, and holds nothing back.
pub fn in_queue<E>(
    earlier: &[Vec<MessageId>],
    op: ProtoOp,
    messages: &[MessageId],
    addresses: Lookup<'_, E>,
) -> Result<Dispatch, E> {
    let known: HashMap<MessageId, Place> = earlier
        .iter()
        .flatten()
        .chain(messages)
        .copied()
        .collect::<HashSet<_>>()
        .into_iter()
        .map(|m| addresses(m).map(|found| (m, found)))
        .collect::<Result<_, _>>()?;
    let cached = |m: MessageId| Ok(known.get(&m).cloned().unwrap_or(Place::Gone));
    let waiting = |m: &MessageId| match known.get(m) {
        Some(Place::At(found)) => found.is_empty(),
        Some(Place::Unplaced(unplaced)) => unplaced.given_up().is_none(),
        Some(Place::Gone) | None => false,
    };
    let lost = |m: &MessageId| matches!(known.get(m), Some(Place::Unplaced(unplaced)) if unplaced.given_up().is_some());
    // It can never be sent, so waiting behind anything would only put off saying so.
    if messages.iter().any(lost) {
        return own(op, messages, &cached);
    }
    let mut blocked: HashSet<MessageId> = HashSet::new();
    for before in earlier {
        let waits = !before.iter().any(lost)
            && (before.iter().any(|m| blocked.contains(m)) || before.iter().any(waiting));
        if waits {
            blocked.extend(before.iter().copied());
        }
    }
    if messages.iter().any(|m| blocked.contains(m)) {
        return Ok(Dispatch::Wait);
    }
    own(op, messages, &cached)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::convert::Infallible;

    fn id(n: u128) -> MessageId {
        MessageId::from_uuid(uuid::Uuid::from_u128(n))
    }

    fn at(folder: &str, uid: u32) -> RemoteRef {
        RemoteRef::Imap {
            mailbox: folder.to_owned(),
            uidvalidity: 1,
            uid,
        }
    }

    fn destroy() -> ProtoOp {
        ProtoOp::Destroy {
            remotes: Vec::new(),
        }
    }

    fn unplaced(syncs: u32, passes: u32) -> Place {
        Place::Unplaced(Unplaced {
            mailbox: Some("Archive".to_owned()),
            syncs,
            passes,
        })
    }

    /// `own` over a table of where each message is.
    fn own_over(op: ProtoOp, messages: &[MessageId], places: &[(MessageId, Place)]) -> Dispatch {
        let lookup = |m: MessageId| -> Result<Place, Infallible> {
            Ok(places
                .iter()
                .find(|(p, _)| *p == m)
                .map_or(Place::Gone, |(_, place)| place.clone()))
        };
        own(op, messages, &lookup).unwrap_or_else(|never| match never {})
    }

    fn queued_over(
        earlier: &[Vec<MessageId>],
        messages: &[MessageId],
        places: &[(MessageId, Place)],
    ) -> Dispatch {
        let lookup = |m: MessageId| -> Result<Place, Infallible> {
            Ok(places
                .iter()
                .find(|(p, _)| *p == m)
                .map_or(Place::Gone, |(_, place)| place.clone()))
        };
        in_queue(earlier, destroy(), messages, &lookup).unwrap_or_else(|never| match never {})
    }

    #[test]
    fn a_wait_is_given_up_after_enough_syncs_or_passes_and_not_before() {
        let given_up = |syncs, passes| match unplaced(syncs, passes) {
            Place::Unplaced(u) => u.given_up().is_some(),
            _ => unreachable!(),
        };
        assert!(!given_up(SYNCS_TO_FIND - 1, PASSES_TO_FIND - 1));
        assert!(given_up(SYNCS_TO_FIND, 0));
        assert!(given_up(0, PASSES_TO_FIND));
        let nowhere = Unplaced {
            mailbox: None,
            syncs: SYNCS_TO_FIND,
            passes: PASSES_TO_FIND - 1,
        };
        assert_eq!(nowhere.given_up(), None);
    }

    #[test]
    fn a_pass_counts_as_a_sync_only_when_it_synced_the_folder_the_message_was_filed_in() {
        let mut row = Unplaced {
            mailbox: Some("INBOX".to_owned()),
            syncs: 0,
            passes: 0,
        };
        row.after_pass(&["Inbox".to_owned()]);
        row.after_pass(&["Sent".to_owned()]);
        assert_eq!((row.syncs, row.passes), (1, 1));
    }

    #[test]
    fn an_entry_is_sent_where_its_messages_are_now() {
        let one = at("INBOX", 4);
        let sent = own_over(
            destroy(),
            &[id(1), id(2)],
            &[(id(1), Place::At(vec![one.clone()])), (id(2), Place::Gone)],
        );
        assert_eq!(
            sent,
            Dispatch::Send(ProtoOp::Destroy { remotes: vec![one] })
        );
    }

    #[test]
    fn an_entry_waits_for_a_message_with_no_address_and_is_moot_when_all_have_gone() {
        let places = [
            (id(1), Place::At(vec![at("INBOX", 4)])),
            (id(2), Place::At(vec![])),
        ];
        assert_eq!(
            own_over(destroy(), &[id(1), id(2)], &places),
            Dispatch::Wait
        );
        assert_eq!(own_over(destroy(), &[id(3)], &places), Dispatch::Moot);
        assert!(matches!(
            own_over(destroy(), &[id(1)], &[(id(1), unplaced(SYNCS_TO_FIND, 0))]),
            Dispatch::Lost(_)
        ));
    }

    #[test]
    fn a_copy_names_one_address_and_none_where_the_folder_holds_the_message() {
        let copy = |folder: &str| ProtoOp::Copy {
            remotes: Vec::new(),
            folder: folder.to_owned(),
        };
        let places = [(id(1), Place::At(vec![at("A", 1), at("B", 2)]))];
        assert_eq!(
            own_over(copy("C"), &[id(1)], &places),
            Dispatch::Send(ProtoOp::Copy {
                remotes: vec![at("A", 1)],
                folder: "C".to_owned()
            })
        );
        assert_eq!(
            own_over(copy("B"), &[id(1)], &places),
            Dispatch::Send(ProtoOp::Copy {
                remotes: Vec::new(),
                folder: "B".to_owned()
            })
        );
    }

    #[test]
    fn an_entry_waits_behind_an_earlier_one_that_waits_on_a_message_they_share() {
        let places = [
            (id(1), Place::At(vec![])),
            (id(2), Place::At(vec![at("INBOX", 2)])),
            (id(3), Place::At(vec![at("INBOX", 3)])),
        ];
        let earlier = [vec![id(1), id(2)]];
        assert_eq!(queued_over(&earlier, &[id(2)], &places), Dispatch::Wait);
        assert!(matches!(
            queued_over(&earlier, &[id(3)], &places),
            Dispatch::Send(_)
        ));
    }

    #[test]
    fn an_entry_naming_a_lost_message_is_not_held_back() {
        let places = [
            (id(1), unplaced(SYNCS_TO_FIND, 0)),
            (id(2), Place::At(vec![])),
        ];
        let earlier = [vec![id(2)]];
        assert!(matches!(
            queued_over(&earlier, &[id(1), id(2)], &places),
            Dispatch::Lost(_)
        ));
    }
}
