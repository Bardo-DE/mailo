//! A row's menu: every action the row has, in one list a person asks for.
//!
//! The row draws no action buttons. A button that sits where the pointer rests is pressed by a
//! click that meant to open the conversation, and an archive or a trash nobody asked for is
//! worse than one more click for the one they did. So the actions live here, opened by a right
//! click at the pointer, and a click on the row only ever opens it.
//!
//! A conversation's menu is fixed: about ten rows, built from the conversation's own state and
//! nothing else, so it is the same in every place and every search that lists the conversation.
//! The quieter actions (Mute, Mark as Spam, a window of its own, Print, Download) are the reader's
//! ⋯ alone. A draft's holds Delete Draft, or for one held to leave at a
//! time, Cancel Sending ([`draft_rows`]).
//!
//! The rows are data ([`groups`], [`rows`]) and pure, so what the menu lists is a table test;
//! every pick goes back through the row's own `press`, so a pick on a picked row still acts on
//! the whole selection, takes the keyboard back first, asks before deleting
//! forever, and lands on the undo stack like any other op.

use crate::row_act::{Pressed, op_icon};
use dioxus::prelude::*;
use jiff::Timestamp;
use mail_core::client::conversation::{offers, says};
use mail_domain::{Hue, MailboxRole, OpKind, ReadState, Star, ThreadSummary};
use mail_ui_model::copy::menus;
use ui_components::components::menus::item::item::{MenuImage, MenuItem};
use ui_components::host::measure::MountedRef;
use ui_components::prelude::*;
use ui_components::root::common::Common;
use ui_components::style::tokens::system_hue::SystemHue;

/// A row of the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    /// One of the row's actions, as the old strip pressed it.
    Press(Pressed),
    /// Download: the conversation's messages as the server sent them, an `.eml` each, into the
    /// downloads directory. The reader's ⋯ only.
    Download,
    /// Save Attachments…: the files of the message the reader means, into a folder asked for.
    /// The reader's ⋯ only, and only while that message has files ([`with_files`]).
    SaveFiles,
    /// Show Message in Light: one message in its sender's colours. The reader's ⋯ only, in a
    /// dark window, while the message is drawn dark ([`with_lightness`]).
    ShowLight,
    /// Show Message in Dark: the way back.
    ShowDark,
    /// Print…: its ways to print, a further menu. The reader's ⋯ only.
    Print,
    /// View: the peek modes and a window of its own, a further menu. The reader's ⋯ only, and
    /// only in the pane.
    View,
    /// Unsubscribe…: the popover that says what leaving the list will do. The reader's ⋯ only,
    /// and only while the conversation offers a way out.
    Unsubscribe,
    /// Report Phishing…: Junk, a mark and `$Phishing`, asked about first. The reader's ⋯ only.
    ReportPhishing,
    /// Block Sender: a rule that files the sender's mail in Spam, and this conversation there
    /// now. The reader's ⋯ only, beside Mark as Spam.
    BlockSender,
    /// Block @domain: everyone at the sender's domain. Under Block Sender, where that domain can
    /// be blocked.
    BlockDomain,
    /// A new rule about the sender's mail, in Settings.
    MakeRule,
    /// Show All Headers: the newest message's header lines as they came, in a sheet. The reader's
    /// ⋯ only.
    Headers,
    /// View Source: the newest message whole as it came, in a sheet. The reader's ⋯ only.
    Source,
    /// Delete Draft, with an undo. A draft's row only.
    DeleteDraft,
    /// Cancel Sending: a message held for its time goes back to being a draft. Its row only.
    CancelSending,
    /// Reply to List: an answer at the list's own address. The reader's ⋯ only, and only while
    /// the newest message names one (`List-Post`).
    ReplyList,
    /// Redirect…: the newest message, unchanged, to someone else, asked for in a field. The
    /// reader's ⋯ only.
    Redirect,
    /// Edit as New (Send Again, for a conversation only in Sent): a new message filled in from
    /// the newest. The reader's ⋯ only.
    Again,
    /// Add to VIPs or Remove from VIPs, for the conversation's sender: the row's last row, named
    /// by the row, which knows the VIPs ([`crate::vip::menu_words`]).
    Vip,
    /// Remove from History: a row's last row in History, named by the row.
    Forget,
    /// Flag ▸: the seven colours and Clear Flag, a submenu ([`flag_rows`]). Never picked itself:
    /// its rows are [`Pressed::Flag`].
    Flags,
}

fn op(kind: OpKind) -> Pick {
    Pick::Press(Pressed::Op(kind))
}

/// The menu for `summary`, a rule between each group, in the Mac's order: answer it; mark it;
/// put it off, be reminded of it, file it away or copy it elsewhere; take it out of the list.
///
/// Each pair is on the side the conversation needs: Mark as Read or Unread, Star or Unstar, Pin
/// or Unpin. Flag ▸ beside them picks the flag's colour. Archive is Move to Inbox (Not Spam in
/// Spam) once the conversation is out of the inbox, and nothing in a place mail is only filed in,
/// as Sent. Move to Trash is Delete Forever… for a conversation already in Trash, which asks
/// first.
pub fn groups(summary: &ThreadSummary) -> Vec<Vec<Pick>> {
    let read = match summary.read {
        ReadState::Unread => OpKind::MarkRead,
        ReadState::Read => OpKind::MarkUnread,
    };
    let star = match summary.star {
        Star::Unstarred => OpKind::Star,
        Star::Starred => OpKind::Unstar,
    };
    let file = [OpKind::Archive, OpKind::Restore]
        .into_iter()
        .find(|kind| offers(summary, *kind));
    let bin = if offers(summary, OpKind::Trash) {
        OpKind::Trash
    } else {
        OpKind::Destroy
    };
    vec![
        vec![op(OpKind::Reply), op(OpKind::ReplyAll), op(OpKind::Forward)],
        vec![op(read), op(star), Pick::Flags, op(OpKind::Pin)],
        vec![
            op(OpKind::Snooze),
            op(OpKind::FollowUp),
            op(OpKind::AddLabel),
            Pick::Press(Pressed::MoveTo),
            Pick::Press(Pressed::CopyTo),
        ],
        file.into_iter().chain([bin]).map(op).collect(),
    ]
}

/// Whom the reader's ⋯ can block for a conversation
/// (`mail_core::rules::block::who_to_block` and `domain_to_block`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blockable {
    /// Every message is the user's own.
    Nobody,
    /// The sender alone: anyone may have an address at their domain, or the user has one there.
    Sender,
    SenderAndDomain,
}

/// The open conversation's ⋯ in the reader: the row's menu without what the reader's toolbar
/// already holds (`toolbar`, its Reply, Archive and Delete), with the quieter actions that are
/// the reader's alone (Reply to List after Reply All where the list names its address (`list`),
/// Redirect… and Edit as New after Forward, Mute beside Pin, Mark as Spam and Block Sender where
/// the conversation can be), View first where the reader is a pane (`view`), Unsubscribe… with
/// what takes the conversation away while its list offers a way out (`leave`), Print and
/// Download, and last the message as it came: Show All Headers and View Source. Block Sender and
/// Block @domain are there only where `block` says there is someone to block.
pub fn reader_groups(
    summary: &ThreadSummary,
    toolbar: &[OpKind],
    view: bool,
    (leave, list, block): (bool, bool, Blockable),
) -> Vec<Vec<Pick>> {
    let mut picks = groups(summary);
    if list {
        picks[0].insert(2, Pick::ReplyList);
    }
    picks[0].extend([Pick::Redirect, Pick::Again]);
    picks[1].push(op(OpKind::Mute));
    if offers(summary, OpKind::Spam) {
        picks[3].push(op(OpKind::Spam));
        picks[3].push(Pick::ReportPhishing);
        match block {
            Blockable::Nobody => {}
            Blockable::Sender => picks[3].push(Pick::BlockSender),
            Blockable::SenderAndDomain => picks[3].extend([Pick::BlockSender, Pick::BlockDomain]),
        }
    }
    // Whoever can be blocked can have a rule: with what else sorts the conversation.
    if block != Blockable::Nobody {
        picks[2].push(Pick::MakeRule);
    }
    if leave {
        picks[3].push(Pick::Unsubscribe);
    }
    let open = view.then(|| vec![Pick::View]);
    open.into_iter()
        .chain(picks.into_iter().map(|group| {
            group
                .into_iter()
                .filter(|pick| match pick {
                    Pick::Press(Pressed::Op(kind)) => !toolbar.contains(kind),
                    _ => true,
                })
                .collect::<Vec<_>>()
        }))
        .filter(|group| !group.is_empty())
        .chain([
            vec![Pick::Print, Pick::Download],
            vec![Pick::Headers, Pick::Source],
        ])
        .collect()
}

/// `groups`, the reader's ⋯, with Save Attachments… after Download: the files of the message the
/// reader means are saved from the menu as well as from their tiles, which a right click or the
/// pointer alone reach.
pub fn with_files(mut groups: Vec<Vec<Pick>>) -> Vec<Vec<Pick>> {
    if let Some(group) = groups
        .iter_mut()
        .find(|group| group.contains(&Pick::Download))
    {
        let after = group
            .iter()
            .position(|pick| *pick == Pick::Download)
            .map_or(group.len(), |at| at + 1);
        group.insert(after, Pick::SaveFiles);
    }
    groups
}

/// `groups`, the reader's ⋯, with `pick` ([`Pick::ShowLight`] or [`Pick::ShowDark`]) ahead of
/// Print….
pub fn with_lightness(mut groups: Vec<Vec<Pick>>, pick: Pick) -> Vec<Vec<Pick>> {
    if let Some(group) = groups.iter_mut().find(|group| group.contains(&Pick::Print)) {
        group.insert(0, pick);
    }
    groups
}

/// What a row is called: the side of its action the conversation is offered
/// ([`mail_core::client::conversation::says`]), so an archived one says Move to Inbox and a pinned one Unpin. One
/// that opens a further menu or a sheet ends in "…", as the Mac's do.
pub fn name(pick: Pick, summary: &ThreadSummary, now: Timestamp) -> &'static str {
    match pick {
        Pick::Download => menus::DOWNLOAD,
        Pick::SaveFiles => menus::SAVE_ATTACHMENTS,
        Pick::ShowLight => menus::SHOW_IN_LIGHT,
        Pick::ShowDark => menus::SHOW_IN_DARK,
        Pick::Print => menus::PRINT,
        Pick::View => menus::VIEW,
        Pick::Unsubscribe => menus::UNSUBSCRIBE,
        Pick::ReportPhishing => menus::REPORT_PHISHING,
        Pick::BlockSender => menus::BLOCK_SENDER,
        Pick::BlockDomain => menus::BLOCK_DOMAIN,
        Pick::MakeRule => menus::MAKE_A_RULE,
        Pick::Headers => menus::SHOW_ALL_HEADERS,
        Pick::Source => menus::VIEW_SOURCE,
        Pick::DeleteDraft => menus::DELETE_DRAFT,
        Pick::CancelSending => menus::CANCEL_SENDING,
        Pick::ReplyList => menus::REPLY_TO_LIST,
        Pick::Redirect => menus::REDIRECT,
        Pick::Again => again(summary),
        Pick::Vip => menus::ADD_TO_VIPS,
        Pick::Forget => menus::REMOVE_FROM_HISTORY,
        Pick::Flags => menus::FLAG,
        Pick::Press(Pressed::Flag(Some(hue))) => menus::hue(hue),
        Pick::Press(Pressed::Flag(None)) => menus::CLEAR_FLAG,
        Pick::Press(Pressed::MoveTo) => menus::MOVE_TO,
        Pick::Press(Pressed::CopyTo) => menus::COPY_TO,
        Pick::Press(Pressed::Op(kind)) => menus::offered(says(kind, summary, now)),
    }
}

/// Edit as New, or Send Again for a conversation that is only in Sent: there the new message is
/// the old one going out again.
pub fn again(summary: &ThreadSummary) -> &'static str {
    if summary.mailboxes == mail_domain::MailboxSet::only(MailboxRole::Sent) {
        menus::SEND_AGAIN
    } else {
        menus::EDIT_AS_NEW
    }
}

fn icon(pick: Pick) -> Icon {
    match pick {
        Pick::ReplyList => Icon::Group,
        Pick::Redirect => Icon::ArrowUpRight,
        Pick::Again => Icon::FilePen,
        Pick::Download => Icon::Download,
        Pick::SaveFiles => Icon::Paperclip,
        Pick::ShowLight => Icon::Sun,
        Pick::ShowDark => Icon::Moon,
        Pick::Print => Icon::Printer,
        Pick::View => Icon::Panel,
        Pick::Unsubscribe => Icon::LogOut,
        Pick::ReportPhishing => Icon::TriangleAlert,
        Pick::BlockSender | Pick::BlockDomain => Icon::Hand,
        Pick::MakeRule => Icon::Switches,
        Pick::Headers => Icon::ListTree,
        Pick::Source => Icon::FileCode,
        Pick::DeleteDraft => Icon::Trash,
        Pick::CancelSending => Icon::X,
        Pick::Vip => crate::vip::GLYPH,
        Pick::Forget => Icon::X,
        Pick::Flags | Pick::Press(Pressed::Flag(_)) => Icon::Star,
        Pick::Press(Pressed::MoveTo) => Icon::FolderInput,
        Pick::Press(Pressed::CopyTo) => Icon::Copy,
        Pick::Press(Pressed::Op(kind)) => op_icon(kind),
    }
}

/// the UI kit's dot for a flag's colour: the tag colour of the same name.
pub fn swatch(hue: Hue) -> SystemHue {
    match hue {
        Hue::Red => SystemHue::Red,
        Hue::Orange => SystemHue::Orange,
        Hue::Yellow => SystemHue::Yellow,
        Hue::Green => SystemHue::Green,
        Hue::Blue => SystemHue::Blue,
        Hue::Purple => SystemHue::Purple,
        Hue::Gray => SystemHue::Gray,
    }
}

/// The Flag submenu for `summary`: Apple Mail's seven colours, the one it wears checked, then
/// Clear Flag while it is flagged.
pub(crate) fn flag_rows(summary: &ThreadSummary) -> Vec<MenuItem<Pick>> {
    let worn = (summary.star == Star::Starred).then_some(summary.flag);
    let mut out: Vec<MenuItem<Pick>> = Hue::ALL
        .into_iter()
        .map(|hue| {
            let row = MenuItem::new(Pick::Press(Pressed::Flag(Some(hue))), menus::hue(hue))
                .with_image(MenuImage::Swatch(swatch(hue)));
            if worn == Some(hue) {
                row.with_check(Check::On)
            } else {
                row
            }
        })
        .collect();
    if worn.is_some() {
        let clear = Pick::Press(Pressed::Flag(None));
        out.push(MenuItem::Separator);
        out.push(MenuItem::new(clear, menus::CLEAR_FLAG));
    }
    out
}

/// The groups as the UI kit's menu rows, a rule between each group, named for `summary` at `now`.
pub fn rows(groups: &[Vec<Pick>], summary: &ThreadSummary, now: Timestamp) -> Vec<MenuItem<Pick>> {
    let mut out = Vec::new();
    for (n, group) in groups.iter().enumerate() {
        if n > 0 {
            out.push(MenuItem::Separator);
        }
        for pick in group {
            if *pick == Pick::Flags {
                out.push(MenuItem::Submenu {
                    title: menus::FLAG.to_owned(),
                    // The colour it wears, red while it wears none: Star's glyph is Star's.
                    image: Some(MenuImage::Swatch(swatch(summary.flag))),
                    availability: Availability::Enabled,
                    children: flag_rows(summary),
                });
                continue;
            }
            out.push(
                MenuItem::new(*pick, name(*pick, summary, now))
                    .with_image(MenuImage::Icon(icon(*pick))),
            );
        }
    }
    out
}

/// [`rows`], with Block Sender naming `blocking`, the address it blocks, and Block @domain naming
/// `domain`.
pub fn rows_blocking(
    groups: &[Vec<Pick>],
    summary: &ThreadSummary,
    now: Timestamp,
    blocking: Option<&str>,
    domain: Option<&str>,
) -> Vec<MenuItem<Pick>> {
    let mut out = rows(groups, summary, now);
    for row in &mut out {
        if let MenuItem::Item { value, title, .. } = row {
            let named = match value {
                Pick::BlockSender => blocking,
                Pick::BlockDomain => domain,
                _ => None,
            };
            if let Some(named) = named {
                *title = menus::block_sender(named);
            }
        }
    }
    out
}

/// A draft's menu: Cancel Sending while it is `held` for a time, Delete Draft otherwise.
pub fn draft_rows(held: bool) -> Vec<MenuItem<Pick>> {
    let (pick, name) = if held {
        (Pick::CancelSending, menus::CANCEL_SENDING)
    } else {
        (Pick::DeleteDraft, menus::DELETE_DRAFT)
    };
    vec![MenuItem::new(pick, name).with_image(MenuImage::Icon(icon(pick)))]
}

/// The row's menu, a context menu at `at`, against the row's box `anchor` until a rect is known.
#[component]
pub fn RowMenu(
    at: Rect,
    anchor: Option<MountedRef>,
    subject: String,
    items: Vec<MenuItem<Pick>>,
    on_pick: EventHandler<Pick>,
    on_close: EventHandler<()>,
) -> Element {
    rsx! {
        Menu::<Pick> {
            placement: MenuPlacement::Context,
            anchor: crate::menu::anchor_for(anchor, Some(at)),
            items,
            common: Common {
                aria_label: Some(mail_ui_model::copy::aria::actions_for(&subject)),
                ..Common::default()
            },
            onpick: on_pick,
            onclose: on_close,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::Timestamp;
    use mail_ui_model::copy::menus as m;

    use mail_domain::*;

    fn now() -> Timestamp {
        jiff::Timestamp::from_second(1_700_000_000).unwrap()
    }

    fn summary(tweak: impl FnOnce(&mut ThreadSummary)) -> ThreadSummary {
        let mut s = ThreadSummary {
            from: Some(Address {
                name: None,
                email: "a@example.test".parse().unwrap(),
            }),
            last_date: now(),
            ..mail_domain::testing::summary()
        };
        tweak(&mut s);
        s
    }

    /// Menu rows by name, a rule as `-`.
    fn named(groups: &[Vec<Pick>], summary: &ThreadSummary) -> Vec<String> {
        rows(groups, summary, now())
            .into_iter()
            .map(|row| match row {
                MenuItem::Item { title, .. } | MenuItem::Submenu { title, .. } => title,
                _ => "-".to_owned(),
            })
            .collect()
    }

    fn names(summary: &ThreadSummary) -> Vec<String> {
        named(&groups(summary), summary)
    }

    #[test]
    fn the_menu_is_ten_rows_in_the_mac_s_order() {
        let inbox = summary(|_| {});
        let binned = summary(|s| {
            s.read = ReadState::Read;
            s.star = Star::Starred;
            s.mute = Mute::Muted;
            s.mailboxes = MailboxSet::only(MailboxRole::Trash);
        });
        let spam = summary(|s| s.mailboxes = MailboxSet::only(MailboxRole::Spam));
        let sent = summary(|s| s.mailboxes = MailboxSet::only(MailboxRole::Sent));
        /// A conversation, then the menu it gets.
        type Case<'a> = (&'a str, &'a ThreadSummary, Vec<&'a str>);
        let cases: Vec<Case> = vec![
            (
                "an unread inbox conversation",
                &inbox,
                vec![
                    m::REPLY,
                    m::REPLY_ALL,
                    m::FORWARD,
                    "-",
                    m::MARK_AS_READ,
                    m::STAR,
                    m::FLAG,
                    m::PIN,
                    "-",
                    m::SNOOZE,
                    m::REMIND,
                    m::LABEL,
                    m::MOVE_TO,
                    m::COPY_TO,
                    "-",
                    m::ARCHIVE,
                    m::MOVE_TO_TRASH,
                ],
            ),
            (
                "a read, starred, muted one in Trash",
                &binned,
                vec![
                    m::REPLY,
                    m::REPLY_ALL,
                    m::FORWARD,
                    "-",
                    m::MARK_AS_UNREAD,
                    m::UNSTAR,
                    m::FLAG,
                    m::PIN,
                    "-",
                    m::SNOOZE,
                    m::REMIND,
                    m::LABEL,
                    m::MOVE_TO,
                    m::COPY_TO,
                    "-",
                    m::MOVE_TO_INBOX,
                    m::DELETE_FOREVER,
                ],
            ),
            (
                "one in Spam",
                &spam,
                vec![
                    m::REPLY,
                    m::REPLY_ALL,
                    m::FORWARD,
                    "-",
                    m::MARK_AS_READ,
                    m::STAR,
                    m::FLAG,
                    m::PIN,
                    "-",
                    m::SNOOZE,
                    m::REMIND,
                    m::LABEL,
                    m::MOVE_TO,
                    m::COPY_TO,
                    "-",
                    m::NOT_SPAM,
                    m::MOVE_TO_TRASH,
                ],
            ),
            (
                "one only in Sent, which nothing archives",
                &sent,
                vec![
                    m::REPLY,
                    m::REPLY_ALL,
                    m::FORWARD,
                    "-",
                    m::MARK_AS_READ,
                    m::STAR,
                    m::FLAG,
                    m::PIN,
                    "-",
                    m::SNOOZE,
                    m::REMIND,
                    m::LABEL,
                    m::MOVE_TO,
                    m::COPY_TO,
                    "-",
                    m::MOVE_TO_TRASH,
                ],
            ),
        ];
        for (case, summary, want) in cases {
            assert_eq!(names(summary), want, "{case}");
        }
    }

    /// The owner's report: an archived conversation's menu offered Archive. It offers the way
    /// back, and every pair by the side the conversation is not on.
    #[test]
    fn an_archived_conversation_is_offered_move_to_inbox_and_not_archive() {
        let archived = summary(|s| {
            s.mailboxes = MailboxSet::only(MailboxRole::Archive);
            s.pin = mail_domain::Pin::Rank(1);
            s.snooze = Snooze::Until(jiff::Timestamp::from_second(1_800_000_000).unwrap());
        });
        let listed = names(&archived);
        for want in [m::MOVE_TO_INBOX, m::UNPIN, m::UNSNOOZE] {
            assert!(
                listed.iter().any(|row| row == want),
                "no {want} in {listed:?}"
            );
        }
        for not in [m::ARCHIVE, m::PIN, m::SNOOZE, m::NOT_SPAM] {
            assert!(!listed.iter().any(|row| row == not), "{not} in {listed:?}");
        }
    }

    #[test]
    fn the_readers_more_menu_leaves_out_what_its_toolbar_holds() {
        let read = summary(|s| s.read = ReadState::Read);
        let toolbar = [OpKind::Reply, OpKind::Archive, OpKind::Trash];
        assert_eq!(
            named(
                &reader_groups(&read, &toolbar, true, (false, false, Blockable::Sender)),
                &read
            ),
            [
                m::VIEW,
                "-",
                m::REPLY_ALL,
                m::FORWARD,
                m::REDIRECT,
                m::EDIT_AS_NEW,
                "-",
                m::MARK_AS_UNREAD,
                m::STAR,
                m::FLAG,
                m::PIN,
                m::MUTE,
                "-",
                m::SNOOZE,
                m::REMIND,
                m::LABEL,
                m::MOVE_TO,
                m::COPY_TO,
                m::MAKE_A_RULE,
                "-",
                m::MARK_AS_SPAM,
                m::REPORT_PHISHING,
                m::BLOCK_SENDER,
                "-",
                m::PRINT,
                m::DOWNLOAD,
                "-",
                m::SHOW_ALL_HEADERS,
                m::VIEW_SOURCE,
            ]
        );
    }

    /// Unsubscribe… is offered only while the list offers a way out, beside what else takes the
    /// conversation away, and never on a row's menu.
    #[test]
    fn the_readers_more_menu_offers_unsubscribe_only_when_there_is_a_way_out() {
        let read = summary(|s| s.read = ReadState::Read);
        let toolbar = [OpKind::Reply, OpKind::Archive, OpKind::Trash];
        let spam = Pick::Press(Pressed::Op(OpKind::Spam));
        let archive = Pick::Press(Pressed::Op(OpKind::Archive));
        let trash = Pick::Press(Pressed::Op(OpKind::Trash));
        // (case, what the toolbar holds, whether the list has a way out, the group Unsubscribe…
        // is in)
        type Case<'a> = (&'a str, &'a [OpKind], bool, Option<Vec<Pick>>);
        let cases: &[Case] = &[
            ("no way out", &toolbar, false, None),
            (
                "beside Mark as Spam",
                &toolbar,
                true,
                Some(vec![
                    spam,
                    Pick::ReportPhishing,
                    Pick::BlockSender,
                    Pick::Unsubscribe,
                ]),
            ),
            (
                "after Archive and Move to Trash where the toolbar has neither",
                &[],
                true,
                Some(vec![
                    archive,
                    trash,
                    spam,
                    Pick::ReportPhishing,
                    Pick::BlockSender,
                    Pick::Unsubscribe,
                ]),
            ),
        ];
        for (case, toolbar, leave, want) in cases {
            let groups = reader_groups(&read, toolbar, true, (*leave, false, Blockable::Sender));
            let found = groups
                .iter()
                .find(|group| group.contains(&Pick::Unsubscribe))
                .cloned();
            assert_eq!(found, *want, "{case}: {groups:?}");
            assert_eq!(
                groups.last().map(Vec::as_slice),
                Some(&[Pick::Headers, Pick::Source][..]),
                "{case}"
            );
        }
        let row = groups(&read);
        assert!(!row.iter().flatten().any(|pick| *pick == Pick::Unsubscribe));
        // Blocking is the reader's, as Mark as Spam is.
        assert!(!row.iter().flatten().any(|pick| *pick == Pick::BlockSender));
    }

    /// Block Sender is offered only with someone to block, and names them.
    #[test]
    fn block_sender_needs_someone_to_block_and_names_them() {
        let inbox = summary(|_| {});
        let has = |block: Blockable| {
            let groups = reader_groups(&inbox, &[], false, (false, false, block));
            let offers = |wanted| groups.iter().flatten().any(|pick| *pick == wanted);
            assert_eq!(
                offers(Pick::BlockSender),
                offers(Pick::MakeRule),
                "a rule is about the same sender"
            );
            offers(Pick::BlockSender)
        };
        assert!(has(Blockable::Sender));
        assert!(
            !has(Blockable::Nobody),
            "a conversation of the user's own mail has no one to block"
        );
        let groups = reader_groups(&inbox, &[], false, (false, false, Blockable::Sender));
        let items = rows_blocking(&groups, &inbox, now(), Some("pest@spam.example"), None);
        let titles: Vec<String> = items
            .into_iter()
            .filter_map(|row| match row {
                MenuItem::Item { title, .. } => Some(title),
                _ => None,
            })
            .collect();
        assert!(
            titles.contains(&"Block pest@spam.example".to_owned()),
            "{titles:?}"
        );
        assert!(!titles.contains(&m::BLOCK_SENDER.to_owned()), "{titles:?}");
    }

    /// Block @domain stands under Block Sender, and only where the domain can be blocked.
    #[test]
    fn block_domain_is_offered_only_for_a_domain_that_can_be_blocked() {
        let inbox = summary(|_| {});
        let titles = |block, domain| {
            let groups = reader_groups(&inbox, &[], false, (false, false, block));
            rows_blocking(&groups, &inbox, now(), Some("pest@spam.example"), domain)
                .into_iter()
                .filter_map(|row| match row {
                    MenuItem::Item { title, .. } => Some(title),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let both = titles(Blockable::SenderAndDomain, Some("@spam.example"));
        let at = both
            .iter()
            .position(|title| title == "Block pest@spam.example")
            .expect("Block Sender is there");
        assert_eq!(
            both.get(at + 1).map(String::as_str),
            Some("Block @spam.example")
        );
        let one = titles(Blockable::Sender, None);
        assert!(
            !one.iter().any(|title| title.starts_with("Block @")),
            "{one:?}"
        );
    }

    /// Reply to List follows Reply All only where the list names its address, and Redirect… and
    /// Edit as New follow Forward always; none is on a row's menu. A conversation only in Sent
    /// calls Edit as New Send Again.
    #[test]
    fn the_readers_more_menu_answers_a_list_and_passes_a_message_on() {
        let inbox = summary(|_| {});
        let toolbar = [OpKind::Reply];
        let reply_all = Pick::Press(Pressed::Op(OpKind::ReplyAll));
        let forward = Pick::Press(Pressed::Op(OpKind::Forward));
        let first = |list: bool| {
            reader_groups(&inbox, &toolbar, false, (false, list, Blockable::Sender))[0].clone()
        };
        assert_eq!(
            first(true),
            [
                reply_all,
                Pick::ReplyList,
                forward,
                Pick::Redirect,
                Pick::Again
            ]
        );
        assert_eq!(
            first(false),
            [reply_all, forward, Pick::Redirect, Pick::Again]
        );
        let row = groups(&inbox);
        for pick in [Pick::ReplyList, Pick::Redirect, Pick::Again] {
            assert!(
                !row.iter().flatten().any(|p| *p == pick),
                "{pick:?} on a row"
            );
        }
        let sent = summary(|s| s.mailboxes = MailboxSet::only(MailboxRole::Sent));
        assert_eq!(name(Pick::Again, &sent, now()), m::SEND_AGAIN);
        assert_eq!(name(Pick::Again, &inbox, now()), m::EDIT_AS_NEW);
    }

    #[test]
    fn save_attachments_follows_download_in_the_readers_menu_only_when_asked_for() {
        let inbox = summary(|_| {});
        let plain = reader_groups(&inbox, &[], false, (false, false, Blockable::Sender));
        assert!(!plain.iter().flatten().any(|pick| *pick == Pick::SaveFiles));
        let with = with_files(plain.clone());
        assert_eq!(
            with[with.len() - 2..],
            [
                vec![Pick::Print, Pick::Download, Pick::SaveFiles],
                vec![Pick::Headers, Pick::Source]
            ]
        );
        assert_eq!(name(Pick::SaveFiles, &inbox, now()), m::SAVE_ATTACHMENTS);
        assert!(
            !groups(&inbox)
                .iter()
                .flatten()
                .any(|pick| *pick == Pick::SaveFiles)
        );
    }

    /// Flag ▸ lists Apple Mail's seven colours, the worn one checked, and Clear Flag only while
    /// the conversation is flagged; each row presses its colour.
    #[test]
    fn the_flag_submenu_offers_the_seven_colours_and_clears_a_flag() {
        let worn = |rows: &[MenuItem<Pick>]| -> Vec<(String, bool)> {
            rows.iter()
                .map(|row| match row {
                    MenuItem::Item { title, check, .. } => {
                        (title.clone(), *check == Some(Check::On))
                    }
                    _ => ("-".to_owned(), false),
                })
                .collect()
        };
        let colours = |checked: Option<Hue>| -> Vec<(String, bool)> {
            Hue::ALL
                .into_iter()
                .map(|hue| (m::hue(hue).to_owned(), checked == Some(hue)))
                .collect()
        };
        let plain = summary(|_| {});
        assert_eq!(worn(&flag_rows(&plain)), colours(None));
        let orange = summary(|s| {
            s.star = Star::Starred;
            s.flag = Hue::Orange;
        });
        let mut want = colours(Some(Hue::Orange));
        want.push(("-".to_owned(), false));
        want.push((m::CLEAR_FLAG.to_owned(), false));
        assert_eq!(worn(&flag_rows(&orange)), want);
        let picks: Vec<Pick> = flag_rows(&orange)
            .into_iter()
            .filter_map(|row| match row {
                MenuItem::Item { value, .. } => Some(value),
                _ => None,
            })
            .collect();
        assert_eq!(picks[1], Pick::Press(Pressed::Flag(Some(Hue::Orange))));
        assert_eq!(picks.last(), Some(&Pick::Press(Pressed::Flag(None))));
        let submenu =
            rows(&groups(&orange), &orange, now())
                .into_iter()
                .find_map(|row| match row {
                    MenuItem::Submenu {
                        title, children, ..
                    } => Some((title, children)),
                    _ => None,
                });
        assert_eq!(submenu, Some((m::FLAG.to_owned(), flag_rows(&orange))));
    }

    #[test]
    fn no_row_is_listed_twice() {
        for conversation in [
            summary(|_| {}),
            summary(|s| s.mailboxes = MailboxSet::only(MailboxRole::Trash)),
        ] {
            let listed = named(
                &reader_groups(
                    &conversation,
                    &[],
                    true,
                    (true, true, Blockable::SenderAndDomain),
                ),
                &conversation,
            );
            let rows: Vec<&String> = listed.iter().filter(|name| *name != "-").collect();
            for row in &rows {
                assert_eq!(
                    rows.iter().filter(|other| *other == row).count(),
                    1,
                    "{row} twice in {listed:?}"
                );
            }
        }
    }
}
