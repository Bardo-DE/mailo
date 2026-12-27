//! Remind Me If No Reply, chosen as the message is written: under Send ▾ only, and a Remind row
//! that is drawn only while a reminder is set, whose menu turns it Off.
//!
//! The times are the thread menu's ([`mail_logic::follow_up::CHOICES`]), counted from when the message
//! leaves rather than from when the row was set, so a message scheduled for Monday and "In 3 days"
//! comes back on Thursday. The reminder is held until the message has left (`mail_logic::follow_up`).

use dioxus::prelude::*;
use jiff::{Timestamp, tz::TimeZone};
use mail_logic::when::HourCycle;

use super::page::{Float, Page};
use super::props::ChoiceRow;
use mail_ui_kit::menu::{MenuItem, Right};
use mail_ui_kit::menus::when_words;
use mail_ui_kit::widgets::when_picker::WhenPopover;
use mail_ui_model::copy;
use ui_components::host::measure::MountedRef;
use ui_components::prelude::*;

/// The Remind menu's key for "Off".
pub const OFF_KEY: &str = "off";
/// And for Choose Time….
pub const PICK_KEY: &str = "at";

/// Whether, and when, Send asks to be reminded if nobody answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Remind {
    Off,
    /// One of [`mail_logic::follow_up::CHOICES`], by its key, counted from when the message leaves.
    After(&'static str),
    /// A time picked in Choose Time….
    At(Timestamp),
}

impl Remind {
    /// The reminder's time for a message leaving at `leaves`, or `None` for no reminder. A picked
    /// time that is not after the message leaves is refused, in words.
    pub fn due(
        self,
        leaves: Timestamp,
        zone: &TimeZone,
        clock: HourCycle,
    ) -> Result<Option<Timestamp>, String> {
        match self {
            Remind::Off => Ok(None),
            Remind::After(key) => mail_logic::follow_up::due(key, leaves, zone, clock)
                .map(Some)
                .map_err(String::from),
            Remind::At(at) if at <= leaves => Err(format!(
                "The reminder, {}, comes before the message leaves. Pick a later time.",
                when_words(at, leaves, zone, clock)
            )),
            Remind::At(at) => Ok(Some(at)),
        }
    }

    /// What the row's button says.
    pub fn shown(self, now: Timestamp, zone: &TimeZone, clock: HourCycle) -> String {
        match self {
            Remind::Off => "Off".to_owned(),
            Remind::After(key) => mail_logic::follow_up::CHOICES
                .iter()
                .find(|(choice, _)| *choice == key)
                .map(|(_, says)| format!("{says}, if no reply"))
                .unwrap_or_default(),
            Remind::At(at) => format!("{}, if no reply", when_words(at, now, zone, clock)),
        }
    }
}

/// The reminder's choices: the named times, each with the date it means if the message left now,
/// then Choose Time…, the current one checked. What Send ▾ › Remind Me If No Reply lists.
pub(crate) fn remind_choices(
    remind: Remind,
    now: Timestamp,
    zone: &TimeZone,
    clock: HourCycle,
) -> Vec<MenuItem> {
    let row = |key: &str, icon, name: &str, help: Option<String>, on: bool| MenuItem {
        help,
        right: Right::Check(on),
        ..MenuItem::icon(key, icon, name)
    };
    let mut items: Vec<MenuItem> = mail_logic::follow_up::CHOICES
        .iter()
        .filter_map(|(key, says)| {
            let at = mail_logic::follow_up::due(key, now, zone, clock).ok()?;
            Some(row(
                key,
                Icon::Bell,
                says,
                Some(when_words(at, now, zone, clock)),
                remind == Remind::After(key),
            ))
        })
        .collect();
    let (help, on) = match remind {
        Remind::At(at) => (Some(when_words(at, now, zone, clock)), true),
        _ => (None, false),
    };
    items.push(row(
        PICK_KEY,
        Icon::Clock,
        copy::menus::CHOOSE_TIME,
        help,
        on,
    ));
    items
}

/// The Remind row's menu: "Off" first, which is the way back to the default, then the choices.
pub fn remind_items(
    remind: Remind,
    now: Timestamp,
    zone: &TimeZone,
    clock: HourCycle,
) -> Vec<MenuItem> {
    let mut items = vec![MenuItem {
        right: Right::Check(remind == Remind::Off),
        ..MenuItem::icon(OFF_KEY, Icon::X, "Off")
    }];
    items.extend(remind_choices(remind, now, zone, clock));
    items
}

/// A choice from the Remind menu or from Send ▾ › Remind Me If No Reply.
pub fn pick_remind(page: &mut Page, key: &str) {
    if key == PICK_KEY {
        page.float = Float::PickRemind;
        return;
    }
    if key == OFF_KEY {
        page.remind = Remind::Off;
    } else if let Some((choice, _)) = mail_logic::follow_up::CHOICES
        .iter()
        .find(|(choice, _)| *choice == key)
    {
        page.remind = Remind::After(choice);
    }
    page.touch();
    page.float = Float::Closed;
}

/// A time picked: the reminder.
pub(crate) fn choose_remind(page: &mut Page, at: Timestamp) {
    page.remind = Remind::At(at);
    page.float = Float::Closed;
    page.touch();
}

/// The Remind row, only while a reminder is set: when it comes, and the menu that turns it Off.
#[component]
pub(crate) fn RemindRow(page: Signal<Page>) -> Element {
    let remind = page.read().remind;
    if remind == Remind::Off {
        return rsx! {};
    }
    let now = mail_ui_kit::clock::now();
    let hours = mail_ui_kit::clock::hours();
    let items = remind_items(remind, now, &jiff::tz::TimeZone::system(), hours);
    let shown = remind.shown(now, &jiff::tz::TimeZone::system(), hours);
    rsx! {
        ChoiceRow {
            page,
            label: "Remind",
            row: "remind",
            value: shown,
            float: Float::Remind,
            items,
            on_pick: move |key: String| {
                let mut page = page;
                pick_remind(&mut page.write(), &key);
            },
        }
    }
}

/// Choose Time… for the reminder: the picker hung from `anchor`. Closed without a choice, it
/// leaves the reminder as it was.
#[component]
pub fn PickRemind(page: Signal<Page>, anchor: Option<MountedRef>) -> Element {
    let start = match page.read().remind {
        Remind::At(at) => Some(at),
        _ => None,
    };
    rsx! {
        WhenPopover {
            anchor: mail_ui_kit::menu::anchor_at(anchor),
            start,
            take: copy::controls::REMIND_ME,
            on_chosen: move |at: Timestamp| choose_remind(&mut page.write(), at),
            on_close: move |()| page.write().float = Float::Closed,
        }
    }
}
