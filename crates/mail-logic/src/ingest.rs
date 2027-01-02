//! How a batch of what a server said is split to be written: in runs small enough that a write
//! queued behind it does not wait for the mailbox.

use std::collections::HashSet;

use mail_domain::{
    Change, FolderRoles, Hue, Ingest, LabelId, MailboxRole, Membership, MessageId, ProtoOp,
    ReadState, ReplyMark, ReplyMarks, ServerLabels, Star, THUNDERBIRD_TAGS, UidValidity,
    label_keyword,
};

/// How many entries of an [`Ingest`] one transaction writes: messages, flags, label lists and
/// removals, counted alike.
///
/// A few hundred, the size of the fetch batches the scale tests time in milliseconds, so a
/// write queued behind an ingest waits that long and not for the mailbox.
pub const CHUNK: usize = 200;

/// `ingest` as a run of ingests of at most `size` entries, each written in its own transaction.
///
/// The entries keep their order — messages, then flags, then label lists, then removals — so a
/// flag still lands after the message it sits on, and a removal after the arrival it removes.
/// What may be split is what the batch was already made of: every entry is about one message,
/// and writing one is idempotent (a message is found by its key, an address is an upsert, the
/// address book counts a message once), so a crash between chunks leaves mail that the next pass
/// writes again rather than mail half-written. Each chunk refreshes the summaries and re-layers
/// the pending changes of the threads it touched before it commits, so a reader between chunks
/// sees whole threads with the user's changes on top, as it would between two ingests.
///
/// What is about the mailbox rather than a message goes where it has to:
/// - the `UIDVALIDITY` reset and the label definitions in the first chunk, before anything that
///   is addressed by a uid or names a label;
/// - the cursor in the last, so the place the next pass resumes from is never ahead of what is
///   stored. A pass that stops halfway resumes from the old cursor and refetches the rest.
pub fn chunks(ingest: Ingest, size: usize) -> Vec<Ingest> {
    let Ingest {
        mailbox,
        validity,
        cursor,
        messages,
        flags,
        labels,
        label_names,
        flag_colors,
        reply_marks,
        provider_threads,
        gone,
    } = ingest;
    let size = size.max(1);
    let entries = messages.len()
        + flags.len()
        + label_names.len()
        + flag_colors.len()
        + reply_marks.len()
        + provider_threads.len()
        + gone.len();
    let count = entries.div_ceil(size).max(1);
    let mut out: Vec<Ingest> = (0..count)
        .map(|_| Ingest {
            mailbox: mailbox.clone(),
            validity: UidValidity::Same,
            cursor: None,
            messages: Vec::new(),
            flags: Vec::new(),
            labels: Vec::new(),
            label_names: Vec::new(),
            flag_colors: Vec::new(),
            reply_marks: Vec::new(),
            provider_threads: Vec::new(),
            gone: Vec::new(),
        })
        .collect();
    // The n-th entry of the batch, across all four lists in order, goes in chunk n / size.
    let mut n = 0;
    let mut next = || {
        let at = n / size;
        n += 1;
        at
    };
    for message in messages {
        out[next()].messages.push(message);
    }
    for flag in flags {
        out[next()].flags.push(flag);
    }
    for named in label_names {
        out[next()].label_names.push(named);
    }
    for colour in flag_colors {
        out[next()].flag_colors.push(colour);
    }
    for mark in reply_marks {
        out[next()].reply_marks.push(mark);
    }
    for thread in provider_threads {
        out[next()].provider_threads.push(thread);
    }
    for remote in gone {
        out[next()].gone.push(remote);
    }
    out[0].validity = validity;
    out[0].labels = labels;
    out[count - 1].cursor = cursor;
    out
}

/// `ingest` as the runs it is written in: [`chunks`] of at most [`CHUNK`] entries, except that a
/// `UIDVALIDITY` reset is one run.
///
/// A reset drops every address of the mailbox with the first run. Split, a reader would see a
/// mailbox whose messages have no address until the last run lands, so a reset is written whole.
pub fn pieces(ingest: Ingest) -> Vec<Ingest> {
    if ingest.validity == UidValidity::Reset {
        vec![ingest]
    } else {
        chunks(ingest, CHUNK)
    }
}

/// What a server's word on a message's read state and star changes, against what is held: a
/// change for each that differs, read first. Nothing when the server says what is held.
///
/// A pass hands over the flags of every message in the mailbox, nearly all of them what they were
/// last time, and what has not changed is not written and not reported.
pub fn flag_changes(
    message: MessageId,
    held: (ReadState, Star),
    said: (ReadState, Star),
) -> Vec<Change> {
    let read = (held.0 != said.0).then_some(Change::MessageRead(message, said.0));
    let star = (held.1 != said.1).then_some(Change::MessageStar(message, said.1));
    read.into_iter().chain(star).collect()
}

/// The change a server's word on one of a message's reply marks makes, if it differs from what
/// is held.
pub fn mark_change(
    message: MessageId,
    held: ReplyMarks,
    mark: ReplyMark,
    said: Membership,
) -> Option<Change> {
    (held.set(mark, said) != held).then_some(Change::MessageMark(message, mark, said))
}

/// The change to a message's flag colour that the server's word makes, if it differs from what is
/// held.
pub fn hue_change(message: MessageId, held: Hue, said: Hue) -> Option<Change> {
    (held != said).then_some(Change::MessageFlag(message, said))
}

/// The changes that make a message's labels what the server lists: the labels it lists that are
/// not on it, then the labels on it that the server does not list.
///
/// The server's list is complete, so the difference goes both ways. `keyed` is `Some` where the
/// server keeps labels as keywords: the labels with a keyword, which the server can take away.
/// A label with none is this computer's alone, and what is held of it is not compared.
pub fn label_changes(
    message: MessageId,
    held: &[LabelId],
    wanted: &[LabelId],
    keyed: Option<&[LabelId]>,
) -> Vec<Change> {
    let comparable: Vec<LabelId> = held
        .iter()
        .copied()
        .filter(|label| keyed.is_none_or(|keyed| keyed.contains(label)))
        .collect();
    let mut seen: Vec<LabelId> = Vec::new();
    let adds = wanted
        .iter()
        .copied()
        .filter(|label| !comparable.contains(label))
        .filter(|label| {
            let first = !seen.contains(label);
            seen.push(*label);
            first
        })
        .map(|label| Change::MessageLabel(message, label, Membership::In));
    let removes = comparable
        .iter()
        .copied()
        .filter(|label| !wanted.contains(label))
        .map(|label| Change::MessageLabel(message, label, Membership::Out));
    adds.chain(removes).collect()
}

/// The changes that put on a message the labels it has not got among `wanted`, and take none off:
/// labels that arrive with a message already held only add to the ones it has, so the same
/// message found in two folders of an export is one message with both labels.
pub fn labels_added(message: MessageId, held: &[LabelId], wanted: &[LabelId]) -> Vec<Change> {
    label_changes(message, held, wanted, None)
        .into_iter()
        .filter(|change| matches!(change, Change::MessageLabel(_, _, Membership::In)))
        .collect()
}

/// What a keyword-born label name stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Keyword {
    /// The name makes no keyword: it is no label of this account's.
    NoKeyword,
    /// The label that already has this keyword.
    Held(LabelId),
    /// No label has the keyword: one is to be made, of the person's own, in this colour where the
    /// name is one of Thunderbird's tags.
    Make { keyword: String, color: Option<Hue> },
}

/// The label the keyword-born `name` stands for among `keyed`, the labels that have a keyword
/// with each. Matched by the keyword the name makes and compared as IMAP compares keywords, never
/// by spelling: `Project X` is written as `Project_X`, and reading `Project_X` back finds
/// `Project X` rather than a second label.
pub fn keyword_label(keyed: &[(LabelId, String)], name: &str) -> Keyword {
    let Some(keyword) = label_keyword(name) else {
        return Keyword::NoKeyword;
    };
    if let Some((label, _)) = keyed
        .iter()
        .find(|(_, held)| held.eq_ignore_ascii_case(&keyword))
    {
        return Keyword::Held(*label);
    }
    let color = THUNDERBIRD_TAGS
        .iter()
        .find(|(_, tag, _)| *tag == name)
        .map(|(_, _, hue)| *hue);
    Keyword::Make { keyword, color }
}

/// What becomes of a message when its address in `left` has gone from the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expunged {
    /// No address is left: the message is gone.
    Delete,
    /// It is still held elsewhere, and filed there.
    Refile(MailboxRole),
    /// It is still held elsewhere, and stays as it is.
    Keep,
}

/// What an expunge of `left` does to a message filed as `held` whose addresses still held are in
/// `remaining` (mailbox paths, in any order). Vanishing from `INBOX` is what archiving looks like
/// on Gmail, so a message is deleted only when no mailbox holds it; when another client moved it
/// out of the inbox it is filed where it went ([`crate::filing::after_leaving`]).
pub fn after_expunge(
    held: MailboxRole,
    left: &str,
    remaining: &[String],
    roles: &FolderRoles,
) -> Expunged {
    if remaining.is_empty() {
        return Expunged::Delete;
    }
    crate::filing::after_leaving(held, left, remaining, roles)
        .map_or(Expunged::Keep, Expunged::Refile)
}

/// Of the label `names` the server lists on a message, those that `queued`, its label changes
/// the server has not had yet, are not taking off it. A name a rename or a delete is removing
/// would otherwise be made into a label again, and stay, empty, once the server drops it.
///
/// `keeps` says how the server spells a label: as the keyword it makes, or as its name.
pub fn staying<'a>(names: &'a [String], queued: &[ProtoOp], keeps: ServerLabels) -> Vec<&'a str> {
    let spelled = |name: &str| match keeps {
        ServerLabels::Keywords => label_keyword(name).map(|keyword| keyword.to_lowercase()),
        ServerLabels::Supported | ServerLabels::LocalOnly => Some(name.to_lowercase()),
    };
    let mut leaving = HashSet::new();
    for op in queued {
        if let ProtoOp::SetLabels { add, remove, .. } = op {
            leaving.extend(remove.iter().filter_map(|name| spelled(name)));
            // Put back since.
            for name in add.iter().filter_map(|name| spelled(name)) {
                leaving.remove(&name);
            }
        }
    }
    names
        .iter()
        .filter(|name| spelled(name).is_none_or(|name| !leaving.contains(&name)))
        .map(String::as_str)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::{MailboxRef, RemoteRef};

    fn removals(count: usize, validity: UidValidity) -> Ingest {
        Ingest {
            mailbox: MailboxRef {
                account: mail_domain::testing::account(),
                path: "INBOX".to_owned(),
            },
            validity,
            cursor: None,
            messages: Vec::new(),
            flags: Vec::new(),
            labels: Vec::new(),
            label_names: Vec::new(),
            flag_colors: Vec::new(),
            reply_marks: Vec::new(),
            provider_threads: Vec::new(),
            gone: (0..count)
                .map(|n| RemoteRef::Pop {
                    uidl: n.to_string(),
                })
                .collect(),
        }
    }

    #[test]
    fn a_batch_is_split_in_runs_of_at_most_the_size_and_none_is_lost() {
        let chunks = chunks(removals(2 * CHUNK + 50, UidValidity::Reset), CHUNK);
        let sizes: Vec<usize> = chunks.iter().map(|c| c.gone.len()).collect();
        assert_eq!(sizes, [CHUNK, CHUNK, 50]);
        // The reset goes first, before anything addressed by a uid.
        assert_eq!(chunks[0].validity, UidValidity::Reset);
        assert!(chunks[1..].iter().all(|c| c.validity == UidValidity::Same));
        for (size, runs) in [(0, 1), (CHUNK, 1), (CHUNK + 1, 2)] {
            let split = super::chunks(removals(size, UidValidity::Same), CHUNK);
            assert_eq!(split.len(), runs, "{size} removals");
        }
    }

    fn label(n: u128) -> LabelId {
        LabelId::from_uuid(uuid::Uuid::from_u128(n))
    }

    fn message() -> MessageId {
        MessageId::from_uuid(uuid::Uuid::from_u128(9))
    }

    #[test]
    fn a_reset_is_written_whole_and_anything_else_in_chunks() {
        assert_eq!(pieces(removals(2 * CHUNK, UidValidity::Reset)).len(), 1);
        assert_eq!(pieces(removals(2 * CHUNK, UidValidity::Same)).len(), 2);
    }

    #[test]
    fn only_a_flag_that_differs_is_a_change() {
        let held = (ReadState::Unread, Star::Unstarred);
        assert!(flag_changes(message(), held, held).is_empty());
        assert_eq!(
            flag_changes(message(), held, (ReadState::Read, Star::Unstarred)),
            [Change::MessageRead(message(), ReadState::Read)]
        );
        assert_eq!(
            flag_changes(message(), held, (ReadState::Read, Star::Starred)),
            [
                Change::MessageRead(message(), ReadState::Read),
                Change::MessageStar(message(), Star::Starred)
            ]
        );
    }

    #[test]
    fn only_a_colour_that_differs_is_a_change() {
        assert_eq!(hue_change(message(), Hue::Red, Hue::Red), None);
        assert_eq!(
            hue_change(message(), Hue::Red, Hue::Blue),
            Some(Change::MessageFlag(message(), Hue::Blue))
        );
    }

    #[test]
    fn the_labels_a_server_lists_are_added_and_the_rest_removed() {
        let changes = label_changes(
            message(),
            &[label(1), label(2)],
            &[label(2), label(3)],
            None,
        );
        assert_eq!(
            changes,
            [
                Change::MessageLabel(message(), label(3), Membership::In),
                Change::MessageLabel(message(), label(1), Membership::Out),
            ]
        );
        assert!(label_changes(message(), &[label(1)], &[label(1)], None).is_empty());
    }

    #[test]
    fn labels_that_arrive_with_a_held_message_only_add() {
        assert_eq!(
            labels_added(message(), &[label(1)], &[label(2)]),
            [Change::MessageLabel(message(), label(2), Membership::In)]
        );
    }

    #[test]
    fn a_label_listed_twice_is_added_once() {
        let changes = label_changes(message(), &[], &[label(3), label(3)], None);
        assert_eq!(changes.len(), 1);
    }

    #[test]
    fn a_label_with_no_keyword_is_not_taken_away_by_a_server_of_keywords() {
        // Label 1 has a keyword and the server no longer lists it; label 2 has none, so the
        // server cannot have taken it away.
        let changes = label_changes(message(), &[label(1), label(2)], &[], Some(&[label(1)]));
        assert_eq!(
            changes,
            [Change::MessageLabel(message(), label(1), Membership::Out)]
        );
    }

    #[test]
    fn a_keyword_finds_the_label_it_stands_for_however_it_is_spelled() {
        let keyed = [(label(1), "Project_X".to_owned())];
        assert_eq!(keyword_label(&keyed, "Project X"), Keyword::Held(label(1)));
        assert_eq!(keyword_label(&keyed, "project_x"), Keyword::Held(label(1)));
        assert_eq!(keyword_label(&keyed, "!!!"), Keyword::NoKeyword);
    }

    #[test]
    fn a_keyword_nobody_has_is_made_with_thunderbirds_colour_where_it_has_one() {
        assert_eq!(
            keyword_label(&[], "Work"),
            Keyword::Make {
                keyword: "$label2".to_owned(),
                color: Some(Hue::Orange)
            }
        );
        assert_eq!(
            keyword_label(&[], "Receipts"),
            Keyword::Make {
                keyword: "Receipts".to_owned(),
                color: None
            }
        );
    }

    #[test]
    fn a_message_with_no_address_left_is_deleted_and_one_moved_out_of_the_inbox_is_refiled() {
        let roles = FolderRoles(vec![("Trash".to_owned(), MailboxRole::Trash)]);
        let paths = |p: &[&str]| p.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            after_expunge(MailboxRole::Inbox, "INBOX", &[], &roles),
            Expunged::Delete
        );
        assert_eq!(
            after_expunge(MailboxRole::Inbox, "INBOX", &paths(&["Trash"]), &roles),
            Expunged::Refile(MailboxRole::Trash)
        );
        assert_eq!(
            after_expunge(
                MailboxRole::Inbox,
                "INBOX",
                &paths(&["INBOX", "All"]),
                &roles
            ),
            Expunged::Keep
        );
        assert_eq!(
            after_expunge(MailboxRole::Archive, "All", &paths(&["INBOX"]), &roles),
            Expunged::Keep
        );
    }
}
