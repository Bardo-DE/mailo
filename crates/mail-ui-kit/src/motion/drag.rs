//! Drag a row onto a place.
//!
//! Pointer events, not HTML5 drag and drop, which WebKitGTK delivers unreliably. A row arms a
//! drag on `pointerdown`; the window's own `pointermove` makes it live past a few pixels and
//! moves the ghost; a place that is entered while it is live becomes the target; `pointerup`
//! drops. Esc cancels, and so does a move with no button held (the pointer was released
//! somewhere that never told us).
//!
//! What a place accepts is decided by what the place *is* (Part C #25): a mailbox you can file
//! into, a label you can apply, or a saved search, which is read-only and refuses.

use super::{Motion, act_all, motion, with_selection};
use crate::view::{Place, Shell, Source};
use dioxus::prelude::*;
use mail_domain::*;
use mail_logic::conversation::allowed_actions;
use mail_logic::mailbox_filter::role_of;
use ui_components::prelude::*;

/// How far the pointer must travel before a press on a row is a drag, in pixels.
const LIVE: f64 = 8.0;

/// A drag, from the press to the drop.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Drag {
    #[default]
    Idle,
    /// Pressed on a row; not moved far enough yet.
    Armed { on: On, from: (f64, f64) },
    /// Moved far enough: the conversation's subject and sender are being read for the ghost.
    Reading { on: On },
    /// Following the pointer.
    Live {
        on: On,
        /// The account it is in, whose folders alone it can be filed into.
        account: Option<AccountId>,
        /// What may be done to it where it is, as its row offers.
        offered: Vec<OpKind>,
        subject: String,
        sender: String,
        at: (f64, f64),
        /// The place under the pointer, by its index in the sidebar.
        target: Option<usize>,
    },
}

/// What a sidebar place is, as a drop target.
pub(crate) fn view_kind(place: &Place) -> ViewKind {
    match &place.source {
        Source::Mail(Filter::HasLabel(label)) => ViewKind::PlaceLabel { label: *label },
        // A mailbox's place, found by the filter it lists, as the sidebar built it.
        Source::Mail(filter) => match role_of(filter) {
            Some(mailbox) => ViewKind::Place { mailbox },
            None => ViewKind::Query,
        },
        // A saved view says what it is; one made in the editor is a query, and takes no drop.
        Source::Saved(view) => view.kind.clone(),
        Source::Drafts | Source::Waiting | Source::History | Source::Scheduled => ViewKind::Query,
    }
}

/// The op a drop onto `kind` means, if it accepts one.
pub(crate) fn drop_op(kind: &ViewKind) -> Option<Op> {
    match kind {
        ViewKind::Place { mailbox } => match mailbox {
            MailboxRole::Inbox => Some(Op::Restore),
            MailboxRole::Archive => Some(Op::Archive),
            MailboxRole::Trash => Some(Op::Trash),
            MailboxRole::Spam => Some(Op::Spam),
            // Nothing is moved into Sent or Drafts by hand.
            MailboxRole::Sent | MailboxRole::Drafts => None,
        },
        ViewKind::PlaceLabel { label } => Some(Op::Label(*label, Membership::In)),
        ViewKind::Query => None,
    }
}

/// Whether `place` takes what `drag` carries: a drop there means something, and what is dragged
/// offers it where it is. The sidebar lights only these.
pub fn accepts(drag: &Drag, place: &Place) -> bool {
    let Drag::Live { offered, .. } = drag else {
        return false;
    };
    match drop_op(&view_kind(place)) {
        Some(Op::Archive) => offered.contains(&OpKind::Archive),
        Some(Op::Trash) => offered.contains(&OpKind::Trash),
        Some(Op::Spam) => offered.contains(&OpKind::Spam),
        Some(Op::Restore) => offered.contains(&OpKind::Restore),
        other => other.is_some(),
    }
}

/// What `summary`'s conversation offers, or the one `message` of it dragged by itself, by where
/// it is and the `place` it is dragged from.
fn offered(
    summary: &ThreadSummary,
    message: Option<&Message>,
    place: Option<MailboxRole>,
) -> Vec<OpKind> {
    let seen = mail_core::client::conversation::seen_in(place, summary);
    let mailboxes = message.map_or(seen.mailboxes, |message| {
        [message.mailbox].into_iter().collect()
    });
    allowed_actions(&ThreadSummary {
        mailboxes,
        ..summary.clone()
    })
}

/// A press on a row.
pub fn press(on: On, at: (f64, f64)) {
    if let Some(mut state) = motion() {
        state.drag.set(Drag::Armed { on, from: at });
    }
}

/// The pointer moved anywhere in the window. Cheap when nothing is being dragged.
pub fn moved(shell: Signal<Shell>, at: (f64, f64), held: bool) {
    let Some(mut state) = motion() else {
        return;
    };
    let drag = state.drag.peek().clone();
    match drag {
        Drag::Idle => {}
        _ if !held => state.drag.set(Drag::Idle),
        Drag::Armed { on, from } => {
            if (at.0 - from.0).abs() + (at.1 - from.1).abs() < LIVE {
                return;
            }
            let client = crate::live::client();
            let place = crate::bin::filed_shown(&shell.peek());
            // Read off the frame; the drag goes live when the conversation is in.
            state.drag.set(Drag::Reading { on });
            spawn(async move {
                let read = async {
                    let loaded = client.stored().thread(on.thread()).await?;
                    let message = match on.message() {
                        Some(message) => Some(client.stored().message(message).await?),
                        None => None,
                    };
                    Ok::<_, mail_core::client::CallError>((loaded, message))
                }
                .await;
                let account = crate::move_to::account_of(&client, on.thread()).await;
                // Let go or cancelled meanwhile: nothing is left to go live.
                if !matches!(*state.drag.peek(), Drag::Reading { on: reading } if reading == on) {
                    return;
                }
                let Ok((loaded, message)) = read else {
                    state.drag.set(Drag::Idle);
                    return;
                };
                let sender = loaded.summary.from.as_ref().map_or_else(
                    || mail_ui_model::copy::empty::NO_SENDER.to_owned(),
                    |from| from.name.clone().unwrap_or_else(|| from.email.to_string()),
                );
                state.drag.set(Drag::Live {
                    on,
                    account,
                    offered: offered(&loaded.summary, message.as_ref(), place),
                    subject: loaded.summary.subject,
                    sender,
                    at,
                    target: None,
                });
            });
        }
        Drag::Reading { .. } => {}
        Drag::Live { .. } => {
            if let Drag::Live { at: now, .. } = &mut *state.drag.write() {
                *now = at;
            }
        }
    }
}

/// The pointer entered or left the place at `index` in the sidebar.
pub fn over(index: Option<usize>, leaving: usize) {
    let Some(mut state) = motion() else {
        return;
    };
    if !matches!(*state.drag.peek(), Drag::Live { .. }) {
        return;
    }
    if let Drag::Live { target, .. } = &mut *state.drag.write() {
        match index {
            Some(index) => *target = Some(index),
            None if *target == Some(leaving) => *target = None,
            None => {}
        }
    }
}

/// The pointer was released anywhere in the window: drop onto the target, or
/// forget an armed press.
pub fn release(shell: Signal<Shell>) {
    let Some(mut state) = motion() else {
        return;
    };
    let drag = std::mem::take(&mut *state.drag.write());
    let Drag::Live {
        on,
        target: Some(index),
        ..
    } = drag
    else {
        return;
    };
    drop_on(shell, on, index);
}

fn drop_on(shell: Signal<Shell>, on: On, index: usize) {
    let Some(place) = shell.peek().places.get(index).cloned() else {
        return;
    };
    let Some(op) = drop_op(&view_kind(&place)) else {
        return;
    };
    let client = crate::live::client();
    // A picked row carries the whole selection with it, as one gesture.
    let ops = with_selection(shell, on)
        .into_iter()
        .map(|on| (on, op.clone()))
        .collect();
    act_all(&client, shell, ops);
}

/// Esc: drop nothing. Returns whether a drag was live or armed.
pub fn cancel(mut state: Motion) -> bool {
    let was = !matches!(*state.drag.peek(), Drag::Idle);
    if was {
        state.drag.set(Drag::Idle);
    }
    was
}

/// The row under the pointer while it is dragged: tilted, lifted, and not a hit target.
#[component]
pub fn Ghost() -> Element {
    let Some(state) = motion() else {
        return rsx! {};
    };
    let Drag::Live {
        subject,
        sender,
        at,
        ..
    } = state.drag.read().clone()
    else {
        return rsx! {};
    };
    // the UI kit's ghost places itself up and to the left of the pointer.
    let at = Point {
        x: Px(at.0 as f32),
        y: Px(at.1 as f32),
    };
    rsx! {
        DragGhost { title: subject, sub: sender, at }
    }
}
