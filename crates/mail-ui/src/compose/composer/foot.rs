//! The composer's foot: Attach, ⋯, then Send ▾ at the right edge, one filled button.
//!
//! Every choice about how the message goes out is one step away rather than a row drawn on every
//! message (docs/design-language.md §2.1): Send ▾ holds Send Later, Remind Me If No Reply and Ask
//! for Read Receipt; ⋯ holds Security, Priority, Request Delivery Receipt, Show Plain Text, Save
//! as Template…, Keep for Later and Delete Draft. A choice that is not the default is then said by its row (`props.rs`), whose
//! menu sets it back. What the menus list and what a pick does are pure ([`send_items`], [`pick_send`],
//! [`more_items`], [`pick_more`]), so the tests can say them without a window.

use crate::compose::css;
use dioxus::prelude::*;
use jiff::{Timestamp, tz::TimeZone};
use mail_ui_model::copy;
use ui_components::components::controls::button_model::{Answers, Bezel, ImagePosition};
use ui_components::components::menus::item::item::MenuItem as Line;
use ui_components::host::measure::MountedRef;
use ui_components::prelude::*;
use ui_components::root::common::Common;
use ui_components::style::tokens::control_size::ControlSize;

use super::later::{PICK_KEY as LATER_PICK, PICK_LABEL, PickTime};
use super::page::{Float, Fold, Page, When};
use super::props::ChoiceRow;
use super::protection;
use super::receipt;
use super::remind::{PickRemind, pick_remind, remind_choices};
use super::templates::{self, SAVE_KEY};
use mail_domain::{DeliveryReport, Priority, ReceiptRequest};
use mail_ui_kit::actions::{self, Own};
use mail_ui_kit::menu::{MenuItem, Right, anchor_at, menu_items};
use mail_ui_kit::menus::when_words;
use mail_ui_kit::press::on_primary;
use mail_ui_kit::widgets::pull_down_button::{PullDownButton, PullDownFace};

/// Send ▾'s keys: a Send Later choice is `later:` and the Sends key, a reminder `remind:` and its
/// key, and the receipt [`receipt::KEY`].
const LATER: &str = "later:";
const REMIND: &str = "remind:";

/// ⋯'s keys. A Security choice is `security:` and the protection's key.
const SECURITY: &str = "security:";
/// A Priority choice is `priority:` and [`priority_key`].
const PRIORITY: &str = "priority:";
const DELIVERY: &str = "delivery";
/// The Delivery row's way back to the default.
const NO_DELIVERY: &str = "delivery:off";
const PLAIN: &str = "plain";
const KEEP: &str = "keep";
const DELETE: &str = "delete";

/// What Send ▾ is called, by its tip and to assistive technology. Not "Send": that is the button.
pub const SEND_OPTIONS: &str = copy::aria::SEND_OPTIONS;
/// And the foot's ⋯.
pub const MORE: &str = copy::aria::MORE;

/// Send ▾: Send Later ▸ and Remind Me If No Reply ▸, each checked as the
/// page has it.
pub fn send_items(
    page: &Page,
    now: Timestamp,
    zone: &TimeZone,
    clock: mail_logic::when::HourCycle,
) -> Vec<Line<String>> {
    let prefixed = |prefix: &'static str, items: Vec<Line<String>>| -> Vec<Line<String>> {
        items
            .into_iter()
            .map(|item| item.map(&|key: String| format!("{prefix}{key}")))
            .collect()
    };
    let mut later: Vec<Line<String>> = When::ALL
        .into_iter()
        .filter(|when| *when != When::Now)
        .filter_map(|when| {
            let at = when.due(now, zone)?;
            let item = Line::new(when.key().to_owned(), when.label(clock))
                // Its name says the hour already.
                .with_hint(super::page::day_of(at, zone))
                .with_check(if page.when == when {
                    Check::On
                } else {
                    Check::Off
                });
            Some(item)
        })
        .collect();
    let (hint, on) = match page.when {
        When::At(at) => (Some(when_words(at, now, zone, clock)), Check::On),
        _ => (None, Check::Off),
    };
    let mut pick = Line::new(LATER_PICK.to_owned(), PICK_LABEL).with_check(on);
    if let Some(hint) = hint {
        pick = pick.with_hint(hint);
    }
    later.push(pick);
    let remind = menu_items("", &remind_choices(page.remind, now, zone, clock), false);
    vec![
        Line::Submenu {
            title: copy::menus::SEND_LATER.to_owned(),
            image: Some(MenuImage::Icon(Icon::Clock)),
            availability: Availability::Enabled,
            children: prefixed(LATER, later),
        },
        Line::Submenu {
            title: copy::menus::REMIND_IF_NO_REPLY.to_owned(),
            image: Some(MenuImage::Icon(Icon::Bell)),
            availability: Availability::Enabled,
            children: prefixed(REMIND, remind),
        },
    ]
}

/// A pick from Send ▾. "Pick a Time…" opens its field by Send ▾, where the time is typed.
pub fn pick_send(page: &mut Page, key: &str) {
    if let Some(when) = key.strip_prefix(LATER) {
        super::props::pick_sends(page, when);
    } else if let Some(choice) = key.strip_prefix(REMIND) {
        pick_remind(page, choice);
    } else {
        page.float = Float::Closed;
    }
}

/// A priority's key under ⋯ › Priority, after [`PRIORITY`].
fn priority_key(priority: Priority) -> &'static str {
    match priority {
        Priority::High => "high",
        Priority::Normal => "normal",
        Priority::Low => "low",
    }
}

/// What ⋯ › Priority calls a priority.
fn priority_name(priority: Priority) -> &'static str {
    match priority {
        Priority::High => copy::menus::PRIORITY_HIGH,
        Priority::Normal => copy::menus::PRIORITY_NORMAL,
        Priority::Low => copy::menus::PRIORITY_LOW,
    }
}

/// The Priority row, only while it is not the default.
#[component]
pub(crate) fn PriorityRow(page: Signal<Page>) -> Element {
    let on = page.read().priority;
    if on == Priority::Normal {
        return rsx! {};
    }
    rsx! {
        ChoiceRow {
            page,
            label: copy::menus::PRIORITY,
            row: "priority",
            value: priority_name(on).to_owned(),
            float: Float::Priority,
            items: Priority::ALL
                .into_iter()
                .map(|priority| MenuItem {
                    right: Right::Check(priority == on),
                    ..MenuItem::plain(priority_key(priority), priority_name(priority))
                })
                .collect::<Vec<_>>(),
            on_pick: move |key: String| {
                let mut page = page;
                let mut page = page.write();
                if let Some(priority) = Priority::ALL.into_iter().find(|p| priority_key(*p) == key) {
                    page.set_priority(priority);
                }
                page.float = Float::Closed;
            },
        }
    }
}

/// The Delivery row, only while the draft asks for delivery reports.
#[component]
pub(crate) fn DeliveryRow(page: Signal<Page>) -> Element {
    let on = page.read().delivery;
    if on == DeliveryReport::Unrequested {
        return rsx! {};
    }
    rsx! {
        ChoiceRow {
            page,
            label: copy::menus::DELIVERY,
            row: "delivery",
            value: copy::menus::DELIVERY_REQUESTED.to_owned(),
            float: Float::Delivery,
            items: vec![
                MenuItem {
                    right: Right::Check(true),
                    ..MenuItem::plain(DELIVERY, copy::menus::DELIVERY_REQUESTED)
                },
                MenuItem {
                    right: Right::Check(false),
                    ..MenuItem::plain(NO_DELIVERY, copy::menus::DELIVERY_OFF)
                },
            ],
            on_pick: move |key: String| {
                let mut page = page;
                let mut page = page.write();
                if key == NO_DELIVERY {
                    page.toggle_delivery();
                }
                page.float = Float::Closed;
            },
        }
    }
}

/// The foot's ⋯: Security ▸ (None, OpenPGP ▸, S/MIME ▸), Priority ▸ (High, Normal, Low), Request
/// Read Receipt, Request Delivery Receipt, Show Plain Text, Save as Template…, then Keep for Later (Esc) and Delete
/// Draft, which has an undo. Request Delivery Receipt is left out where the sending account has no
/// way to ask (`delivery_offered` is false), so the menu never offers what does nothing.
pub fn more_items(page: &Page, delivery_offered: bool) -> Vec<Line<String>> {
    let check = |on: bool| if on { Check::On } else { Check::Off };
    let mut security = Vec::new();
    let mut schemes: Vec<(&'static str, Vec<Line<String>>)> = Vec::new();
    for (key, scheme, name, on) in protection::choices(page.protection) {
        let item = Line::new(format!("{SECURITY}{key}"), name).with_check(check(on));
        match scheme {
            None => security.push(item),
            Some(scheme) => match schemes.iter_mut().find(|(named, _)| *named == scheme) {
                Some((_, items)) => items.push(item),
                None => schemes.push((scheme, vec![item])),
            },
        }
    }
    security.extend(schemes.into_iter().map(|(scheme, children)| Line::Submenu {
        title: scheme.to_owned(),
        image: None,
        availability: Availability::Enabled,
        children,
    }));
    let mut items = vec![
        Line::Submenu {
            title: copy::menus::SECURITY.to_owned(),
            image: Some(MenuImage::Icon(Icon::Key)),
            availability: Availability::Enabled,
            children: security,
        },
        Line::Submenu {
            title: copy::menus::PRIORITY.to_owned(),
            image: None,
            availability: Availability::Enabled,
            children: Priority::ALL
                .into_iter()
                .map(|priority| {
                    Line::new(
                        format!("{PRIORITY}{}", priority_key(priority)),
                        priority_name(priority),
                    )
                    .with_check(check(page.priority == priority))
                })
                .collect(),
        },
    ];
    // The two receipts stand together, worded alike.
    items.push(
        Line::new(receipt::KEY.to_owned(), copy::menus::REQUEST_READ_RECEIPT)
            .with_check(check(page.receipt == ReceiptRequest::Requested)),
    );
    if delivery_offered {
        items.push(
            Line::new(DELIVERY.to_owned(), copy::menus::REQUEST_DELIVERY_RECEIPT)
                .with_check(check(page.delivery == DeliveryReport::Requested)),
        );
    }
    items.extend([
        Line::new(PLAIN.to_owned(), copy::menus::SHOW_PLAIN_TEXT)
            .with_check(check(page.plain == Fold::Open)),
        Line::new(SAVE_KEY.to_owned(), copy::menus::SAVE_AS_TEMPLATE)
            .with_image(MenuImage::Icon(Icon::FilePen)),
        Line::Separator,
    ]);
    items.extend([
        Line::new(KEEP.to_owned(), copy::menus::KEEP_FOR_LATER)
            .with_image(MenuImage::Icon(Icon::Clock))
            .with_key(actions::escape()),
        Line::new(DELETE.to_owned(), copy::menus::DELETE_DRAFT)
            .with_image(MenuImage::Icon(Icon::Trash)),
    ]);
    items
}

/// What a pick from ⋯ leaves for the page to do with its desk and shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum More {
    /// Nothing more: the page changed, or the pick was nothing.
    Done,
    /// Keep for Later: park the draft, as Esc does.
    Keep,
    /// Delete Draft, with an undo.
    Delete,
}

/// A pick from ⋯, on the page alone.
pub fn pick_more(page: &mut Page, key: &str) -> More {
    page.float = Float::Closed;
    if let Some(choice) = key.strip_prefix(SECURITY) {
        protection::pick(page, choice);
        return More::Done;
    }
    if let Some(choice) = key.strip_prefix(PRIORITY) {
        if let Some(priority) = Priority::ALL
            .into_iter()
            .find(|priority| priority_key(*priority) == choice)
        {
            page.set_priority(priority);
        }
        return More::Done;
    }
    match key {
        receipt::KEY => {
            page.toggle_receipt();
            More::Done
        }
        DELIVERY => {
            page.toggle_delivery();
            More::Done
        }
        PLAIN => {
            page.plain = match page.plain {
                Fold::Open => Fold::Folded,
                Fold::Folded => Fold::Open,
            };
            More::Done
        }
        SAVE_KEY => {
            templates::pick(page, SAVE_KEY);
            More::Done
        }
        KEEP => More::Keep,
        DELETE => More::Delete,
        _ => More::Done,
    }
}

/// Send, filled, and its ▾: the menu of how it goes out, and the time fields its picks open. The
/// fields hang from the ▾, whichever menu asked for them.
#[component]
pub(super) fn SendButton(page: Signal<Page>, on_send: EventHandler<()>) -> Element {
    let mut chevron = use_signal(|| None::<MountedRef>);
    let float = page.read().float.clone();
    let open = float == Float::SendMenu;
    let items = if open {
        send_items(
            &page.read(),
            mail_ui_kit::clock::now(),
            &jiff::tz::TimeZone::system(),
            mail_ui_kit::clock::hours(),
        )
    } else {
        Vec::new()
    };
    rsx! {
        span { class: css::c_send,
            Button {
                answers: Answers::Return,
                label: copy::controls::SEND,
                title: copy::controls::SEND.to_owned(),
                title_shortcut: actions::tip_own(Own::Send),
                icon: Icon::Send,
                onclick: on_primary(move || on_send.call(())),
                common: Common { aria_label: Some(copy::controls::SEND.to_owned()), ..Common::default() },
            }
            PullDownButton::<String> {
                face: PullDownFace::Chevron,
                size: ControlSize::Large,
                bezel: Bezel::Toolbar,
                items,
                open: Some(open),
                on_open_change: move |to: bool| {
                    let mut page = page;
                    let now_open = page.peek().float == Float::SendMenu;
                    match (to, now_open) {
                        (true, _) => page.write().float = Float::SendMenu,
                        (false, true) => page.write().float = Float::Closed,
                        // A pick already opened a time field: closing the menu leaves it.
                        (false, false) => {}
                    }
                },
                // A window with no renderer (the tests) has no rect to hang the menu from.
                anchor: Some(anchor_at(chevron())),
                common: Common {
                    aria_label: Some(SEND_OPTIONS.to_owned()),
                    mounted: Some(EventHandler::new(move |event: MountedEvent| {
                        chevron.set(Some(MountedRef(event.data())));
                    })),
                    ..Common::default()
                },
                onpick: move |key: String| {
                    let mut page = page;
                    pick_send(&mut page.write(), &key);
                },
            }
        }
        match float {
            Float::PickTime(_) => rsx! { PickTime { page, anchor: chevron() } },
            Float::PickRemind(_) => rsx! { PickRemind { page, anchor: chevron() } },
            _ => rsx! {},
        }
    }
}

/// The foot's ⋯ and its menu. Keep for Later and Delete Draft reach past the page, so the page
/// hands in what they do.
#[component]
pub(super) fn MoreButton(
    page: Signal<Page>,
    on_keep: EventHandler<()>,
    on_delete: EventHandler<()>,
) -> Element {
    let mut at = use_signal(|| None::<MountedRef>);
    let open = page.read().float == Float::More;
    // Asked of the client again only when the page's From account changes.
    let from = use_memo(move || page.read().from.clone());
    let delivery = use_resource(move || {
        let from = from();
        let client = mail_ui_kit::live::client();
        async move { client.compose().can_ask_delivery_report(&from).await }
    });
    // Not read yet is not offered.
    let delivery_offered = || delivery.read().unwrap_or(false);
    let items = if open {
        more_items(&page.read(), delivery_offered())
    } else {
        Vec::new()
    };
    // A choice made, the keyboard goes back to the text: asked once the menu has gone, after the
    // menu has handed it to its opener.
    let mut to_text = use_signal(|| false);
    use_effect(move || {
        if to_text() && page.read().float != Float::More {
            to_text.set(false);
            mail_ui_kit::host::Host::focus_next_frame(".c-body");
        }
    });
    rsx! {
        // A press on ⋯ leaves the keyboard where it was, in the text.
        FocusOnPressScope { refuses: true,
            Button {
                bezel: Bezel::Toolbar,
                size: ControlSize::Large,
                image: ImagePosition::Only,
                icon: Some(IconSource::Glyph(Icon::Ellipsis)),
                label: MORE.to_owned(),
                title: Some(MORE.to_owned()),
                shown: Some(open),
                common: Common {
                    mounted: Some(EventHandler::new(move |event: MountedEvent| {
                        at.set(Some(MountedRef(event.data())));
                    })),
                    ..Common::default()
                },
                onclick: move |_| {
                    let mut page = page;
                    let next = if open { Float::Closed } else { Float::More };
                    page.write().float = next;
                },
            }
        }
        if open {
            Menu::<String> {
                placement: MenuPlacement::Popup,
                anchor: anchor_at(at()),
                items,
                common: Common {
                    aria_label: Some(copy::aria::MESSAGE_ACTIONS.to_owned()),
                    ..Common::default()
                },
                onpick: move |key: String| {
                    let mut page = page;
                    let act = pick_more(&mut page.write(), &key);
                    match act {
                        More::Done => {
                            if matches!(page.peek().float, Float::SaveTemplate(_)) {
                                mail_ui_kit::host::Host::focus_after_task(".tpl-name input");
                            } else {
                                to_text.set(true);
                            }
                        }
                        More::Keep => on_keep.call(()),
                        More::Delete => on_delete.call(()),
                    }
                },
                onclose: move |()| {
                    let mut page = page;
                    if page.peek().float == Float::More {
                        page.write().float = Float::Closed;
                    }
                },
            }
        }
    }
}
