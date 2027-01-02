//! What a conversation offers and what a gesture does to it: the decisions behind a row's choices,
//! the keyboard and Reply, with no window in them.
//!
//! The window asks these and draws the answer. Which actions a row offers, which operation a
//! press of a control performs, which message a reply answers and how mute turns on a selection are about the
//! conversation and not about how it is shown, so they live here where a table can test them.

use crate::mailbox_filter::{for_role, pending_snooze, unread_in, without_bins};
use crate::place_id::{OwnPlace, PlaceId};
use crate::vip::Vips;
use jiff::Timestamp;
use mail_domain::{
    Filter, FollowUp, LabelId, MailboxRef, MailboxRole, MailboxSet, Membership, Message, Mute, On,
    Op, OpKind, Pin, ReadState, Snooze, Star, ThreadSummary, Threading, View,
};

/// What Mute does to a conversation, given what it is now: mute it, or unmute it if it is muted.
///
/// `Op::SetMute` carries the state it sets, so `op_for` cannot produce it; the conversation's own
/// state decides the direction.
pub fn mute_op(summary: &ThreadSummary) -> Op {
    Op::SetMute(match summary.mute {
        Mute::Muted => Mute::Unmuted,
        Mute::Unmuted => Mute::Muted,
    })
}

/// The one mute a gesture applies to several conversations: unmute when every one of them is
/// muted, mute otherwise. One operation for all, never a toggle each, as star and read on a
/// selection are.
pub fn mute_for_all(summaries: &[ThreadSummary]) -> Mute {
    if !summaries.is_empty() && summaries.iter().all(|s| s.mute == Mute::Muted) {
        Mute::Unmuted
    } else {
        Mute::Muted
    }
}

/// Where a conversation is, as the person sees it: one answer for a thread whose messages are
/// in several mailboxes.
///
/// A thread's `mailboxes` is the union over its messages, so it can say Inbox and Archive at
/// once, and that is common: on Gmail `[Gmail]/All Mail` is filed as Archive and holds every
/// message, the inbox's too, and on any server a reply into an archived conversation arrives in
/// the inbox beside the archived ones. The rule, in this order:
///
/// 1. **Inbox** when any message is in the inbox. That is what the inbox lists and what a new
///    reply means everywhere: the conversation is back. Being in All Mail (or an Archive folder)
///    as well is not being archived.
/// 2. **Trash**, then **Spam**, when any message is in one: what is in a bin is on its way out,
///    and the way back or Delete Forever is what it needs, not another throw.
/// 3. **Archive** when any message is filed there and none is in the inbox or a bin.
/// 4. **Elsewhere**: only Sent or Drafts, the person's own mail that was never filed.
///
/// The Archive place lists by the same rule ([`crate::mailbox_filter::for_role`]), so what it lists is
/// always offered Move to Inbox and never Archive, but for one a reminder has brought back to the
/// top of the inbox, which Archive clears.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whereabouts {
    Inbox,
    Trash,
    Spam,
    Archive,
    Elsewhere,
}

impl Whereabouts {
    pub fn of(mailboxes: MailboxSet) -> Self {
        if mailboxes.contains(MailboxRole::Inbox) {
            Whereabouts::Inbox
        } else if mailboxes.contains(MailboxRole::Trash) {
            Whereabouts::Trash
        } else if mailboxes.contains(MailboxRole::Spam) {
            Whereabouts::Spam
        } else if mailboxes.contains(MailboxRole::Archive) {
            Whereabouts::Archive
        } else {
            Whereabouts::Elsewhere
        }
    }
}

/// The word an offered action is shown with: which side of a two-sided action it is.
///
/// The window names each by its kind (`ui::copy::menus`); this is the key. A conversation is
/// never offered the side it is already on: an unread one is offered Mark as Read, a pinned one
/// Unpin, an archived one Move to Inbox, one in Spam Not Spam.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Say {
    Archive,
    /// Restore, out of Archive or Trash.
    MoveToInbox,
    /// Restore, out of Spam.
    NotSpam,
    Spam,
    Trash,
    DeleteForever,
    MarkRead,
    MarkUnread,
    Star,
    Unstar,
    Pin,
    Unpin,
    Mute,
    Unmute,
    /// Opens the times to snooze until.
    Snooze,
    /// Snoozed and not yet due: bring it back now.
    Unsnooze,
    /// Opens the times to be reminded at.
    Remind,
    /// A reminder set or come back: let it go.
    StopReminding,
    Label,
    Reply,
    ReplyAll,
    Forward,
}

/// The side `kind` is offered as for this conversation at `now`.
///
/// Read and star are two kinds, and [`allowed_actions`] picks the one the conversation needs.
/// Restore, pin, mute, snooze and the follow-up are one kind each whose direction the
/// conversation's state decides, and this names that direction. `now` is for the snooze alone:
/// one whose time has passed is back, and is offered Snooze again.
pub fn says(kind: OpKind, summary: &ThreadSummary, now: Timestamp) -> Say {
    match kind {
        OpKind::Archive => Say::Archive,
        OpKind::Restore => match Whereabouts::of(summary.mailboxes) {
            Whereabouts::Spam => Say::NotSpam,
            _ => Say::MoveToInbox,
        },
        OpKind::Spam => Say::Spam,
        OpKind::Trash => Say::Trash,
        OpKind::Destroy => Say::DeleteForever,
        OpKind::MarkRead => Say::MarkRead,
        OpKind::MarkUnread => Say::MarkUnread,
        OpKind::Star => Say::Star,
        OpKind::Unstar => Say::Unstar,
        OpKind::Pin => match summary.pin {
            Pin::Rank(_) => Say::Unpin,
            Pin::Unpinned => Say::Pin,
        },
        OpKind::Mute => match summary.mute {
            Mute::Muted => Say::Unmute,
            Mute::Unmuted => Say::Mute,
        },
        OpKind::Snooze if away(summary, now) => Say::Unsnooze,
        OpKind::Snooze => Say::Snooze,
        OpKind::FollowUp => match summary.follow_up {
            FollowUp::Inactive => Say::Remind,
            FollowUp::Until { .. } | FollowUp::Returned { .. } => Say::StopReminding,
        },
        OpKind::AddLabel | OpKind::RemoveLabel => Say::Label,
        OpKind::Reply => Say::Reply,
        OpKind::ReplyAll => Say::ReplyAll,
        OpKind::Forward => Say::Forward,
    }
}

/// The side a selection is offered `kind` as: the side every conversation that is offered it
/// shares, else the first one's. `None` when none of them is offered it.
///
/// For a bar over several conversations: Not Spam when everything it reaches is in Spam, Move to
/// Inbox when some of it is archived.
pub fn says_for_all(kind: OpKind, summaries: &[ThreadSummary], now: Timestamp) -> Option<Say> {
    let mut sides = summaries
        .iter()
        .filter(|summary| offers(summary, kind))
        .map(|summary| says(kind, summary, now));
    let first = sides.next()?;
    let generic = match kind {
        OpKind::Restore => Say::MoveToInbox,
        _ => first,
    };
    Some(if sides.all(|side| side == first) {
        first
    } else {
        generic
    })
}

/// Snoozed, and its time not yet come.
fn away(summary: &ThreadSummary, now: Timestamp) -> bool {
    matches!(summary.snooze, Snooze::Until(at) if at > now)
}

/// What picking `kind` does at once when it is offered as the way out of a state the
/// conversation is in: Unsnooze and Stop Reminding. `None` when it opens its menu of times
/// instead, and for every other kind.
pub fn turns_off(kind: OpKind, summary: &ThreadSummary, now: Timestamp) -> Option<Op> {
    match says(kind, summary, now) {
        Say::Unsnooze => Some(Op::SetSnooze(Snooze::Inactive)),
        Say::StopReminding => Some(Op::SetFollowUp(FollowUp::Inactive)),
        _ => None,
    }
}

/// Whether a reminder nobody answered has put the conversation at the top of the inbox with none
/// of its mail there ([`crate::follow_up`]): archiving it is how it is cleared.
fn brought_back(summary: &ThreadSummary) -> bool {
    matches!(summary.follow_up, FollowUp::Returned { .. })
        && summary.mailboxes.contains(MailboxRole::Sent)
        && matches!(
            Whereabouts::of(summary.mailboxes),
            Whereabouts::Archive | Whereabouts::Elsewhere
        )
}

/// `summary` as the list of `place` shows it: what the conversation has in the other places it was
/// filed to, or in the inbox, is left out, so that in Archive it is archived and not deleted,
/// whatever of it is in Trash. As it is for any other list, which is `None`.
pub fn seen_in(place: Option<MailboxRole>, summary: &ThreadSummary) -> ThreadSummary {
    const FILED: [MailboxRole; 3] = [MailboxRole::Archive, MailboxRole::Trash, MailboxRole::Spam];
    let mut seen = summary.clone();
    if let Some(place) = place
        && FILED.contains(&place)
        && summary.mailboxes.contains(place)
    {
        seen.mailboxes = FILED
            .into_iter()
            .chain([MailboxRole::Inbox])
            .filter(|role| *role != place)
            .fold(summary.mailboxes, MailboxSet::without);
    }
    seen
}

/// `op` as it is meant for `on` where `place` is listed: bringing a conversation back, or moving it
/// to a folder, takes what is there.
pub fn meant_in(place: Option<MailboxRole>, on: On, op: Op) -> Op {
    match (op, on, place) {
        (Op::Restore, On::Conversation(_), Some(place)) => Op::RestoreFrom(place),
        (Op::File(label), On::Conversation(_), Some(place)) => Op::FileFrom(place, label),
        (op, _, _) => op,
    }
}

/// What a row offers for a thread, in its menu, the reader's ⋯ and the keyboard.
///
/// Derived from where the thread is ([`Whereabouts`]) and its state, one side of each pair:
/// Archive in the inbox, and where a reminder has brought it back to the top of it, Move to Inbox out of Archive or Trash, Not Spam out of Spam (both
/// [`OpKind::Restore`]), Trash anywhere but Trash, Spam anywhere but Spam or the person's own
/// mail, and read and star as the conversation needs them. Pin, mute, snooze, the follow-up, a
/// label and a forward are always offered; [`says`] names which way the first four go. Returns
/// [`OpKind`] rather than [`Op`] because a menu item cannot carry a payload that does not exist
/// yet.
pub fn allowed_actions(summary: &ThreadSummary) -> Vec<OpKind> {
    let here = Whereabouts::of(summary.mailboxes);
    let mut out = Vec::new();
    match here {
        _ if brought_back(summary) => out.push(OpKind::Archive),
        Whereabouts::Inbox => out.push(OpKind::Archive),
        Whereabouts::Archive | Whereabouts::Trash | Whereabouts::Spam => out.push(OpKind::Restore),
        Whereabouts::Elsewhere => {}
    }
    // Spam is what someone else sent: not offered from Spam, nor for only the person's own mail.
    if !matches!(here, Whereabouts::Spam | Whereabouts::Elsewhere) {
        out.push(OpKind::Spam);
    }
    if here != Whereabouts::Trash {
        out.push(OpKind::Trash);
    }
    out.push(match summary.read {
        ReadState::Unread => OpKind::MarkRead,
        ReadState::Read => OpKind::MarkUnread,
    });
    out.push(match summary.star {
        Star::Unstarred => OpKind::Star,
        Star::Starred => OpKind::Unstar,
    });
    // Always offered, each by the side the conversation needs (`says`). None depends on where
    // the conversation is: a forward is the message being passed on, a pin is a note to
    // yourself about it, a mute is about the replies still to come, a snooze and a reminder are
    // about when you see it next, and a label is a name you are giving it.
    out.push(OpKind::Pin);
    out.push(OpKind::Mute);
    out.push(OpKind::Snooze);
    out.push(OpKind::FollowUp);
    out.push(OpKind::AddLabel);
    out.push(OpKind::Forward);
    out
}

/// One row of the label choices: the name, which label it is, and whether this conversation has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabelChoice {
    pub name: String,
    pub id: LabelId,
    pub membership: Membership,
}

impl LabelChoice {
    /// What clicking it should do — the opposite of where the conversation is now.
    pub fn toggled(&self) -> Membership {
        self.membership.flip()
    }
}

/// The label choices for one conversation.
///
/// `known` is the shell's own index, so this stays a pure function of what is on screen. Names
/// are not unique — `UNIQUE (account, name)` is per account, so "travel" on two accounts is two
/// labels — and both are listed rather than merged, because giving a conversation on one account
/// the other account's "travel" is not something this menu can do and not something it should imply.
///
/// Sorted by name, with the ones already on the conversation first: the common act is taking a
/// label off the thing you are looking at, and it should not be a search.
pub fn label_choices(known: &[(String, LabelId)], summary: &ThreadSummary) -> Vec<LabelChoice> {
    let mut out: Vec<LabelChoice> = known
        .iter()
        .map(|(name, id)| LabelChoice {
            name: name.clone(),
            id: *id,
            membership: if summary.labels.contains(id) {
                Membership::In
            } else {
                Membership::Out
            },
        })
        .collect();
    out.sort_by(|a, b| {
        let on = |c: &LabelChoice| c.membership == Membership::In;
        on(b)
            .cmp(&on(a))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    out
}

/// Whether `kind` is something this conversation can have done to it now: what its row offers
/// ([`allowed_actions`]).
pub fn offers(summary: &ThreadSummary, kind: OpKind) -> bool {
    allowed_actions(summary).contains(&kind)
}

/// The conversation `Next` or `Previous` moves to, or the message, in a list of single messages.
///
/// Does not wrap. A list that jumps from the bottom back to the top loses the user's place in a
/// way that is hard to notice and easy to act on — the next keystroke archives the wrong thing.
/// Nothing open means the end you are coming from: the first row going down, the last going up.
pub fn step<T: Copy + PartialEq>(current: Option<T>, ids: &[T], forward: bool) -> Option<T> {
    if ids.is_empty() {
        return None;
    }
    let Some(here) = current.and_then(|id| ids.iter().position(|it| *it == id)) else {
        // Nothing open, or something that is no longer in the list — archived out from under
        // the selection, most often. Start from the end the movement comes from.
        return Some(if forward { ids[0] } else { ids[ids.len() - 1] });
    };
    let next = if forward {
        here.checked_add(1).filter(|i| *i < ids.len())
    } else {
        here.checked_sub(1)
    };
    Some(ids[next.unwrap_or(here)])
}

/// The `Op` a quick action performs, where it needs no payload.
///
/// `None` for the ones that open a composer instead — a reply is a draft, not an operation.
pub fn op_for(kind: OpKind) -> Option<Op> {
    match kind {
        OpKind::Archive => Some(Op::Archive),
        OpKind::Trash => Some(Op::Trash),
        OpKind::Restore => Some(Op::Restore),
        OpKind::Spam => Some(Op::Spam),
        OpKind::MarkRead => Some(Op::SetRead(ReadState::Read)),
        OpKind::MarkUnread => Some(Op::SetRead(ReadState::Unread)),
        OpKind::Star => Some(Op::SetStar(Star::Starred)),
        OpKind::Unstar => Some(Op::SetStar(Star::Unstarred)),
        // These need a label picked, a draft created, a date chosen, or the conversation's own
        // state to say which way they go. Delete forever needs its own confirmation, which
        // applies it itself: no row, key or bar performs it on a press (the window's bin).
        OpKind::Destroy
        | OpKind::AddLabel
        | OpKind::RemoveLabel
        | OpKind::Snooze
        | OpKind::Pin
        | OpKind::Mute
        | OpKind::FollowUp
        | OpKind::Reply
        | OpKind::ReplyAll
        | OpKind::Forward => None,
    }
}

/// The message a reply to this thread should answer.
///
/// The newest, which is what "reply" means to everyone except the person who wrote the
/// threading code. Replying to the thread's *root* would quote a conversation's opening line
/// back at someone who has since sent four more, and would set `In-Reply-To` to a message the
/// recipient's client threads above everything they last read.
///
/// Ties break on id so a thread with two messages at the same timestamp — which a bulk import
/// produces easily — picks the same one every time rather than alternating between renders.
pub fn reply_target(messages: &[Message]) -> Option<&Message> {
    let newest = |trashed: bool| {
        messages
            .iter()
            .filter(|message| trashed || message.mailbox != MailboxRole::Trash)
            .max_by(|a, b| a.date.cmp(&b.date).then_with(|| a.id.cmp(&b.id)))
    };
    // What was deleted is answered only when nothing else is there.
    newest(false).or_else(|| newest(true))
}

/// Whether a conversation of `messages`, read where `place` is listed, shows `message`: one in
/// Trash is left out, unless Trash is what is listed or nothing of the conversation is elsewhere.
pub fn shown_in(message: &Message, messages: &[Message], place: Option<MailboxRole>) -> bool {
    message.mailbox != MailboxRole::Trash
        || place == Some(MailboxRole::Trash)
        || messages
            .iter()
            .all(|other| other.mailbox == MailboxRole::Trash)
}

/// A place mail is listed from: a mailbox, a label, a folder or a saved view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// What the place is, which a rename leaves alone.
    pub id: PlaceId,
    /// What the person called a label, folder or saved view. Empty for one of mailo's own
    /// places ([`PlaceId::Own`]), whose names the window supplies from its copy.
    pub name: String,
    /// What this place lists. Not a `Filter`: see [`Source`].
    pub source: Source,
    /// The unread count. `None` until counted, which is not the same as zero.
    pub unread: Option<u64>,
}

/// Where a place gets its rows.
///
/// Two variants because drafts are genuinely not mail yet. A draft has no thread, no server
/// address and no mailbox — it lives in its own table — so there is no `Filter` that selects
/// one, and a `Drafts` place built from `Filter::InMailbox(MailboxRole::Drafts)` lists nothing,
/// for ever, with no error. That was the state of the places until the composer gave it
/// something to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// Threads matching a filter.
    Mail(Filter),
    /// The drafts table.
    Drafts,
    /// A view the user saved: its filter, and how its list is grouped.
    ///
    /// The whole [`View`] rather than its filter, because the rest of it is what makes it a
    /// view: `Shell::grouping` reads it while it is the place shown.
    Saved(Box<View>),
    /// The conversations with a follow-up reminder, soonest due first ([`mail_core::follow_up`]).
    ///
    /// Not a `Filter`, for the reason drafts are not: whether a reminder still stands is decided
    /// on the conversation's messages and the user's own addresses, and the domain's filters see
    /// only the summary. The store lists them ([`mail_store::Store::follow_ups`]).
    Waiting,
    /// Every conversation the person opened, newest open first (`mail_core::history`).
    ///
    /// Not a `Filter` either: what was opened and when is the store's own record
    /// ([`mail_store::Store::opened`]), which no summary carries.
    History,
    /// The messages held to leave at a time the person chose, soonest first.
    ///
    /// Drafts, like [`Source::Drafts`]: a message that has not left is not mail yet. Drawn in
    /// the list only while one is waiting.
    Scheduled,
}

fn source_for(role: MailboxRole) -> Source {
    match role {
        MailboxRole::Drafts => Source::Drafts,
        other => Source::Mail(for_role(other)),
    }
}

/// The default places, in listed order: the standard mailboxes and marks every mail app
/// has, then Waiting and History, then the VIPs with nobody marked ([`own_places`]).
///
/// Inbox is `for_role(Inbox)` rather than anything special, which is the plan's claim that a
/// place is just a saved filter, made true here rather than asserted. Positions are not stored:
/// a Space remembers its place by its [`PlaceId`], and a running window finds a place again by its
/// source.
pub fn default_places() -> Vec<Place> {
    own_places(&Vips::default())
}

/// mailo's own places, the VIPs place listing the conversations from `vips`.
///
/// Last, so that it moves no place before it, though it is meant to be listed under the Inbox; its
/// filter is [`Vips::filter`], which is nothing until someone is a VIP, so it is built again as
/// the list fills and empties.
pub fn own_places(vips: &Vips) -> Vec<Place> {
    [
        (OwnPlace::Inbox, source_for(MailboxRole::Inbox)),
        (
            OwnPlace::Starred,
            Source::Mail(Filter::Starred(Star::Starred)),
        ),
        // Only the ones still away. A due thread is back in the inbox, and showing it here as
        // well would make "snoozed" mean two different things in two places.
        (OwnPlace::Snoozed, Source::Mail(pending_snooze())),
        (OwnPlace::Archive, source_for(MailboxRole::Archive)),
        (OwnPlace::Sent, source_for(MailboxRole::Sent)),
        (OwnPlace::Drafts, source_for(MailboxRole::Drafts)),
        // Only while a message is waiting for its time: the window draws it then and not before.
        (OwnPlace::Scheduled, Source::Scheduled),
        (OwnPlace::Spam, source_for(MailboxRole::Spam)),
        (OwnPlace::Trash, source_for(MailboxRole::Trash)),
        (OwnPlace::Pinned, Source::Mail(Filter::Pinned)),
        // Sent mail the person asked to be reminded about: it comes back to the inbox if no
        // answer arrives.
        (OwnPlace::Waiting, Source::Waiting),
        // Every conversation the person opened, newest first: a place like the others, its list
        // in the card.
        (OwnPlace::History, Source::History),
        (OwnPlace::Vips, Source::Mail(vips.filter())),
    ]
    .into_iter()
    .map(|(own, source)| Place {
        id: PlaceId::Own(own),
        name: String::new(),
        source,
        unread: None,
    })
    .collect()
}

/// Whether `place` offers Organise by Conversation at all: it lists mail by a filter, as a
/// mailbox, label, folder or saved view does. Drafts, Waiting, History and Scheduled list what
/// they list, and a draft or a reminder has no messages to set apart.
pub fn organises(place: &Place) -> bool {
    matches!(place.source, Source::Mail(_) | Source::Saved(_))
}

/// Whether `place` lists conversations or a message to a row.
///
/// A saved view keeps its own ([`View::threading`]), in its row in the store, as it keeps its
/// grouping. Any other place that [`organises`] is a message to a row when its id is among
/// `single`, the places the window keeps that way: Organise by Conversation is on until it is
/// turned off for a place, so only the exceptions are kept, and a place nobody has touched needs
/// no entry.
pub fn threading_of(place: &Place, single: &[PlaceId]) -> Threading {
    if let Some(view) = saved_of(place) {
        return view.threading;
    }
    if organises(place) && single.contains(&place.id) {
        Threading::Single
    } else {
        Threading::Threaded
    }
}

/// `single` with `place`'s id in it when it is to list a message to a row, and out of it when it
/// is to list conversations. Each id once, in the order they were added.
pub fn kept_single(single: &[PlaceId], place: &Place, threading: Threading) -> Vec<PlaceId> {
    let mut kept: Vec<PlaceId> = single
        .iter()
        .filter(|id| **id != place.id)
        .cloned()
        .collect();
    if threading == Threading::Single {
        kept.push(place.id.clone());
    }
    kept
}

/// Where among `places` the place a Space stored as `id` is now, if it is still there.
pub fn find_place(places: &[Place], id: &PlaceId) -> Option<usize> {
    places.iter().position(|place| place.id == *id)
}

/// The VIPs place: its filter is whoever the VIPs are.
pub fn is_vips(place: &Place) -> bool {
    place.id == PlaceId::Own(OwnPlace::Vips)
}

/// A place that lists one label, as opposed to a mailbox.
pub fn is_label_place(place: &Place) -> bool {
    matches!(place.source, Source::Mail(Filter::HasLabel(_)))
}

/// The filter a server folder's place lists: the account's threads with a message the server
/// holds at exactly `path`.
///
/// For a folder with no role and no label behind it. The inbox and the role places list by
/// role, and where folders are labels (Gmail) a folder is listed through its label.
pub fn folder_filter(mailbox: &MailboxRef) -> Filter {
    Filter::And(vec![
        Filter::Account(mailbox.account.clone()),
        Filter::InFolder(mailbox.clone()),
    ])
}

/// The folder a place lists, when it is a server folder's place.
pub fn folder_of(place: &Place) -> Option<&MailboxRef> {
    match &place.source {
        Source::Mail(Filter::And(parts)) => match parts.as_slice() {
            [Filter::Account(account), Filter::InFolder(mailbox)]
                if *account == mailbox.account =>
            {
                Some(mailbox)
            }
            _ => None,
        },
        _ => None,
    }
}

/// The places: the default places, then one per label, then one per server folder, then one
/// per saved view, in that order — which is also the order the unread counts are counted in, index for
/// index.
///
/// A folder's place is named by its last level, which is what its row and the list's title say.
/// Saved views come last so that keeping or forgetting one moves no other place's index.
///
/// The VIPs place lists `vips`' conversations.
pub fn places_with(
    labels: &[(String, LabelId)],
    folders: &[(String, MailboxRef)],
    views: &[View],
    vips: &Vips,
) -> Vec<Place> {
    let labelled = labels.iter().map(|(name, id)| Place {
        id: PlaceId::Label(*id),
        name: name.clone(),
        source: Source::Mail(Filter::HasLabel(*id)),
        unread: None,
    });
    let foldered = folders.iter().map(|(name, mailbox)| Place {
        id: PlaceId::Folder(mailbox.clone()),
        name: name.clone(),
        source: Source::Mail(folder_filter(mailbox)),
        unread: None,
    });
    own_places(vips)
        .into_iter()
        .chain(labelled)
        .chain(foldered)
        .chain(views.iter().map(saved_place))
        .collect()
}

/// The place a saved view is.
pub fn saved_place(view: &View) -> Place {
    Place {
        id: PlaceId::View(view.id),
        name: view.name.clone(),
        source: Source::Saved(Box::new(view.clone())),
        unread: None,
    }
}

/// The saved view a place is, when it is one.
pub fn saved_of(place: &Place) -> Option<&View> {
    match &place.source {
        Source::Saved(view) => Some(view),
        Source::Mail(_)
        | Source::Drafts
        | Source::Waiting
        | Source::History
        | Source::Scheduled => None,
    }
}

/// What a place's unread count counts: its unread.
pub fn unread_filter(source: &Source) -> Option<Filter> {
    match source {
        Source::Mail(filter) => Some(unread_in(without_bins(filter.clone()))),
        Source::Saved(view) => Some(unread_in(without_bins(view.filter.clone()))),
        // Nothing in it is news: the user wrote the last word and is waiting for someone else's.
        Source::Drafts | Source::Waiting | Source::History | Source::Scheduled => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::Timestamp;
    use mail_domain::id::new_account_id;
    use mail_domain::*;

    fn summary(tweak: impl FnOnce(&mut ThreadSummary)) -> ThreadSummary {
        let mut s = ThreadSummary {
            from: Some(Address {
                name: None,
                email: "a@b.test".parse().unwrap(),
            }),
            ..mail_domain::testing::summary()
        };
        tweak(&mut s);
        s
    }

    /// A conversation in two places is offered, in the list of each, what is for that place: in
    /// Archive it can be thrown away though one message of it is in Trash, and in Trash it can be
    /// brought back though the rest is in the inbox. Any other list takes it as it is.
    #[test]
    fn a_list_offers_what_is_for_what_it_lists() {
        use MailboxRole::{Archive, Inbox, Sent, Spam, Trash};
        let cases = [
            (Some(Archive), [Archive, Trash], [true, true]),
            (Some(Trash), [Archive, Trash], [true, false]),
            (Some(Trash), [Inbox, Trash], [true, false]),
            (Some(Spam), [Inbox, Spam], [true, true]),
            (Some(Trash), [Inbox, Sent], [false, true]),
            (None, [Archive, Trash], [true, false]),
            (None, [Inbox, Trash], [false, true]),
        ];
        for (place, roles, wanted) in cases {
            let held = summary(|s| s.mailboxes = roles.into_iter().collect());
            let offered = allowed_actions(&seen_in(place, &held));
            let got = [OpKind::Restore, OpKind::Trash].map(|kind| offered.contains(&kind));
            assert_eq!(got, wanted, "{roles:?} in the list of {place:?}");
        }
        let thread = summary(|_| ()).id;
        let message = On::Message(thread, mail_domain::MessageId::generate());
        for (place, on, op, meant) in [
            (
                Some(Trash),
                On::Conversation(thread),
                Op::Restore,
                Op::RestoreFrom(Trash),
            ),
            (Some(Trash), message, Op::Restore, Op::Restore),
            (None, On::Conversation(thread), Op::Restore, Op::Restore),
            (Some(Trash), On::Conversation(thread), Op::Spam, Op::Spam),
        ] {
            assert_eq!(meant_in(place, on, op), meant, "{on:?} in {place:?}");
        }
    }

    /// The owner's case: a conversation the Archive lists, right-clicked, offered Archive.
    ///
    /// A thread's mailboxes are the union over its messages. On Gmail `[Gmail]/All Mail` is
    /// filed as Archive and holds the inbox's mail too, and on any server a reply into an
    /// archived conversation lands in the inbox beside the archived messages; either way the
    /// thread says Inbox and Archive at once. Each case is listed by the Archive place or not, and
    /// a conversation it lists must be offered the way back and not Archive.
    #[test]
    fn what_the_archive_lists_is_offered_move_to_inbox_and_not_archive() {
        let set = |roles: &[MailboxRole]| {
            roles
                .iter()
                .fold(MailboxSet::empty(), |set, role| set.with(*role))
        };
        let now = mail_domain::testing::now();
        let cases: &[(&str, &[MailboxRole])] = &[
            (
                "Gmail: in the inbox, its All Mail copy filed as Archive",
                &[MailboxRole::Inbox, MailboxRole::Archive],
            ),
            (
                "Gmail: archived, in All Mail alone",
                &[MailboxRole::Archive],
            ),
            ("IMAP: moved to the Archive folder", &[MailboxRole::Archive]),
            (
                "IMAP: a reply came into an archived conversation",
                &[MailboxRole::Archive, MailboxRole::Inbox],
            ),
            (
                "IMAP: archived, with my reply in Sent",
                &[MailboxRole::Archive, MailboxRole::Sent],
            ),
        ];
        let archive = for_role(MailboxRole::Archive);
        for (case, roles) in cases {
            let thread = summary(|s| s.mailboxes = set(roles));
            let listed = archive.fit(&mail_domain::filter::MatchCtx {
                summary: &thread,
                corpus: None,
                folders: &[],
                sizes: &[],
                via: &[],
                cc: &[],
                vips: &[],
                attachments: &[],
                now,
            });
            if !listed {
                continue;
            }
            let offered = allowed_actions(&thread);
            assert!(!offered.contains(&OpKind::Archive), "{case}: {offered:?}");
            assert!(offered.contains(&OpKind::Restore), "{case}: {offered:?}");
        }
    }

    /// Every two-sided action against both of its states, in every place: exactly one side is
    /// offered, and it is named by the conversation's state.
    #[test]
    fn every_pair_is_offered_by_the_side_the_conversation_is_not_on() {
        use MailboxRole::*;
        let now = mail_domain::testing::now();
        // Where the conversation's messages are, and the sides of Archive / Move to Inbox,
        // Spam / Not Spam and Trash it is offered there.
        type Place<'a> = (&'a str, &'a [MailboxRole], &'a [Say]);
        let places: &[Place] = &[
            (
                "in the inbox",
                &[Inbox],
                &[Say::Archive, Say::Spam, Say::Trash],
            ),
            (
                "Gmail: in the inbox, its All Mail copy filed as Archive",
                &[Inbox, Archive],
                &[Say::Archive, Say::Spam, Say::Trash],
            ),
            (
                "Gmail: archived, in All Mail alone",
                &[Archive],
                &[Say::MoveToInbox, Say::Spam, Say::Trash],
            ),
            (
                "IMAP: in the Archive folder, with my reply in Sent",
                &[Archive, Sent],
                &[Say::MoveToInbox, Say::Spam, Say::Trash],
            ),
            (
                "IMAP: a reply came into an archived conversation",
                &[Archive, Inbox],
                &[Say::Archive, Say::Spam, Say::Trash],
            ),
            ("in Spam", &[Spam], &[Say::NotSpam, Say::Trash]),
            ("in Trash", &[Trash], &[Say::MoveToInbox, Say::Spam]),
            (
                "one message trashed out of an archived conversation",
                &[Archive, Trash],
                &[Say::MoveToInbox, Say::Spam],
            ),
            ("only my own mail, in Sent", &[Sent], &[Say::Trash]),
        ];
        let removal = [
            Say::Archive,
            Say::MoveToInbox,
            Say::NotSpam,
            Say::Spam,
            Say::Trash,
        ];
        // The conversation's own state, and the side of read, star, pin, mute, snooze and the
        // follow-up it is offered.
        type State<'a> = (&'a str, fn(&mut ThreadSummary), [Say; 6]);
        let states: &[State] = &[
            (
                "unread, nothing set",
                |_| {},
                [
                    Say::MarkRead,
                    Say::Star,
                    Say::Pin,
                    Say::Mute,
                    Say::Snooze,
                    Say::Remind,
                ],
            ),
            (
                "read, starred, pinned, muted, snoozed and waiting on a reply",
                |s| {
                    s.read = ReadState::Read;
                    s.star = Star::Starred;
                    s.pin = Pin::Rank(1);
                    s.mute = Mute::Muted;
                    s.snooze = Snooze::Until(Timestamp::from_second(1_700_100_000).unwrap());
                    s.follow_up = FollowUp::Until {
                        at: Timestamp::from_second(1_700_100_000).unwrap(),
                        set: Timestamp::from_second(1_600_000_000).unwrap(),
                    };
                },
                [
                    Say::MarkUnread,
                    Say::Unstar,
                    Say::Unpin,
                    Say::Unmute,
                    Say::Unsnooze,
                    Say::StopReminding,
                ],
            ),
            (
                "its snooze come due, its reminder come back",
                |s| {
                    s.snooze = Snooze::Until(Timestamp::from_second(1_600_000_000).unwrap());
                    s.follow_up = FollowUp::Returned {
                        at: Timestamp::from_second(1_600_000_000).unwrap(),
                        set: Timestamp::from_second(1_500_000_000).unwrap(),
                    };
                },
                [
                    Say::MarkRead,
                    Say::Star,
                    Say::Pin,
                    Say::Mute,
                    Say::Snooze,
                    Say::StopReminding,
                ],
            ),
        ];
        for (place, roles, sides) in places {
            for (state, tweak, wanted) in states {
                let thread = summary(|s| {
                    s.mailboxes = roles
                        .iter()
                        .fold(MailboxSet::empty(), |set, role| set.with(*role));
                    tweak(s);
                });
                let said: Vec<Say> = allowed_actions(&thread)
                    .into_iter()
                    .map(|kind| says(kind, &thread, now))
                    .collect();
                let removed: Vec<Say> = said
                    .iter()
                    .copied()
                    .filter(|say| removal.contains(say))
                    .collect();
                // A reminder that came back shows it in the inbox, for the reply in Sent.
                let brought_back =
                    roles.contains(&Sent) && matches!(thread.follow_up, FollowUp::Returned { .. });
                let mut sides = sides.to_vec();
                if brought_back {
                    sides.retain(|say| *say != Say::MoveToInbox);
                    sides.insert(0, Say::Archive);
                }
                assert_eq!(removed, sides, "{place}, {state}");
                let kept: Vec<Say> = said
                    .iter()
                    .copied()
                    .filter(|say| !removal.contains(say))
                    .collect();
                let mut want = wanted.to_vec();
                want.extend([Say::Label, Say::Forward]);
                assert_eq!(kept, want, "{place}, {state}");
            }
        }
    }

    #[test]
    fn a_way_out_of_a_state_is_one_pick_and_the_way_in_opens_its_times() {
        let now = mail_domain::testing::now();
        let soon = Timestamp::from_second(1_700_100_000).unwrap();
        let fresh = summary(|_| {});
        let snoozed = summary(|s| s.snooze = Snooze::Until(soon));
        let reminding = summary(|s| s.follow_up = FollowUp::Until { at: soon, set: now });
        assert_eq!(turns_off(OpKind::Snooze, &fresh, now), None);
        assert_eq!(turns_off(OpKind::FollowUp, &fresh, now), None);
        assert_eq!(
            turns_off(OpKind::Snooze, &snoozed, now),
            Some(Op::SetSnooze(Snooze::Inactive))
        );
        assert_eq!(
            turns_off(OpKind::FollowUp, &reminding, now),
            Some(Op::SetFollowUp(FollowUp::Inactive))
        );
        // Due, it is back: offered Snooze again, which asks when.
        assert_eq!(turns_off(OpKind::Snooze, &snoozed, soon), None);
    }

    #[test]
    fn a_selection_is_offered_not_spam_only_when_all_of_it_is_spam() {
        let now = mail_domain::testing::now();
        let spam = summary(|s| s.mailboxes = MailboxSet::only(MailboxRole::Spam));
        let archived = summary(|s| s.mailboxes = MailboxSet::only(MailboxRole::Archive));
        let inbox = summary(|_| {});
        let restore = |all: &[ThreadSummary]| says_for_all(OpKind::Restore, all, now);
        assert_eq!(restore(&[spam.clone(), inbox.clone()]), Some(Say::NotSpam));
        assert_eq!(restore(&[spam, archived.clone()]), Some(Say::MoveToInbox));
        assert_eq!(restore(&[archived]), Some(Say::MoveToInbox));
        assert_eq!(restore(&[inbox]), None);
    }

    fn message(n: i64) -> Message {
        Message {
            id: MessageId::generate(),
            thread: ThreadId::generate(),
            account: new_account_id(),
            key: MessageKey::Rfc(
                mail_domain::RfcMessageId::parse(&format!("m{n}@example.test")).unwrap(),
            ),
            date: Timestamp::from_second(1_700_000_000 + n).unwrap(),
            from: Some(Address {
                name: None,
                email: format!("s{n}@example.test").parse().unwrap(),
            }),
            reply_to: Vec::new(),
            to: Vec::new(),
            cc: Vec::new(),
            bcc: Vec::new(),
            subject: format!("subject {n}"),
            in_reply_to: None,
            references: Vec::new(),
            rfc_message_id: mail_domain::RfcMessageId::parse(&format!("m{n}@example.test")),
            read: ReadState::Unread,
            star: Star::Unstarred,
            flag: mail_domain::Hue::Red,
            marks: Default::default(),
            mailbox: MailboxRole::Inbox,
            labels: Vec::new(),
            body: Body::Absent,
            attachments: Vec::new(),
        }
    }

    #[test]
    fn reply_target_is_the_newest_or_none() {
        // Replying to the root quotes a conversation's opening line back at someone who has
        // since sent four more, and threads the reply above everything they last read. An empty
        // thread is reachable: the messages are loaded one by one and any of them can fail to
        // read.
        let cases: [(&str, &[i64], Option<&str>); 2] = [
            (
                "the newest, out of order",
                &[0, 300, 100],
                Some("subject 300"),
            ),
            ("an empty thread", &[], None),
        ];
        for (name, dates, want) in cases {
            let messages: Vec<Message> = dates.iter().map(|n| message(*n)).collect();
            let got = reply_target(&messages).map(|target| target.subject.as_str());
            assert_eq!(got, want, "{name}");
        }
    }

    #[test]
    fn a_message_in_trash_is_shown_only_in_trash_or_when_nothing_else_is() {
        let filed = |n: i64, mailbox| Message {
            mailbox,
            ..message(n)
        };
        let mixed = vec![filed(0, MailboxRole::Inbox), filed(100, MailboxRole::Trash)];
        let binned = vec![filed(0, MailboxRole::Trash)];
        let cases = [
            ("left out of the inbox", &mixed, None, vec![true, false]),
            (
                "left out of the archive",
                &mixed,
                Some(MailboxRole::Archive),
                vec![true, false],
            ),
            (
                "shown in Trash",
                &mixed,
                Some(MailboxRole::Trash),
                vec![true, true],
            ),
            ("all there is", &binned, None, vec![true]),
        ];
        for (name, messages, place, want) in cases {
            let got: Vec<bool> = messages
                .iter()
                .map(|message| shown_in(message, messages, place))
                .collect();
            assert_eq!(got, want, "{name}");
        }
        assert_eq!(
            reply_target(&mixed).map(|m| m.id),
            Some(mixed[0].id),
            "the newest is in Trash"
        );
        assert_eq!(reply_target(&binned).map(|m| m.id), Some(binned[0].id));
    }

    #[test]
    fn mute_turns_by_what_the_conversations_are() {
        let unmuted = summary(|_| {});
        let muted = summary(|s| s.mute = Mute::Muted);
        assert_eq!(mute_op(&unmuted), Op::SetMute(Mute::Muted));
        assert_eq!(mute_op(&muted), Op::SetMute(Mute::Unmuted));
        // One mute for a selection: unmute only when every one is muted, and never for none.
        assert_eq!(mute_for_all(&[]), Mute::Muted);
        assert_eq!(mute_for_all(&[muted.clone(), muted.clone()]), Mute::Unmuted);
        assert_eq!(mute_for_all(&[muted, unmuted]), Mute::Muted);
    }

    #[test]
    fn labels_on_the_conversation_come_first_then_by_name() {
        let (travel, bills, alpha) = (
            LabelId::generate(),
            LabelId::generate(),
            LabelId::generate(),
        );
        let known = vec![
            ("travel".to_owned(), travel),
            ("Bills".to_owned(), bills),
            ("alpha".to_owned(), alpha),
        ];
        let thread = summary(|s| s.labels = vec![travel]);
        let menu = label_choices(&known, &thread);
        let order: Vec<&str> = menu.iter().map(|choice| choice.name.as_str()).collect();
        assert_eq!(order, ["travel", "alpha", "Bills"]);
        assert_eq!(menu[0].toggled(), Membership::Out);
    }

    #[test]
    fn the_places_offer_somewhere_to_find_a_snoozed_conversation() {
        // Otherwise snoozing is a way to lose mail.
        let places = default_places();
        let snoozed = places
            .iter()
            .find(|p| p.id == PlaceId::Own(OwnPlace::Snoozed))
            .expect("no Snoozed place");
        assert_eq!(snoozed.source, Source::Mail(pending_snooze()));
    }

    /// The VIPs place lists the VIPs' conversations, built again as they change, and is known by
    /// its id whoever they are; a label called VIPs is not it.
    #[test]
    fn the_vips_place_lists_the_vips_and_keeps_its_id() {
        let label = LabelId::generate();
        let vips = Vips::new(["dana@example.test".parse().unwrap()]);
        let places = places_with(&[("VIPs".to_owned(), label)], &[], &[], &vips);
        let ours: Vec<&Place> = places.iter().filter(|place| is_vips(place)).collect();
        assert_eq!(ours.len(), 1, "{places:?}");
        assert_eq!(ours[0].source, Source::Mail(vips.filter()));
        assert_eq!(
            places.iter().position(is_vips),
            default_places().iter().position(is_vips),
            "the VIPs move no place"
        );
        assert_eq!(
            find_place(&places, &ours[0].id),
            places.iter().position(is_vips)
        );
        assert_eq!(
            unread_filter(&ours[0].source),
            Some(unread_in(without_bins(vips.filter())))
        );
    }

    /// `is:kept` finds what is starred and what is pinned, together, and nothing else.
    #[test]
    fn kept_finds_starred_and_pinned_conversations() {
        let now = mail_domain::testing::now();
        let kept = crate::mailbox_filter::kept_filter();
        type Case = (&'static str, fn(&mut ThreadSummary), bool);
        let cases: [Case; 4] = [
            ("starred", |s| s.star = Star::Starred, true),
            ("pinned", |s| s.pin = Pin::Rank(1), true),
            (
                "starred and pinned",
                |s| {
                    s.star = Star::Starred;
                    s.pin = Pin::Rank(1);
                },
                true,
            ),
            ("neither", |_| {}, false),
        ];
        for (case, tweak, listed) in cases {
            let thread = summary(tweak);
            let fits = kept.fit(&mail_domain::filter::MatchCtx {
                summary: &thread,
                corpus: None,
                folders: &[],
                sizes: &[],
                via: &[],
                cc: &[],
                vips: &[],
                attachments: &[],
                now,
            });
            assert_eq!(fits, listed, "{case}");
        }
    }

    /// A label called Archive is not the Archive place: each is remembered by its own id and
    /// found again by it, and the id of a label that is gone finds nothing.
    #[test]
    fn a_label_called_archive_is_not_the_archive_place() {
        let label = LabelId::generate();
        let places = places_with(&[("Archive".to_owned(), label)], &[], &[], &Vips::default());
        let theirs = find_place(&places, &PlaceId::Label(label)).expect("the label's place");
        let ours = find_place(&places, &PlaceId::Own(OwnPlace::Archive)).expect("Archive");
        assert_ne!(theirs, ours);
        assert_eq!(places[theirs].source, Source::Mail(Filter::HasLabel(label)));
        assert_eq!(
            places[ours].source,
            Source::Mail(for_role(MailboxRole::Archive))
        );
        assert_eq!(places[theirs].name, "Archive");
        assert_eq!(
            find_place(&places, &PlaceId::Label(LabelId::generate())),
            None
        );
    }

    /// Every place is found again by its id: an own place, a label, a folder and a saved view.
    #[test]
    fn find_place_finds_each_place_by_its_id() {
        let label = LabelId::generate();
        let mailbox = MailboxRef {
            account: mail_domain::id::new_account_id(),
            path: "Work/2026".to_owned(),
        };
        let view = crate::saved_search::Draft::from_search("is:unread")
            .build(
                &crate::query::Known {
                    labels: &[],
                    accounts: &[],
                },
                &jiff::tz::TimeZone::UTC,
            )
            .unwrap();
        let places = places_with(
            &[("Trips".to_owned(), label)],
            &[("2026".to_owned(), mailbox.clone())],
            std::slice::from_ref(&view),
            &Vips::default(),
        );
        for (at, place) in places.iter().enumerate() {
            assert_eq!(find_place(&places, &place.id), Some(at), "{}", place.id);
        }
        assert_eq!(
            places[find_place(&places, &PlaceId::Folder(mailbox)).unwrap()].name,
            "2026"
        );
        assert_eq!(
            places[find_place(&places, &PlaceId::View(view.id)).unwrap()].name,
            view.name
        );
    }

    /// Organise by Conversation is kept per place: a saved view's in the view, any other mail
    /// place's by its id among the window's exceptions; a place that lists no mail by a filter
    /// is never offered it.
    #[test]
    fn threading_is_kept_per_place() {
        let places = default_places();
        let named = |own: OwnPlace| {
            places
                .iter()
                .find(|p| p.id == PlaceId::Own(own))
                .unwrap()
                .clone()
        };
        let (inbox, sent, waiting) = (
            named(OwnPlace::Inbox),
            named(OwnPlace::Sent),
            named(OwnPlace::Waiting),
        );
        let single = kept_single(&[], &inbox, Threading::Single);
        assert_eq!(single, [PlaceId::INBOX]);
        assert_eq!(threading_of(&inbox, &single), Threading::Single);
        assert_eq!(
            threading_of(&sent, &single),
            Threading::Threaded,
            "another place keeps conversations"
        );
        assert_eq!(
            kept_single(&single, &inbox, Threading::Single),
            single,
            "kept once"
        );
        assert!(kept_single(&single, &inbox, Threading::Threaded).is_empty());

        assert!(!organises(&waiting));
        let all = kept_single(&[], &waiting, Threading::Single);
        assert_eq!(threading_of(&waiting, &all), Threading::Threaded);

        let mut view = crate::saved_search::Draft::from_search("is:unread");
        view.threading = Threading::Single;
        let view = view
            .build(
                &crate::query::Known {
                    labels: &[],
                    accounts: &[],
                },
                &jiff::tz::TimeZone::UTC,
            )
            .unwrap();
        let place = saved_place(&view);
        assert!(organises(&place));
        assert_eq!(
            threading_of(&place, &[]),
            Threading::Single,
            "a view's own, not the window's"
        );
    }
}

#[cfg(test)]
mod unread_filter_tests {
    use super::*;

    #[test]
    fn a_mail_place_counts_its_unread_threads() {
        let inbox = Source::Mail(Filter::InMailbox(MailboxRole::Inbox));
        match unread_filter(&inbox) {
            Some(Filter::And(clauses)) => {
                assert!(clauses.contains(&Filter::InMailbox(MailboxRole::Inbox)));
                assert!(
                    clauses.contains(&Filter::Read(ReadState::Unread)),
                    "the unread count counted every thread, not the unread ones: {clauses:?}"
                );
            }
            other => panic!("expected a conjunction, got {other:?}"),
        }
    }

    #[test]
    fn every_mail_place_gets_one_including_archive() {
        // A filter rule can file an unread message straight into Archive. A countless Archive is
        // then a message the user never finds out about.
        for place in default_places() {
            match &place.source {
                Source::Mail(_) | Source::Saved(_) => assert!(
                    unread_filter(&place.source).is_some(),
                    "{} has no unread count",
                    place.id
                ),
                // The user wrote the last word in each of them: nothing there is unread news.
                // "3 unread drafts" is not a thing: a draft did not arrive and nobody failed to
                // read it.
                Source::Drafts | Source::Waiting | Source::History | Source::Scheduled => {
                    assert_eq!(
                        unread_filter(&place.source),
                        None,
                        "{} has a unread count",
                        place.id
                    )
                }
            }
        }
    }
}
