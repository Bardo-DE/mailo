//! What a mailbox place lists, shared by the window and the command line's `list`.
//!
//! Listing them, with their unread counts and the selected row, is the window's
//! (`mail_ui::ui::view`); the filters here are the part both front-ends must agree on.

use jiff::Timestamp;
use mail_domain::{Filter, MailboxRole, Op, Pin, Star, ThreadSummary};

/// What a place or a saved view lists of `filter`'s: not the conversations that are only in
/// Trash or Spam, unless the filter itself says where to look (a mailbox or a folder, `in:trash`).
/// A conversation with a message elsewhere as well is still listed.
pub fn without_bins(filter: Filter) -> Filter {
    if names_where(&filter) {
        return filter;
    }
    let binned = |role: &MailboxRole| matches!(role, MailboxRole::Trash | MailboxRole::Spam);
    let (bins, elsewhere): (Vec<_>, Vec<_>) = MailboxRole::ALL.into_iter().partition(binned);
    let any_of =
        |roles: Vec<MailboxRole>| Filter::Or(roles.into_iter().map(Filter::InMailbox).collect());
    let only_binned = Filter::And(vec![any_of(bins), Filter::Not(Box::new(any_of(elsewhere)))]);
    Filter::And(vec![filter, Filter::Not(Box::new(only_binned))])
}

/// Whether `filter` asks for mail by where it is filed. What it only leaves out (`-in:sent`) asks
/// for nothing.
fn names_where(filter: &Filter) -> bool {
    match filter {
        Filter::InMailbox(_) | Filter::InFolder(_) => true,
        Filter::And(all) | Filter::Or(all) => all.iter().any(names_where),
        _ => false,
    }
}

/// What an unread count counts in `place`: its conversations that are unread.
///
/// One definition for the places' unread counts and the launcher's count, so they cannot disagree about
/// what "unread in the inbox" means.
pub fn unread_in(place: Filter) -> Filter {
    Filter::And(vec![place, Filter::Read(mail_domain::ReadState::Unread)])
}

/// The filter a mailbox place lists.
///
/// Public and shared, because there were two of these and they disagreed. The shell asked
/// `source_for`, the CLI's `list` built `Filter::InMailbox(role)` itself, and the day the inbox
/// learned to hide a snoozed conversation only one of them learned it — so `mailo list` went on
/// showing what the window had put away. One definition, both callers.
///
/// `Drafts` is not here: drafts are not threads and no `Filter` selects one. See [`Source`].
pub fn for_role(role: MailboxRole) -> Filter {
    match role {
        // A snoozed conversation is *away* until its instant passes; that is the whole of what
        // snoozing means, and a client that leaves it in the list has a snooze that does
        // nothing. Only the inbox hides them — Archive and Search still show everything,
        // because a thread you snoozed is not a thread you lost.
        MailboxRole::Inbox => Filter::And(vec![
            Filter::InMailbox(MailboxRole::Inbox),
            Filter::Not(Box::new(pending_snooze())),
        ]),
        // Archived is filed in Archive with nothing in the inbox (`mail_core::conversation::Whereabouts`).
        // A thread's mailboxes are the union over its messages, and on Gmail All Mail is filed
        // as Archive and holds the inbox's mail too, so "has a message in Archive" listed every
        // inbox conversation here as well, and its menu offered Archive to what looked archived.
        MailboxRole::Archive => Filter::And(vec![
            Filter::InMailbox(MailboxRole::Archive),
            Filter::Not(Box::new(Filter::InMailbox(MailboxRole::Inbox))),
        ]),
        other => Filter::InMailbox(other),
    }
}

/// The mailbox a place's filter lists, when it is one of [`for_role`]'s: its inverse.
pub fn role_of(filter: &Filter) -> Option<MailboxRole> {
    MailboxRole::ALL
        .into_iter()
        .find(|role| for_role(*role) == *filter)
}

/// What a click on the pin does to a conversation, given what it is now.
///
/// A toggle, and the rank is the moment it was pinned, so the most recently pinned sits first
/// when they are ordered by it. `Op::SetPin` needs a payload, which is why `op_for` cannot
/// produce it and this can: the current state decides the direction and the clock decides the
/// rank.
pub fn pin_op(summary: &ThreadSummary, now: Timestamp) -> Op {
    match summary.pin {
        Pin::Rank(_) => Op::SetPin(Pin::Unpinned),
        Pin::Unpinned => Op::SetPin(Pin::Rank(now.as_second())),
    }
}

/// Snoozed, and not yet due.
///
/// `SnoozeDue` implies `Snoozed`, so "away" is the difference between them rather than a state
/// of its own — which is what `filter.rs` means by predicates rather than state mirrors. Due is
/// resolved against `now` at query time, so a thread returns to the inbox on the stroke without
/// anything having to run.
pub fn pending_snooze() -> Filter {
    Filter::And(vec![
        Filter::Snoozed,
        Filter::Not(Box::new(Filter::SnoozeDue)),
    ])
}

/// What `is:kept` finds: the conversations the person keeps handy, starred or pinned, side by
/// side, so a search need not remember which mark they gave it.
pub fn kept_filter() -> Filter {
    Filter::Or(vec![Filter::Starred(Star::Starred), Filter::Pinned])
}

#[cfg(test)]
mod bins_tests {
    use super::*;
    use mail_domain::{MailboxSet, MatchCtx};

    /// Whether `filter` finds a starred conversation filed in `roles`.
    fn finds(filter: &Filter, roles: &[MailboxRole]) -> bool {
        let summary = ThreadSummary {
            star: Star::Starred,
            mailboxes: roles.iter().copied().collect::<MailboxSet>(),
            ..mail_domain::testing::summary()
        };
        filter.fit(&MatchCtx {
            summary: &summary,
            corpus: None,
            folders: &[],
            sizes: &[],
            via: &[],
            cc: &[],
            vips: &[],
            attachments: &[],
            now: Timestamp::UNIX_EPOCH,
        })
    }

    #[test]
    fn what_is_only_in_the_bins_is_left_out_unless_asked_for() {
        use MailboxRole::{Inbox, Sent, Spam, Trash};
        let starred = without_bins(Filter::Starred(Star::Starred));
        assert!(finds(&starred, &[Inbox]));
        assert!(
            finds(&starred, &[Trash, Sent]),
            "a message of it is elsewhere"
        );
        assert!(!finds(&starred, &[Trash]));
        assert!(!finds(&starred, &[Spam]));
        assert!(!finds(&starred, &[Trash, Spam]));

        let asked = without_bins(Filter::And(vec![
            Filter::Starred(Star::Starred),
            Filter::InMailbox(Trash),
        ]));
        assert!(finds(&asked, &[Trash]));
    }
}
