//! One row of the list: a conversation or a draft, drawn alike.
//!
//! What a row says, its menu and what a click opens are worked out in [`listed`]; [`ListRow`]
//! draws it and does what it asks. Each row is the UI kit's `ThreadRow` inside mailo's `.row`, the box
//! the row's own menus and the snooze float are placed against. A click anywhere on a row only
//! opens or picks it, and it draws no buttons: its actions are in its menu ([`menu`]), opened by
//! a right click. Split from [`super::app`].

pub mod listed;
#[cfg(test)]
mod listed_tests;
#[cfg(test)]
mod tests;

use crate::list::css;
use crate::list::marked::{Piece, pieces};
use dioxus::prelude::*;
use keymap::Platform;
use listed::{Drafted, Listed, Opens, RowModel};
use mail_core::client::provider::Provider;
use mail_domain::*;
use mail_ui_kit::comes_back::DueMark;
use mail_ui_kit::kept::{NotSentMark, OnlyHereMark, ReplyDraftMark, WaitingMark};
use mail_ui_kit::menus::FurtherMenus;
use mail_ui_kit::motion::drawn_order;
use mail_ui_kit::motion::{act_kind, drag, motion};
use mail_ui_kit::ops::{Writes, open_composer};
use mail_ui_kit::provider_chip::ProvChip;
use mail_ui_kit::queued::DraftActs;
use mail_ui_kit::row_act::{self as act, press};
use mail_ui_kit::row_menu::{Pick, RowMenu};
use mail_ui_kit::view::{Opened, Shell};
use mail_ui_kit::widgets::thread_row::ThreadRow;
use mail_ui_model::copy;
use mail_ui_model::selection::Click;
use std::ops::Range;
use ui_components::base::command::holds_primary;
use ui_components::base::press::{PointerButton, Press};
use ui_components::base::vocab::RowState;
use ui_components::components::content::text_runs::{RunTone, TextRun};
use ui_components::components::controls::chip::{Chip, ChipVariant};
use ui_components::components::menus::item::item::{MenuImage, MenuItem as DsMenuItem};
use ui_components::host::measure::MountedRef;
use ui_components::prelude::*;
use ui_components::root::common::Common;
use ui_components::root::pass_through::{DataAttr, DataName};
use ui_components::style::icon::render::Glyph;

/// `text` as the UI kit's line, with a search's `marks` as `Mark` runs; plain when nothing is marked.
fn runs(text: &str, marks: &[Range<usize>]) -> TextLine {
    if marks.is_empty() {
        return TextLine::Plain(text.to_owned());
    }
    TextLine::Runs(
        pieces(text, marks)
            .into_iter()
            .map(|piece| match piece {
                Piece::Plain(plain) => TextRun::new(plain, RunTone::Plain),
                Piece::Marked(inside) => TextRun::new(inside, RunTone::Mark),
            })
            .collect(),
    )
}

/// A row of the list, drawn as `model` says, and whichever menu it has open.
#[component]
pub fn ListRow(
    listed: Listed,
    model: RowModel,
    shell: Signal<Shell>,
    /// A conversation's labels, drawn while the list shows them.
    chips: Vec<String>,
    /// Whose conversation it is, drawn only while the list shows more than one account.
    via: Option<AccountMark>,
    /// Picked, or open with nothing picked, asked by the list, which knows what is listed.
    selection: bool,
    /// What is drafted: asked by the list, which reads it for all its rows at once.
    #[props(default)]
    drafted: Drafted,
) -> Element {
    let platform = use_platform();
    let keys = use_keys();
    // Where the further menu a pick opens floats: where the row's menu stood, else against the
    // row.
    let mut further_at = use_signal(|| None::<Rect>);
    let mut row_box = use_signal(|| None::<MountedRef>);
    // The row's menu, and the point it was asked for at.
    let mut row_menu = use_signal(|| None::<Rect>);
    let thread = match &listed {
        Listed::Thread(summary) | Listed::Message(summary, _) | Listed::Opened(summary, _) => {
            Some(summary.clone())
        }
        Listed::Draft(_) => None,
    };
    // What the row stands for, which everything pressed on it is on.
    let on = match &listed {
        Listed::Thread(summary) | Listed::Opened(summary, _) => Some(On::Conversation(summary.id)),
        Listed::Message(summary, message) => Some(On::Message(summary.id, *message)),
        Listed::Draft(_) => None,
    };
    let draft_acts = try_consume_context::<DraftActs>();
    let draft = match &listed {
        Listed::Draft(draft) => Some(draft.id),
        Listed::Thread(_) | Listed::Message(..) | Listed::Opened(..) => None,
    };
    let subject = listed.subject();
    // A conversation's sender, and whether they are a VIP: the mark beside the name, and the
    // menu's last row, which marks them or takes the mark off.
    let sender = thread
        .as_ref()
        .and_then(|summary| summary.from.as_ref())
        .map(|from| (from.email.clone(), from.name.clone()));
    // The mark is for the conversation, not for whoever wrote last: a VIP who started it stays
    // marked after anyone else has answered.
    let vip = thread.as_ref().is_some_and(|summary| {
        shell
            .read()
            .vips
            .any(summary.from.iter().chain(&summary.participants))
    });
    let mut menu_rows = listed.menu(jiff::Timestamp::now());
    if let Some((email, _)) = sender
        .as_ref()
        .filter(|(email, _)| mail_ui_kit::vip::markable(&shell.read(), email))
    {
        menu_rows.push(DsMenuItem::Separator);
        menu_rows.push(
            DsMenuItem::new(
                Pick::Vip,
                mail_ui_kit::vip::menu_words(&shell.read().vips, email),
            )
            .with_image(MenuImage::Icon(mail_ui_kit::vip::GLYPH)),
        );
    }
    let dragged = motion().is_some_and(|state| {
        matches!(*state.drag.read(), drag::Drag::Live { on: dragged, .. } if Some(dragged) == on)
    });
    let state = RowState {
        selection,
        emphasis: model.emphasis,
        drop: if dragged {
            DropState::Source
        } else {
            DropState::Idle
        },
        ..RowState::default()
    };
    // Where a test, and a hover card, find a message held for its time: by its subject.
    let common = Common {
        aria_label: Some(match &model.due {
            Some((_, name)) => copy::aria::with_mark(&drafted.named(&model.label), name),
            None => drafted.named(&model.label),
        }),
        data: listed
            .held()
            .and_then(|_| DataName::parse("scheduled").ok())
            .map(|name| vec![DataAttr::new(name, subject.clone())])
            .unwrap_or_default(),
        ..Common::default()
    };
    let via = via.map(|via| rsx! { ViaChip { via } });
    let mark = match &drafted {
        Drafted::Nothing => None,
        Drafted::ReplyWaits => Some(rsx! { ReplyDraftMark {} }),
        Drafted::ReplyLeaving | Drafted::ReplyHeld(_) | Drafted::Leaving => drafted
            .name()
            .map(|name| rsx! { WaitingMark { name: name.to_owned() } }),
        Drafted::NotSent => Some(rsx! { NotSentMark {} }),
        Drafted::OnlyHere => Some(rsx! { OnlyHereMark {} }),
    };
    let mark = match &model.due {
        Some((due, name)) => Some(rsx! {
            DueMark { due: *due, name: name.clone() }
            {mark}
        }),
        None => mark,
    };
    let via = match (vip, via) {
        (false, via) => via,
        (true, via) => Some(rsx! {
            mail_ui_kit::vip::VipMark {}
            {via}
        }),
    };
    // A star is drawn only on a starred conversation, as its mark: starring is in the row's menu
    // and on its key, and nothing appears under the pointer. Pressing the mark unstars.
    let star = thread
        .as_ref()
        .filter(|summary| summary.star == Star::Starred)
        .zip(on)
        .map(|(_, on)| {
            (
                Check::On,
                EventHandler::new(move |_: Check| {
                    spawn(async move {
                        let client = mail_ui_kit::live::client();
                        act_kind(&client, shell, on, OpKind::Unstar).await;
                    });
                }),
            )
        });
    let tags = match &thread {
        Some(summary) => rsx! {
            Tags { summary: summary.clone(), chips, shown: shell.read().label_chips.is_on(), mark }
        },
        None => rsx! { {mark} },
    };
    // The star wears the flag's colour (list.css), red included.
    let flag = thread
        .as_ref()
        .filter(|summary| summary.star == Star::Starred)
        .map(|summary| summary.flag.as_str());
    let open_on = listed.clone();
    let id = thread.as_ref().map(|summary| summary.id);
    rsx! {
        div { key: "{listed.key()}", class: css::row, role: "none", "data-hue": flag,
            onmounted: move |event: MountedEvent| row_box.set(Some(MountedRef(event.data()))),
            oncontextmenu: move |event: MouseEvent| {
                event.prevent_default();
                row_menu.set(Some(mail_ui_kit::menu::point_rect(event.client_coordinates())));
            },
            // Shift+Enter on a focused conversation opens it in a window of its own. Stopped
            // here, so the window's own Shift+Enter does not open the open conversation as well.
            onkeydown: move |event: KeyboardEvent| {
                let opens = mail_ui_kit::actions::heard(keys, &event, false)
                    == Some(mail_ui_kit::actions::Heard::Own(mail_ui_kit::actions::Own::OpenInWindow));
                if let (true, Some(id)) = (opens, id) {
                    event.stop_propagation();
                    mail_ui_kit::window::open_in_window(id);
                }
            },
            ThreadRow {
                state,
                name: model.name,
                via,
                subject: model.subject,
                snippet: model.snippet,
                time: model.time,
                stamp: model.stamp,
                tags,
                star,
                star_shortcut: mail_ui_kit::actions::tip(mail_ui_kit::view::Shortcut::ToggleStar),
                strip: None,
                more: None,
                onclick: move |press: Press| {
                    let Some(click) = click_of(press, platform) else {
                        return;
                    };
                    match open_on.open(click) {
                        Opens::Thread(id, click) => shell.write().click(id, click, &drawn_order()),
                        Opens::Message(id, message) => {
                            let at = mail_ui_kit::motion::drawn_messages()
                                .iter()
                                .position(|shown| *shown == message)
                                .unwrap_or_default();
                            shell.write().open_message(id, message, at);
                        }
                        Opens::Range(message) => {
                            if let Some(at) = mail_ui_kit::motion::drawn_messages()
                                .iter()
                                .position(|shown| *shown == message)
                            {
                                shell.write().click_row(at, &drawn_order());
                            }
                        }
                        Opens::Draft(id) => {
                            spawn(async move {
                                let client = mail_ui_kit::live::client();
                                #[expect(
                                    clippy::let_underscore_must_use,
                                    reason = "a refusal is the composer's to say (`open_composer` logs it)"
                                )]
                                let _ = open_composer(&client, shell, Writes::Draft(id)).await;
                            });
                        }
                    }
                },
                onpointerdown: on.map(|on| EventHandler::new(move |event: PointerEvent| {
                    let point = event.client_coordinates();
                    drag::press(on, (point.x, point.y));
                })),
                common,
            }
            if let Some(at) = row_menu() {
                RowMenu {
                    at,
                    anchor: row_box(),
                    subject: subject.clone(),
                    items: menu_rows,
                    on_pick: move |pick: Pick| {
                        row_menu.set(None);
                        match (pick, on, draft) {
                            (Pick::Press(pressed), Some(on), _) => {
                                // A menu the pick opens stands where this one stood.
                                if act::further(pressed).is_some() {
                                    further_at.set(Some(at));
                                }
                                press(shell, on, pressed, Opened::Row);
                            }
                            (Pick::DeleteDraft, _, Some(draft)) => {
                                if let Some(acts) = draft_acts {
                                    acts.delete(shell, draft);
                                }
                            }
                            (Pick::Vip, Some(_), _) => {
                                if let Some((email, name)) = &sender {
                                    let mark = mail_core::client::vip::toggled(&shell.peek().vips, email);
                                    let marking = mail_ui_kit::vip::Marking { shell };
                                    mail_ui_kit::vip::set(marking, email, name.as_deref(), mark);
                                }
                            }
                            // A refusal is said in the toast; the message stays as it was.
                            (Pick::CancelSending, _, Some(draft)) => {
                                if let Some(acts) = draft_acts {
                                    acts.cancel_sending(shell, draft);
                                }
                            }
                            // Not offered here: the reader's ⋯ holds them.
                            _ => {}
                        }
                    },
                    on_close: move |_| row_menu.set(None),
                }
            }
            if let (Some(on), Some(summary)) = (on, thread) {
                FurtherMenus { on, summary, opened: Opened::Row, shell, anchor: row_box(), placed: further_at() }
            }
        }
    }
}

/// A conversation's marks at the end of its row: its labels, muted, a reply that never came,
/// replied to or forwarded, files.
#[component]
fn Tags(
    summary: ThreadSummary,
    chips: Vec<String>,
    shown: bool,
    /// What the row says of a draft, beside the marks of what was answered.
    mark: Option<Element>,
) -> Element {
    let no_reply = mail_logic::follow_up::returned_words(&summary.follow_up);
    let muted = summary.mute == Mute::Muted;
    let files = match summary.attachments {
        Attachments::Present { count } => Some(count),
        Attachments::None => None,
    };
    let (drawn, folded) = fold(chips);
    rsx! {
        if shown {
            for (name, text) in drawn {
                span { key: "{name}", "data-chip": "{name}",
                    if text == name {
                        Chip { variant: ChipVariant::Neutral, text }
                    } else {
                        Tooltip { text: name.clone(), Chip { variant: ChipVariant::Neutral, text } }
                    }
                }
            }
            if !folded.is_empty() {
                Tooltip { text: folded.join(", "),
                    span { "data-chips-folded": "{folded.len()}",
                        Chip { variant: ChipVariant::Neutral, text: "+{folded.len()}" }
                    }
                }
            }
        }
        if muted {
            Tooltip { text: "Muted".to_owned(),
                span { class: css::mute_mark, aria_label: "Muted", "data-muted": "true",
                    Glyph { icon: Icon::BellOff, size: IconSize::Compact }
                }
            }
        }
        if let Some(words) = no_reply {
            span { class: css::no_reply, "data-follow-up": "returned",
                Glyph { icon: Icon::Bell, size: IconSize::Compact }
                "{words}"
            }
        }
        {mark}
        mail_ui_kit::reply_marks::ReplyMarkGlyphs { marks: summary.marks }
        if let Some(count) = files {
            Tooltip { text: copy::tooltips::attachments(count),
                span { class: css::clip, aria_label: copy::aria::HAS_ATTACHMENTS,
                    Glyph { icon: Icon::Paperclip, size: IconSize::Compact }
                }
            }
        }
    }
}

/// How many characters of labels a row draws: beyond it they would take the sender's room.
const CHIP_CHARS: usize = 14;

/// `chips` as a row draws them: each drawn label with its words, the first cut short when it
/// alone is longer than the row has room for, and the labels there is no room for.
fn fold(chips: Vec<String>) -> (Vec<(String, String)>, Vec<String>) {
    let (mut drawn, mut folded) = (Vec::new(), Vec::new());
    let mut used = 0;
    for name in chips {
        let long = name.chars().count();
        if drawn.is_empty() {
            let text = if long > CHIP_CHARS {
                let mut cut: String = name.chars().take(CHIP_CHARS - 1).collect();
                cut.push('…');
                cut
            } else {
                name.clone()
            };
            used = long.min(CHIP_CHARS);
            drawn.push((name, text));
        } else if folded.is_empty() && used + long <= CHIP_CHARS {
            used += long;
            drawn.push((name.clone(), name));
        } else {
            folded.push(name);
        }
    }
    (drawn, folded)
}

/// What a click on a row asks for, from its button and the keys held with it. Only the primary
/// button opens or picks: a right click is the row's menu, and opens nothing by itself. Shift
/// wins over the platform's primary key (Command, or Ctrl), as a range is the larger thing to have
/// asked for.
fn click_of(press: Press, platform: Platform) -> Option<Click> {
    if press.button != PointerButton::Primary {
        return None;
    }
    let held = press.modifiers;
    Some(if held.shift() {
        Click::Range
    } else if holds_primary(platform, held) {
        Click::Toggle
    } else {
        Click::Plain
    })
}

/// Which account a conversation is on: its provider's mark, and the account's name in its tip.
#[derive(Debug, Clone, PartialEq)]
pub struct AccountMark {
    pub provider: Provider,
    /// Which account it is: its address, after the name it was given if it has one.
    pub name: String,
}

#[component]
fn ViaChip(via: AccountMark) -> Element {
    rsx! {
        Tooltip { text: via.name.clone(),
            span { class: css::via, aria_label: via.name.clone(),
                ProvChip { provider: via.provider }
            }
        }
    }
}
