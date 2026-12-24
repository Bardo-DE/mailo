//! Several conversations picked at once, in the window: what an action on them means, and the
//! bar that counts them and acts on them.
//!
//! Which conversations are picked is the shell's (`mail_ui_model::selection`, pure). This is the part
//! that needs the client and the window: every action here goes through `motion::act_all`, so
//! whatever a gesture does to five conversations is one entry on the undo stack, one toast, and
//! one Ctrl Z that puts all five back.

use crate::motion::{act_all, act_kind_all};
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
    let targets = shell.peek().acted_on(&ids);
    let summaries: Vec<ThreadSummary> = listed
        .iter()
        .filter(|summary| targets.contains(&summary.id))
        .cloned()
        .collect();
    match op_for_selection(action, &summaries) {
        Some(kind) => act_kind_all(client, shell, &targets, kind).await,
        None => 0,
    }
}

/// Put `label` on each of `threads`, or take it off: off when every one already wears it, on
/// otherwise, and only on the ones it changes. One gesture, one undo.
pub(crate) async fn label_all(
    client: &Client,
    shell: Signal<Shell>,
    threads: &[ThreadId],
    label: LabelId,
) -> usize {
    let mut wearing: Vec<(ThreadId, bool)> = Vec::with_capacity(threads.len());
    for thread in threads {
        // A conversation that cannot be read is left alone.
        if let Ok(loaded) = client.stored().thread(*thread).await {
            wearing.push((*thread, loaded.summary.labels.contains(&label)));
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
        .map(|(thread, _)| (thread, Op::Label(label, wanted)))
        .collect();
    act_all(client, shell, ops)
}

/// Mute each of `threads`, or unmute them: unmute when every one is already muted, mute
/// otherwise, and only the ones it changes. One gesture, one undo.
pub async fn mute_all(client: &Client, shell: Signal<Shell>, threads: &[ThreadId]) -> usize {
    let mut summaries: Vec<ThreadSummary> = Vec::with_capacity(threads.len());
    for thread in threads {
        // A conversation that cannot be read is left alone.
        if let Ok(loaded) = client.stored().thread(*thread).await {
            summaries.push(loaded.summary);
        }
    }
    let wanted = mute_for_all(&summaries);
    let ops = summaries
        .iter()
        .filter(|summary| summary.mute != wanted)
        .map(|summary| (summary.id, Op::SetMute(wanted)))
        .collect();
    act_all(client, shell, ops)
}

/// [`mute_all`] over what `action`s mean among `listed`: the picked ones, or with none picked
/// the open one. `m`, and the pick bar's Mute.
pub async fn mute_picked(client: &Client, shell: Signal<Shell>, listed: &[ThreadSummary]) -> usize {
    let ids: Vec<ThreadId> = listed.iter().map(|summary| summary.id).collect();
    let targets = shell.peek().acted_on(&ids);
    mute_all(client, shell, &targets).await
}

/// The count and the actions over the list while anything listed is picked.
///
/// Label and Move to… are the picked rows' own menus, which act on the whole selection; this
/// bar holds the ones a button can carry.
#[component]
pub fn PickBar(shell: Signal<Shell>, threads: Memo<Vec<ThreadSummary>>) -> Element {
    let listed = threads();
    let ids: Vec<ThreadId> = listed.iter().map(|summary| summary.id).collect();
    let chosen = shell.read().picked.chosen(&ids);
    if chosen.is_empty() {
        return rsx! {};
    }
    let count = chosen.len();
    let summaries: Vec<ThreadSummary> = listed
        .iter()
        .filter(|summary| chosen.contains(&summary.id))
        .cloned()
        .collect();
    let offered = |action| op_for_selection(action, &summaries);
    let now = jiff::Timestamp::now();
    // Each button is the action's own menu row: the glyph and the side of it the picked mail is
    // offered, so Mark as Unread and Unstar read as the row's menu would.
    let buttons: Vec<(Shortcut, ToolButton)> = [
        Shortcut::Archive,
        Shortcut::Trash,
        Shortcut::Spam,
        Shortcut::ToggleRead,
        Shortcut::ToggleStar,
    ]
    .into_iter()
    .filter_map(|action| {
        let kind = offered(action)?;
        let say = mail_core::client::conversation::says_for_all(kind, &summaries, now)?;
        Some((action, ToolButton::of(kind, menus::offered(say))))
    })
    .collect();
    let mute = ToolButton::of(OpKind::Mute, mute_label(&summaries));
    // The way back for what is archived, binned or in Spam: Move to Inbox, or Not Spam when all
    // of it is spam. Never Archive's other side drawn beside Archive for the same conversation.
    let back = mail_core::client::conversation::says_for_all(OpKind::Restore, &summaries, now)
        .map(|say| ToolButton::of(OpKind::Restore, menus::offered(say)));
    // In Trash or Spam, and only there, the picked mail can be deleted forever, once asked.
    let bin = crate::bin::bin_shown(&shell.read());
    let destroyable = summaries
        .iter()
        .any(|summary| crate::bin::offered(bin, summary));
    rsx! {
        span { class: css::status, {status::selected(count)} }
        // The actions wrap within the list column when it is too narrow for one line.
        div { class: css::pick_tools,
            for (action, tool) in buttons {
                // Keyed by the action, not its label: Star turning into Unstar is the same button,
                // so the keyboard is not dropped with a button drawn anew.
                Tool {
                    key: "{action:?}",
                    tool,
                    aria: Some(aria::on_selected(tool.label, count)),
                    onclick: on_primary(move || {
                        // The action may take the bar away with the rows it empties; take the
                        // keyboard back first, as a row's own buttons do, so ⌘Z right after it
                        // reaches the window.
                        crate::host::Host::focus_app();
                        let client = crate::live::client();
                        let listed = threads.peek().clone();
                        spawn(async move {
                            act_on_picked(&client, shell, action, &listed).await;
                        });
                    }),
                }
            }
            if let Some(back) = back {
                Tool {
                    tool: back,
                    aria: Some(aria::on_selected(back.label, count)),
                    onclick: on_primary(move || {
                        crate::host::Host::focus_app();
                        let client = crate::live::client();
                        let ids: Vec<ThreadId> = threads.peek().iter().map(|summary| summary.id).collect();
                        let targets = shell.peek().acted_on(&ids);
                        spawn(async move {
                            act_kind_all(&client, shell, &targets, OpKind::Restore).await;
                        });
                    }),
                }
            }
            Tool {
                tool: mute,
                aria: Some(aria::on_selected(mute.label, count)),
                onclick: on_primary(move || {
                    crate::host::Host::focus_app();
                    let client = crate::live::client();
                    let listed = threads.peek().clone();
                    spawn(async move {
                        mute_picked(&client, shell, &listed).await;
                    });
                }),
            }
            if destroyable {
                Tool {
                    tool: ToolButton::of(OpKind::Destroy, aria::DELETE_FOREVER),
                    aria: Some(aria::delete_selected_forever(count)),
                    onclick: on_primary(move || {
                        let client = crate::live::client();
                        let ids: Vec<ThreadId> = threads.peek().iter().map(|summary| summary.id).collect();
                        let chosen = shell.peek().picked.chosen(&ids);
                        crate::destroy::ask_chosen(&client, shell, &chosen);
                    }),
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
                    let ids: Vec<ThreadId> = threads.peek().iter().map(|summary| summary.id).collect();
                    shell.write().unpick(&ids);
                }),
            }
        }
    }
}
