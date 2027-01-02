//! Several conversations picked at once, in the window: what an action on them means, and the
//! bar that counts them and acts on them.
//!
//! Which conversations are picked is the shell's (`mail_ui_model::selection`, pure). This is the part
//! that needs the client and the window: every action here goes through `motion::act_all`, so
//! whatever a gesture does to five conversations is one entry on the undo stack, one toast, and
//! one Ctrl Z that puts all five back.

use crate::motion::{act_all, act_kind_all};
use crate::ops::summary_of;
use crate::press::on_primary;
use crate::style::css;
use crate::toolbar::{Tool, ToolButton};
use crate::view::{Shell, Shortcut, mute_label, op_for_selection};
use dioxus::prelude::*;
use mail_core::client::Client;
use mail_core::client::conversation::mute_for_all;
use mail_domain::*;
use mail_ui_model::copy::{aria, menus, status, tooltips};
use ui_components::components::controls::button_model::{Bezel, ImagePosition};
use ui_components::components::menus::item::item::{MenuImage, MenuItem};
use ui_components::host::measure::{MountedRef, use_rect};
use ui_components::prelude::*;
use ui_components::root::common::Common;
use ui_components::style::tokens::control_size::ControlSize;

/// What `action` does to the conversations it means among `listed`: the picked ones, or with
/// none picked the open one. One gesture, one undo. Returns how many it reached.
pub async fn act_on_picked(
    client: &Client,
    shell: Signal<Shell>,
    action: Shortcut,
    listed: &[ThreadSummary],
) -> usize {
    let ids: Vec<ThreadId> = listed.iter().map(|summary| summary.id).collect();
    let targets = shell
        .peek()
        .acted_on(&ids, &crate::motion::drawn_messages());
    let mut summaries: Vec<ThreadSummary> = Vec::with_capacity(targets.len());
    for on in &targets {
        // A conversation listed has said what it is, by each of its messages' rows where the list
        // is of messages, as the bar over the list reads it; anything else is read.
        let before = summaries.len();
        summaries.extend(
            listed
                .iter()
                .filter(|row| *on == On::Conversation(row.id))
                .cloned(),
        );
        if summaries.len() == before {
            summaries.extend(summary_of(client, *on).await);
        }
    }
    let summaries = seen(&shell.peek(), summaries.iter());
    match op_for_selection(action, &summaries) {
        Some(kind) => act_kind_all(client, shell, &targets, kind).await,
        None => 0,
    }
}

/// `summaries` as the list the window shows has them
/// ([`mail_core::client::conversation::seen_in`]).
fn seen<'a>(
    shell: &Shell,
    summaries: impl Iterator<Item = &'a ThreadSummary>,
) -> Vec<ThreadSummary> {
    let place = crate::bin::filed_shown(shell);
    summaries
        .map(|summary| mail_core::client::conversation::seen_in(place, summary))
        .collect()
}

/// Put `label` on each of `threads`, or take it off: off when every one already wears it, on
/// otherwise, and only on the ones it changes. One gesture, one undo.
pub(crate) async fn label_all(
    client: &Client,
    shell: Signal<Shell>,
    threads: &[On],
    label: LabelId,
) -> usize {
    let mut wearing: Vec<(On, bool)> = Vec::with_capacity(threads.len());
    for on in threads {
        if let Some(summary) = summary_of(client, *on).await {
            wearing.push((*on, summary.labels.contains(&label)));
        }
    }
    let wanted = if wearing.iter().all(|(_, on)| *on) {
        Membership::Out
    } else {
        Membership::In
    };
    let ops = wearing
        .into_iter()
        .filter(|(_, on)| match wanted {
            Membership::In => !*on,
            Membership::Out => *on,
        })
        .map(|(on, _)| (on, Op::Label(label, wanted)))
        .collect();
    act_all(client, shell, ops)
}

/// Mute each of `threads`, or unmute them: unmute when every one is already muted, mute
/// otherwise, and only the ones it changes. One gesture, one undo.
pub async fn mute_all(client: &Client, shell: Signal<Shell>, threads: &[On]) -> usize {
    let mut summaries: Vec<ThreadSummary> = Vec::with_capacity(threads.len());
    for on in threads {
        // Muting is the conversation's, whichever message of it was pressed.
        summaries.extend(summary_of(client, On::Conversation(on.thread())).await);
    }
    let wanted = mute_for_all(&summaries);
    let ops = summaries
        .iter()
        .filter(|summary| summary.mute != wanted)
        .map(|summary| (On::Conversation(summary.id), Op::SetMute(wanted)))
        .collect();
    act_all(client, shell, ops)
}

/// [`mute_all`] over what `action`s mean among `listed`: the picked ones, or with none picked
/// the open one. `m`, and the pick bar's Mute.
pub async fn mute_picked(client: &Client, shell: Signal<Shell>, listed: &[ThreadSummary]) -> usize {
    let ids: Vec<ThreadId> = listed.iter().map(|summary| summary.id).collect();
    let targets = shell
        .peek()
        .acted_on(&ids, &crate::motion::drawn_messages());
    mute_all(client, shell, &targets).await
}

/// One of the pick bar's actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Picking {
    /// What a key does to the picked mail.
    Act(Shortcut),
    /// Back to the Inbox.
    Restore,
    Mute,
    /// Delete forever, once asked.
    Destroy,
}

/// Do `picking` to what is picked among `threads`.
fn run(shell: Signal<Shell>, threads: Memo<Vec<ThreadSummary>>, picking: Picking) {
    let client = crate::live::client();
    let listed = threads.peek().clone();
    let ids: Vec<ThreadId> = listed.iter().map(|summary| summary.id).collect();
    if picking == Picking::Destroy {
        let chosen = shell.peek().chosen(&ids);
        crate::destroy::ask_chosen(&client, shell, &chosen);
        return;
    }
    // The action may take the bar away with the rows it empties; take the keyboard back first,
    // as a row's own buttons do, so ⌘Z right after it reaches the window.
    crate::host::Host::focus_app();
    match picking {
        Picking::Act(action) => {
            spawn(async move {
                act_on_picked(&client, shell, action, &listed).await;
            });
        }
        Picking::Restore => {
            let targets = shell
                .peek()
                .acted_on(&ids, &crate::motion::drawn_messages());
            spawn(async move {
                act_kind_all(&client, shell, &targets, OpKind::Restore).await;
            });
        }
        Picking::Mute => {
            spawn(async move {
                mute_picked(&client, shell, &listed).await;
            });
        }
        Picking::Destroy => {}
    }
}

/// The room the count's words take in the bar, for the longest counts.
const COUNT_ROOM: f32 = 96.0;
/// A toolbar button and the gap beside it.
const BUTTON_ROOM: f32 = 36.0;

/// How many of `actions` stand as buttons in a bar `width` wide, the × always among them: all,
/// or as many as leave room for the ⋯ that holds the rest.
fn standing(width: f32, actions: usize) -> usize {
    let room = ((width - COUNT_ROOM - BUTTON_ROOM) / BUTTON_ROOM).floor();
    // A whole number of buttons, and none for a bar with no room.
    let room = room.max(0.0) as usize;
    if room >= actions {
        actions
    } else {
        room.saturating_sub(1)
    }
}

/// The count and the actions over the list while anything listed is picked.
///
/// Label and Move to… are the picked rows' own menus, which act on the whole selection; this
/// bar holds the ones a button can carry. One line: what does not fit it is in its ⋯ menu.
#[component]
pub fn PickBar(shell: Signal<Shell>, threads: Memo<Vec<ThreadSummary>>) -> Element {
    let bar = use_rect();
    let mut more_at = use_signal(|| None::<MountedRef>);
    let mut more_open = use_signal(|| false);
    let listed = threads();
    let ids: Vec<ThreadId> = listed.iter().map(|summary| summary.id).collect();
    let chosen = shell.read().picked.chosen(&ids);
    if chosen.is_empty() {
        return rsx! {};
    }
    let count = chosen.len();
    let picked = listed.iter().filter(|summary| chosen.contains(&summary.id));
    let summaries = seen(&shell.read(), picked);
    let now = jiff::Timestamp::now();
    // Each button is the action's own menu row: the glyph and the side of it the picked mail is
    // offered, so Mark as Unread and Unstar read as the row's menu would.
    let mut tools: Vec<(Picking, ToolButton, String)> = [
        Shortcut::Archive,
        Shortcut::Trash,
        Shortcut::Spam,
        Shortcut::ToggleRead,
        Shortcut::ToggleStar,
    ]
    .into_iter()
    .filter_map(|action| {
        let kind = op_for_selection(action, &summaries)?;
        let say = mail_core::client::conversation::says_for_all(kind, &summaries, now)?;
        let tool = ToolButton::of(kind, menus::offered(say));
        Some((
            Picking::Act(action),
            tool,
            aria::on_selected(tool.label, count),
        ))
    })
    .collect();
    // The way back for what is archived, binned or in Spam: Move to Inbox, or Not Spam when all
    // of it is spam. Never Archive's other side drawn beside Archive for the same conversation.
    if let Some(say) =
        mail_core::client::conversation::says_for_all(OpKind::Restore, &summaries, now)
    {
        let tool = ToolButton::of(OpKind::Restore, menus::offered(say));
        tools.push((Picking::Restore, tool, aria::on_selected(tool.label, count)));
    }
    let mute = ToolButton::of(OpKind::Mute, mute_label(&summaries));
    tools.push((Picking::Mute, mute, aria::on_selected(mute.label, count)));
    // In Trash or Spam, and only there, the picked mail can be deleted forever, once asked.
    let bin = crate::bin::bin_shown(&shell.read());
    if summaries
        .iter()
        .any(|summary| crate::bin::offered(bin, summary))
    {
        let tool = ToolButton::of(OpKind::Destroy, aria::DELETE_FOREVER);
        tools.push((Picking::Destroy, tool, aria::delete_selected_forever(count)));
    }
    // All of them until the bar has been measured.
    let standing = bar
        .rect()
        .map_or(tools.len(), |rect| standing(rect.size.width.0, tools.len()));
    let rest = tools.split_off(standing);
    let items: Vec<MenuItem<Picking>> = rest
        .iter()
        .map(|(picking, tool, _)| {
            MenuItem::new(*picking, tool.label).with_image(MenuImage::Icon(tool.icon))
        })
        .collect();
    rsx! {
        div { class: css::pick_bar, onmounted: move |event: MountedEvent| bar.on_mounted(event),
            span { class: css::status, {status::selected(count)} }
            div { class: css::pick_tools,
                for (picking, tool, said) in tools {
                    // Keyed by the action, not its label: Star turning into Unstar is the same
                    // button, so the keyboard is not dropped with a button drawn anew.
                    Tool {
                        key: "{picking:?}",
                        tool,
                        aria: Some(said),
                        onclick: on_primary(move || run(shell, threads, picking)),
                    }
                }
                if !items.is_empty() {
                    Button {
                        bezel: Bezel::Toolbar,
                        image: ImagePosition::Only,
                        size: ControlSize::Large,
                        label: aria::MORE_ON_SELECTED.to_owned(),
                        icon: Some(IconSource::Glyph(Icon::Ellipsis)),
                        title: Some(tooltips::MORE.to_owned()),
                        shown: more_open(),
                        common: Common {
                            aria_label: Some(aria::MORE_ON_SELECTED.to_owned()),
                            mounted: Some(EventHandler::new(move |event: MountedEvent| {
                                more_at.set(Some(MountedRef(event.data())));
                            })),
                            ..Common::default()
                        },
                        onclick: on_primary(move || more_open.toggle()),
                    }
                    if more_open() {
                        Menu::<Picking> {
                            placement: MenuPlacement::Popup,
                            anchor: crate::menu::anchor_at(more_at()),
                            items,
                            common: Common {
                                aria_label: Some(aria::MORE_ON_SELECTED.to_owned()),
                                ..Common::default()
                            },
                            onpick: move |picking: Picking| {
                                more_open.set(false);
                                run(shell, threads, picking);
                            },
                            onclose: move |()| more_open.set(false),
                        }
                    }
                }
                Button {
                    bezel: Bezel::Toolbar,
                    image: ImagePosition::Only,
                    size: ControlSize::Large,
                    label: aria::CLEAR_THE_SELECTION.to_owned(),
                    icon: Icon::X,
                    title: Some(tooltips::CLEAR_SELECTION.to_owned()),
                    title_shortcut: Some(crate::actions::escape()),
                    common: Common {
                        aria_label: Some(aria::CLEAR_THE_SELECTION.to_owned()),
                        ..Common::default()
                    },
                    onclick: on_primary(move || {
                        let ids: Vec<ThreadId> =
                            threads.peek().iter().map(|summary| summary.id).collect();
                        shell.write().unpick(&ids);
                    }),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::standing;

    #[test]
    fn a_bar_shows_what_fits_and_keeps_room_for_the_rest() {
        // (bar width, actions, buttons standing)
        for (width, actions, want) in [(376.0, 6, 6), (256.0, 6, 2), (100.0, 6, 0)] {
            assert_eq!(standing(width, actions), want, "{width} px");
        }
    }
}
