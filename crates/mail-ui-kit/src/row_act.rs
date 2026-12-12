//! What a row's actions do once picked from its menu: the op, at once, over the selection
//! when the row is picked; or the menu, sheet or composer the op needs first.

use crate::motion::with_selection;
use crate::motion::{act_all, act_kind, act_kind_all};
use crate::ops::{Writes, composes, open_composer};
use crate::picks::mute_all;
use crate::view::{Further, FurtherMenu, Opened, Shell};
use dioxus::prelude::*;
use mail_core::client::Client;
use mail_domain::*;
use ui_components::prelude::*;

/// Which of the row's actions was picked from its menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pressed {
    Op(OpKind),
    MoveTo,
    CopyTo,
    /// A colour from the Flag submenu, or its Clear Flag (`None`): over the selection, at once.
    Flag(Option<Hue>),
}

/// The further menu `pressed` opens before it acts, if it opens one.
pub fn further(pressed: Pressed) -> Option<Further> {
    match pressed {
        Pressed::MoveTo => Some(Further::Move),
        Pressed::CopyTo => Some(Further::Copy),
        Pressed::Op(OpKind::AddLabel) => Some(Further::Label),
        Pressed::Op(OpKind::Snooze) => Some(Further::Snooze),
        Pressed::Op(_) | Pressed::Flag(_) => None,
    }
}

/// One of a conversation's actions picked, from its row (`opened`) or the reader: the op it
/// names, at once. Label, snooze, move and copy open their menus where they were asked for (picked
/// while open, they close); a reply opens the composer on its draft.
pub fn press(shell: Signal<Shell>, id: ThreadId, pressed: Pressed, opened: Opened) {
    let client = crate::live::client();
    // Offered as the way out of a state (Unsnooze, Stop Reminding): at once, with no menu. Only
    // these two read the conversation first; the rest is acted on as it is pressed.
    if let Pressed::Op(kind @ (OpKind::Snooze | OpKind::FollowUp)) = pressed {
        spawn(async move {
            if !turn_off(&client, shell, id, kind).await {
                press_on(&client, shell, id, pressed, opened);
            }
        });
        return;
    }
    press_on(&client, shell, id, pressed, opened);
}

/// [`press`], once the press is known not to turn a state off.
fn press_on(
    client: &Client,
    mut shell: Signal<Shell>,
    id: ThreadId,
    pressed: Pressed,
    opened: Opened,
) {
    if let Some(further) = further(pressed) {
        shell.write().toggle_further(FurtherMenu {
            thread: id,
            further,
            opened,
        });
        return;
    }
    if let Pressed::Flag(hue) = pressed {
        crate::host::Host::focus_app();
        let op = hue.map_or(Op::SetStar(Star::Unstarred), Op::Flag);
        let ops = with_selection(shell, id)
            .into_iter()
            .map(|thread| (thread, op.clone()))
            .collect();
        act_all(client, shell, ops);
        return;
    }
    let Pressed::Op(kind) = pressed else {
        return;
    };
    // Never at once: the sheet names how much and asks, over this row and every one picked.
    if kind == OpKind::Destroy {
        crate::destroy::ask_chosen(client, shell, &with_selection(shell, id));
        return;
    }
    // An op may take the row out of the list. Take the keyboard back before it can leave
    // with the row.
    if composes(kind).is_none() {
        crate::host::Host::focus_app();
    }
    let client = client.clone();
    // Mute takes its direction from the conversations it reaches, so a picked row mutes or
    // unmutes the whole selection as one gesture.
    if kind == OpKind::Mute {
        let threads = with_selection(shell, id);
        spawn(async move {
            mute_all(&client, shell, &threads).await;
        });
        return;
    }
    match composes(kind) {
        Some(what) => {
            spawn(async move {
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "a refusal is the composer's to say (`open_composer` logs it)"
                )]
                let _ = open_composer(&client, shell, Writes::On(id, what)).await;
            });
        }
        // A press on a picked row acts on everything picked, as one gesture. An op that needs
        // more than the button (a pin's rank) stays with its own row.
        None if mail_core::client::conversation::op_for(kind).is_some() => {
            let threads = with_selection(shell, id);
            spawn(async move {
                act_kind_all(&client, shell, &threads, kind).await;
            });
        }
        None => {
            spawn(async move {
                act_kind(&client, shell, id, kind).await;
            });
        }
    }
}

/// `kind` picked where the conversation is offered it as the way out of a state it is in
/// ([`mail_core::client::conversation::turns_off`]): that, for it and for whatever is picked with it and in the
/// same state, as one gesture. Returns whether it was; when not, `kind` opens its menu of times.
pub(crate) async fn turn_off(
    client: &Client,
    shell: Signal<Shell>,
    id: ThreadId,
    kind: OpKind,
) -> bool {
    // Only these two turn a state off; anything else needs no load to say no.
    if !matches!(kind, OpKind::Snooze | OpKind::FollowUp) {
        return false;
    }
    let now = jiff::Timestamp::now();
    let off = async |thread: ThreadId| {
        // A conversation that cannot be read turns nothing off.
        let loaded = client.stored().thread(thread).await.ok()?;
        mail_core::client::conversation::turns_off(kind, &loaded.summary, now)
    };
    if off(id).await.is_none() {
        return false;
    }
    let mut ops = Vec::new();
    for thread in with_selection(shell, id) {
        if let Some(op) = off(thread).await {
            ops.push((thread, op));
        }
    }
    act_all(client, shell, ops);
    true
}

pub(crate) fn op_icon(kind: OpKind) -> Icon {
    match kind {
        OpKind::Archive => Icon::Archive,
        OpKind::Trash => Icon::Trash,
        OpKind::Restore => Icon::Corner,
        OpKind::Spam => Icon::OctagonAlert,
        OpKind::MarkRead => Icon::MailOpen,
        OpKind::MarkUnread => Icon::Mail,
        OpKind::Star | OpKind::Unstar => Icon::Star,
        OpKind::AddLabel | OpKind::RemoveLabel => Icon::Tag,
        OpKind::Snooze => Icon::Clock,
        OpKind::Pin => Icon::Pin,
        OpKind::Mute => Icon::BellOff,
        OpKind::FollowUp => Icon::Bell,
        OpKind::Destroy => Icon::Trash,
        OpKind::Reply => Icon::Reply,
        OpKind::ReplyAll => Icon::ReplyAll,
        OpKind::Forward => Icon::Forward,
    }
}
