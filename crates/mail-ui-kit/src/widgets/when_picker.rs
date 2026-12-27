//! `WhenPicker`: the one way a day and a time are picked: wheels side by side, and under them the
//! button that takes what they stand on.
//!
//! A moment is a day, an hour and a minute; a date with no time is a day, a month and a year. Up
//! and Down turn the wheel the keyboard is on, Left and Right move between them.

stylance::import_style!(pub(super) css, "when_picker.css");

use crate::host::Host;
use crate::menu::{MenuKey, menu_key};
use crate::press::on_primary;
use crate::widgets::when_wheel::Wheel;
use dioxus::prelude::*;
use jiff::civil::{Date, DateTime};
use jiff::{Timestamp, ToSpan, tz::TimeZone};
use mail_logic::when::hour_name;
use mail_ui_model::copy;
use ui_components::base::geometry::placement::{Align, Side};
use ui_components::components::controls::button_model::{Answers, Bezel, ImagePosition};
use ui_components::host::measure::{Anchor, MountedRef};
use ui_components::prelude::*;
use ui_components::root::common::Common;
use ui_components::style::tokens::control_size::ControlSize;

/// The moment `at` is in `zone`; a clock reading the zone skips is the one just after the gap.
pub fn instant(at: DateTime, zone: &TimeZone) -> Option<Timestamp> {
    zone.to_ambiguous_zoned(at)
        .compatible()
        .ok()
        .map(|at| at.timestamp())
}

/// The minutes offered: every fifth, and `held` where it is none of them.
fn minutes(held: i8) -> Vec<i8> {
    let mut all: Vec<i8> = (0..60).step_by(5).collect();
    if let Err(at) = all.binary_search(&held) {
        all.insert(at, held);
    }
    all
}

/// The first year a date can be in: no mail is older.
const FIRST_YEAR: i64 = 1970;

/// What is being picked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Picks {
    /// A moment still to come.
    #[default]
    ToCome,
    /// Any moment, one gone by too.
    Any,
    /// Any day, with no time.
    Day,
}

/// A day on its wheel, `away` days from `today`: by name when it is beside it, with its year when
/// it is most of one away.
fn day_name(today: Date, away: i64) -> Option<String> {
    let day = today.checked_add(away.days()).ok()?;
    Some(match away {
        -1 => copy::fields::YESTERDAY.to_owned(),
        0 => copy::fields::TODAY.to_owned(),
        1 => copy::fields::TOMORROW.to_owned(),
        _ if away.abs() < 300 => day.strftime("%a %-d %b").to_string(),
        _ => day.strftime("%-d %b %Y").to_string(),
    })
}

/// `row` of a wheel that goes round after `count`, as a clock's do, counted from nought.
fn round(row: i64, count: i64) -> i8 {
    // What is left of a division by a day's hours or a month's days fits.
    i8::try_from(row.rem_euclid(count)).unwrap_or(0)
}

/// The picker, standing on `start`. `take` names the button, which hands `on_chosen` the moment.
/// Return takes it too, from any of the wheels.
#[component]
pub fn WhenPicker(
    start: Timestamp,
    picks: Picks,
    take: String,
    on_chosen: EventHandler<Timestamp>,
) -> Element {
    let opened = use_hook(|| start.to_zoned(TimeZone::system()).datetime());
    let at = use_signal(|| opened);
    let mut now = use_signal(crate::clock::now);
    let chosen = at();
    let taken = move |now: Timestamp| {
        // Left as it opened it is that very moment, where a clock reading may be two.
        let due = if at() == opened {
            Some(start)
        } else {
            instant(at(), &TimeZone::system())
        };
        due.filter(|due| picks != Picks::ToCome || *due > now)
    };
    let due = taken(now());
    let mut take_it = move || {
        // The moment may have gone by while the picker stood open, which the button then says.
        now.set(crate::clock::now());
        if let Some(due) = taken(*now.peek()) {
            on_chosen.call(due);
        }
    };
    rsx! {
        div { class: css::when_picker, "data-picked": "{chosen}",
            div {
                class: css::when_wheels,
                onmounted: |_| Host::focus_after_task("[data-wheel=\"0\"]"),
                onkeydown: move |event: KeyboardEvent| {
                    if menu_key(&event.key().to_string()) == Some(MenuKey::Enter) {
                        event.prevent_default();
                        event.stop_propagation();
                        // A Return still held from what opened the picker chooses nothing.
                        if !event.is_auto_repeating() {
                            take_it();
                        }
                    }
                },
                if picks == Picks::Day {
                    DateWheels { at }
                } else {
                    MomentWheels { at, picks }
                }
            }
            Button {
                label: take,
                answers: Answers::Return,
                size: ControlSize::Small,
                availability: if due.is_some() { Availability::Enabled } else { Availability::Disabled },
                common: crate::common::tagged("when", "take"),
                title: due.is_none().then(|| copy::fields::ALREADY_PASSED.to_owned()),
                onclick: on_primary(take_it),
            }
        }
    }
}

/// The day, counted from today, and the hour and the minute.
#[component]
fn MomentWheels(at: Signal<DateTime>, picks: Picks) -> Element {
    let mut at = at;
    // The day it opened on, which the day's wheel counts from, and the minutes it offers: both of
    // when it opened, so nothing on a wheel changes as it turns.
    let today = use_hook(|| crate::clock::now().to_zoned(TimeZone::system()).date());
    let offered = use_hook(|| minutes(at.peek().minute()));
    let clock = crate::clock::hours();
    let held = *at.peek();
    let away = (held.date() - today).get_days();
    let stood = offered.iter().position(|minute| *minute == held.minute());
    let shown = offered.clone();
    let minute_at = move |offered: &[i8], row: i64| {
        i64::try_from(offered.len()).ok().and_then(|count| {
            offered
                .get(usize::try_from(round(row, count)).ok()?)
                .copied()
        })
    };
    rsx! {
        Wheel {
            place: 0,
            label: copy::aria::DAY,
            wide: true,
            row: i64::from(away),
            says: move |row: i64| if picks == Picks::ToCome && row < 0 { None } else { day_name(today, row) },
            onpick: move |row: i64| {
                let time = at.peek().time();
                if let Ok(day) = today.checked_add(row.days()) {
                    at.set(day.to_datetime(time));
                }
            },
        }
        Wheel {
            place: 1,
            label: copy::aria::HOUR,
            row: i64::from(held.hour()),
            says: move |row: i64| Some(hour_name(round(row, 24), clock)),
            onpick: move |row: i64| {
                let held = *at.peek();
                at.set(held.date().at(round(row, 24), held.minute(), 0, 0));
            },
        }
        Wheel {
            place: 2,
            label: copy::aria::MINUTE,
            // The minute it opened on is one of those offered.
            row: stood.and_then(|at| i64::try_from(at).ok()).unwrap_or(0),
            says: move |row: i64| minute_at(&shown, row).map(|minute| format!("{minute:02}")),
            onpick: move |row: i64| {
                let held = *at.peek();
                if let Some(minute) = minute_at(&offered, row) {
                    at.set(held.date().at(held.hour(), minute, 0, 0));
                }
            },
        }
    }
}

/// `held` with its year, month and day changed; a day the month does not have is its last.
fn redated(held: DateTime, year: i16, month: i8, day: i8) -> Option<DateTime> {
    let first = Date::new(year, month, 1).ok()?;
    let day = Date::new(year, month, day.min(first.days_in_month())).ok()?;
    Some(day.to_datetime(held.time()))
}

/// The day of the month, the month and the year: a date may be years back.
#[component]
fn DateWheels(at: Signal<DateTime>) -> Element {
    let mut at = at;
    let mut turn_to = move |year: i16, month: i8, day: i8| {
        let held = *at.peek();
        if let Some(next) = redated(held, year, month, day) {
            at.set(next);
        }
    };
    let held = at();
    let days = held.date().days_in_month();
    rsx! {
        Wheel {
            place: 0,
            label: copy::aria::DAY,
            row: i64::from(held.day()) - 1,
            round: i64::from(days),
            says: move |row: i64| Some((round(row, i64::from(days)) + 1).to_string()),
            onpick: move |row: i64| {
                let held = *at.peek();
                turn_to(held.year(), held.month(), round(row, i64::from(days)) + 1);
            },
        }
        Wheel {
            place: 1,
            label: copy::aria::MONTH,
            row: i64::from(held.month()) - 1,
            says: move |row: i64| {
                Date::new(2000, round(row, 12) + 1, 1).ok().map(|month| month.strftime("%b").to_string())
            },
            onpick: move |row: i64| {
                let held = *at.peek();
                turn_to(held.year(), round(row, 12) + 1, held.day());
            },
        }
        Wheel {
            place: 2,
            label: copy::aria::YEAR,
            row: i64::from(held.year()),
            says: move |row: i64| (FIRST_YEAR..=9999).contains(&row).then(|| row.to_string()),
            onpick: move |row: i64| {
                let held = *at.peek();
                if let Ok(year) = i16::try_from(row) {
                    turn_to(year, held.month(), held.day());
                }
            },
        }
    }
}

/// The picker in a popover hung from `anchor`, on `start` or, without one it can take,
/// tomorrow morning.
/// Escape or a click away closes it, doing nothing.
#[component]
pub fn WhenPopover(
    anchor: Anchor,
    start: Option<Timestamp>,
    #[props(default)] picks: Picks,
    #[props(into)] take: String,
    on_chosen: EventHandler<Timestamp>,
    on_close: EventHandler<()>,
) -> Element {
    let now = crate::clock::now();
    // One gone by is no place to start from where only a moment to come can be taken.
    let start = start.filter(|at| picks != Picks::ToCome || *at > now);
    let start = start.unwrap_or_else(|| {
        // Only the last day a calendar holds has no tomorrow.
        mail_logic::snooze::snooze_until("tomorrow", now, &TimeZone::system()).unwrap_or(now)
    });
    rsx! {
        Popover {
            anchor,
            placement: Placement::new(Side::Bottom, Align::Start),
            gap: Px(4.0),
            arrow: false,
            onclose: move |()| on_close.call(()),
            div {
                "data-ask": "when",
                onkeydown: move |event: KeyboardEvent| {
                    if menu_key(&event.key().to_string()) == Some(MenuKey::Escape) {
                        event.stop_propagation();
                        on_close.call(());
                    }
                },
                WhenPicker { start, picks, take, on_chosen }
            }
        }
    }
}

/// A form's time: a button saying what is chosen, which opens the picker, and one that takes the
/// choice away where it may be none.
#[component]
pub fn WhenButton(
    /// What the time is, for a screen reader.
    #[props(into)]
    label: String,
    value: Option<Timestamp>,
    /// What the button says: the time in words, or what having none means.
    shown: String,
    /// Where the picker stands while nothing is chosen; tomorrow morning without it.
    #[props(default)]
    start: Option<Timestamp>,
    #[props(default)] picks: Picks,
    on_chosen: EventHandler<Timestamp>,
    #[props(default)] on_clear: Option<EventHandler<()>>,
    #[props(default)] availability: Availability,
) -> Element {
    let mut open = use_signal(|| false);
    let mut button = use_signal(|| None::<MountedRef>);
    rsx! {
        Button {
            label: shown.clone(),
            icon: Icon::Clock,
            popup: HasPopup::Dialog,
            availability,
            common: Common {
                aria_label: Some(copy::aria::holding(&label, &shown)),
                mounted: Some(EventHandler::new(move |event: MountedEvent| {
                    button.set(Some(MountedRef(event.data())));
                })),
                ..Common::default()
            },
            onclick: on_primary(move || open.toggle()),
        }
        if let (Some(clear), Some(_)) = (on_clear, value) {
            Button {
                bezel: Bezel::Toolbar,
                image: ImagePosition::Only,
                availability,
                icon: Icon::X,
                label: copy::aria::clear(&label),
                title: copy::aria::clear(&label),
                onclick: on_primary(move || clear.call(())),
            }
        }
        if open() {
            WhenPopover {
                anchor: crate::menu::anchor_at(button()),
                start: value.or(start),
                picks,
                take: copy::controls::CHOOSE,
                on_chosen: move |at: Timestamp| {
                    open.set(false);
                    on_chosen.call(at);
                },
                on_close: move |()| open.set(false),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{day_name, instant, minutes, redated, round};
    use jiff::civil::date;
    use jiff::tz::TimeZone;

    #[test]
    fn a_day_is_named_by_how_far_it_is() {
        let today = date(2026, 12, 28);
        for (away, want) in [
            (-1, "Yesterday"),
            (0, "Today"),
            (1, "Tomorrow"),
            (4, "Fri 1 Jan"),
            (400, "1 Feb 2028"),
        ] {
            assert_eq!(day_name(today, away).as_deref(), Some(want), "{away}");
        }
    }

    #[test]
    fn a_day_the_month_lacks_is_its_last() {
        let held = date(2026, 1, 31).at(9, 0, 0, 0);
        assert_eq!(
            redated(held, 2026, 2, 31),
            Some(date(2026, 2, 28).at(9, 0, 0, 0))
        );
        assert_eq!(
            redated(held, 2028, 2, 31),
            Some(date(2028, 2, 29).at(9, 0, 0, 0))
        );
    }

    #[test]
    fn a_wheel_goes_round_at_either_end() {
        for (row, want) in [(0, 0), (23, 23), (24, 0), (-1, 23), (-25, 23), (49, 1)] {
            assert_eq!(round(row, 24), want, "{row}");
        }
    }

    #[test]
    fn a_minute_that_is_no_fifth_is_offered_in_its_place() {
        assert_eq!(minutes(30).len(), 12);
        assert_eq!(minutes(7)[..4], [0, 5, 7, 10]);
    }

    /// The clocks go from 02:00 to 03:00 on this day in New York.
    #[test]
    fn a_time_the_clocks_skip_is_the_one_after() {
        let zone = TimeZone::get("America/New_York").unwrap();
        let at = instant(date(2026, 3, 8).at(2, 30, 0, 0), &zone).unwrap();
        assert_eq!(
            at.to_zoned(zone).datetime(),
            date(2026, 3, 8).at(3, 30, 0, 0)
        );
    }
}
