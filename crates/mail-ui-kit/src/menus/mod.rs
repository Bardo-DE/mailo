//! The menus a row opens when a click needs a payload.
//!
//! A label, a snooze time and a reminder's time are not things a button can carry, so the row opens one of these
//! instead of performing the operation itself. Split from [`super::app`].
//!
//! Both are plain lists of words: no header restating what was picked to open them, and no
//! glyph repeated down every row (design-language §2.2, §2.6).

mod further;
mod redirect;
pub use further::FurtherMenus;

use crate::menu::{Floating, MenuItem, MenuKey, Right, anchor_for, menu_key, palette_groups};
use crate::motion::act_all;
use crate::motion::with_selection;
use crate::picks::label_all;
use crate::style::css;
use crate::view::Shell;
use crate::widgets::pick_list::PickList;
use dioxus::prelude::*;
use jiff::{Timestamp, tz::TimeZone};
use mail_domain::*;
use mail_logic::when::HourCycle;
use mail_ui_model::copy;
use ui_components::base::geometry::placement::{Align, Side};
use ui_components::components::content::avatar::AvatarSize;
use ui_components::components::fields::text_field_model::Invalid;
use ui_components::host::measure::{Anchor, MountedRef};
use ui_components::motion::detail::stamp::EventStamp;
use ui_components::prelude::*;
use ui_components::root::common::Common;
use ui_components::root::pass_through::ExtraClass;

/// The four times the snooze menu offers, as `(what it says, the phrase it means)`.
const SNOOZE: &[(&str, &str)] = &[
    (copy::menus::LATER_TODAY, "later"),
    (copy::menus::TOMORROW, "tomorrow"),
    (copy::menus::THIS_WEEKEND, "weekend"),
    (copy::menus::NEXT_WEEK, "monday"),
];

/// The snooze menu's key for Choose Time…, which no phrase is.
pub const CHOOSE: &str = "choose";

/// The time a snooze lands on, short enough for the end of a menu row: `19:30` (or `7:30 PM`)
/// today or tomorrow (the name says which), `Sat 09:00` within the week, `Mon 12 Oct` past it.
///
/// The one menu that wrote twelve hours while every other time in the window wrote
/// twenty-four; now the hour is `clock`'s, as everywhere else.
pub fn snooze_hint(at: Timestamp, now: Timestamp, zone: &TimeZone, clock: HourCycle) -> String {
    let there = at.to_zoned(zone.clone());
    let days = now
        .to_zoned(zone.clone())
        .date()
        .duration_until(there.date())
        .as_hours()
        / 24;
    let hour = mail_logic::when::time_of_day(&there, clock);
    match days {
        ..=1 => hour,
        2..=6 => format!("{} {hour}", there.strftime("%a")),
        _ => there.strftime("%a %-d %b").to_string(),
    }
}

/// The one wording for a time something waits until, which lives in `mail_logic::when`.
pub use mail_logic::when::upcoming as when_words;

/// [`when_words`] inside a sentence: "Scheduled for tomorrow 08:00".
pub fn when_in_sentence(
    at: Timestamp,
    now: Timestamp,
    zone: &TimeZone,
    clock: HourCycle,
) -> String {
    let words = mail_logic::when::upcoming(at, now, zone, clock);
    for day in ["Yesterday", "Today", "Tomorrow"] {
        if let Some(rest) = words.strip_prefix(day) {
            return format!("{}{rest}", day.to_lowercase());
        }
    }
    words
}

/// The snooze menu's rows: the four times, each with [`snooze_hint`] of
/// [`mail_logic::snooze::snooze_until`] at its end, then Choose Time….
pub fn snooze_items(now: Timestamp, zone: &TimeZone, clock: HourCycle) -> Vec<MenuItem> {
    let row = |key: &str, name: &str, right: Right| MenuItem {
        right,
        ..MenuItem::plain(key, name)
    };
    SNOOZE
        .iter()
        .filter_map(|(says, phrase)| {
            let at = mail_logic::snooze::snooze_until(phrase, now, zone).ok()?;
            Some(row(
                phrase,
                says,
                Right::Hint(snooze_hint(at, now, zone, clock)),
            ))
        })
        .chain([row(CHOOSE, copy::menus::CHOOSE_TIME, Right::None)])
        .collect()
}

/// The time a phrase typed into Choose Time… names, if it is one still to come. Read as
/// `mailo snooze` reads it, so "fri 17:00" means the same in both.
pub fn chosen_time(
    typed: &str,
    now: Timestamp,
    zone: &TimeZone,
    clock: HourCycle,
) -> Result<Timestamp, String> {
    if typed.trim().is_empty() {
        return Err(copy::fields::TYPE_A_TIME.to_owned());
    }
    let at = mail_logic::snooze::snooze_until(typed, now, zone)?;
    if at <= now {
        return Err(copy::errors::time_passed(&when_words(at, now, zone, clock)));
    }
    Ok(at)
}

/// The reminder menu's rows: the named times ([`mail_logic::follow_up::CHOICES`]), each with
/// [`snooze_hint`] of when it comes due at its end, then Choose Time….
pub fn reminder_items(now: Timestamp, zone: &TimeZone, clock: HourCycle) -> Vec<MenuItem> {
    let row = |key: &str, name: &str, right: Right| MenuItem {
        right,
        ..MenuItem::plain(key, name)
    };
    mail_logic::follow_up::CHOICES
        .iter()
        .filter_map(|(key, says)| {
            let at = mail_logic::follow_up::due(key, now, zone, clock).ok()?;
            Some(row(
                key,
                says,
                Right::Hint(snooze_hint(at, now, zone, clock)),
            ))
        })
        .chain([row(CHOOSE, copy::menus::CHOOSE_TIME, Right::None)])
        .collect()
}

/// The time a phrase typed into the reminder's Choose Time… names, if it is one still to come.
pub fn chosen_reminder(
    typed: &str,
    now: Timestamp,
    zone: &TimeZone,
    clock: HourCycle,
) -> Result<Timestamp, String> {
    if typed.trim().is_empty() {
        return Err(copy::fields::TYPE_A_TIME.to_owned());
    }
    mail_logic::follow_up::due(typed, now, zone, clock).map_err(String::from)
}

/// The label menu's rows, including "Create “…”" when `typed` names nothing we have.
pub fn label_items(
    known: &[(String, LabelId)],
    summary: &ThreadSummary,
    typed: &str,
) -> Vec<MenuItem> {
    let mut items: Vec<MenuItem> = mail_core::client::conversation::label_choices(known, summary)
        .into_iter()
        .map(|choice| MenuItem {
            right: Right::Check(choice.membership == Membership::In),
            ..MenuItem::plain(choice.id.to_string(), choice.name)
        })
        .collect();
    let typed = typed.trim();
    let known_name = known
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case(typed));
    if !typed.is_empty() && !known_name {
        items.push(MenuItem {
            help: Some("New label".to_owned()),
            ..MenuItem::plain(format!("create:{typed}"), format!("Create “{typed}”"))
        });
    }
    items
}

/// When to bring a conversation back, anchored to the button that asked: four times, and
/// Choose Time… for any other, typed where the menu stood.
#[component]
pub(crate) fn SnoozeMenu(
    on: On,
    shell: Signal<Shell>,
    anchor: Option<MountedRef>,
    /// The snooze button's rect once measured, which wins over `anchor`.
    #[props(default)]
    placed: Option<Rect>,
) -> Element {
    let mut done = move || shell.write().further = None;
    // Choose Time… picked: the field stands where the menu stood.
    let mut choosing = use_signal(|| false);
    // The whole selection when this row is picked, as one gesture, through the op `mailo snooze`
    // applies; only the undo, the curl and the toast are the window's.
    let snooze = move |at: Timestamp| {
        let client = crate::live::client();
        let ops = with_selection(shell, on)
            .into_iter()
            .map(|on| (on, Op::SetSnooze(Snooze::Until(at))))
            .collect();
        act_all(&client, shell, ops);
    };
    if choosing() {
        return rsx! {
            ChooseTime {
                anchor: anchor_for(anchor, placed),
                asking: Asking::Snooze,
                on_chosen: move |at: Timestamp| {
                    done();
                    snooze(at);
                },
                on_close: move |()| done(),
            }
        };
    }
    let now = crate::clock::now();
    // The Mac's menu has no second line, so each choice says its time at its trailing end.
    let items = snooze_items(now, &jiff::tz::TimeZone::system(), crate::clock::hours());
    rsx! {
        Floating {
            anchor,
            placed,
            title: String::new(),
            items,
            on_pick: move |phrase: String| {
                if phrase == CHOOSE {
                    choosing.set(true);
                    return;
                }
                match mail_logic::snooze::snooze_until(&phrase, crate::clock::now(), &jiff::tz::TimeZone::system()) {
                    Ok(at) => {
                        done();
                        snooze(at);
                    }
                    // The vocabulary is fixed and the clock is the only other input, so this
                    // is "the year 262143 has no tomorrow".
                    Err(why) => log::warn!("snooze: {why}"),
                }
            },
            // A pick closes the menu after it is heard; Choose Time… leaves its field up.
            on_close: move |_| {
                if !choosing() {
                    done();
                }
            },
        }
    }
}

/// When to bring a conversation back if nobody answers it, anchored to the button that asked: the
/// named times, and Choose Time… for any other, typed where the menu stood.
#[component]
pub(crate) fn RemindMenu(
    on: On,
    shell: Signal<Shell>,
    anchor: Option<MountedRef>,
    /// The opener's rect once measured, which wins over `anchor`.
    #[props(default)]
    placed: Option<Rect>,
) -> Element {
    let mut done = move || shell.write().further = None;
    // Choose Time… picked: the field stands where the menu stood.
    let mut choosing = use_signal(|| false);
    // The whole selection when this row is picked, as one gesture.
    let remind = move |at: Timestamp| {
        let client = crate::live::client();
        let set = crate::clock::now();
        let ops = with_selection(shell, on)
            .into_iter()
            .map(|on| (on, mail_logic::follow_up::remind(at, set)))
            .collect();
        act_all(&client, shell, ops);
    };
    if choosing() {
        return rsx! {
            ChooseTime {
                anchor: anchor_for(anchor, placed),
                asking: Asking::Reminder,
                on_chosen: move |at: Timestamp| {
                    done();
                    remind(at);
                },
                on_close: move |()| done(),
            }
        };
    }
    let now = crate::clock::now();
    let items = reminder_items(now, &jiff::tz::TimeZone::system(), crate::clock::hours());
    rsx! {
        Floating {
            anchor,
            placed,
            title: String::new(),
            items,
            on_pick: move |key: String| {
                if key == CHOOSE {
                    choosing.set(true);
                    return;
                }
                match mail_logic::follow_up::due(&key, crate::clock::now(), &jiff::tz::TimeZone::system(), crate::clock::hours()) {
                    Ok(at) => {
                        done();
                        remind(at);
                    }
                    // The vocabulary is fixed and the clock is the only other input, as for a
                    // snooze.
                    Err(why) => log::warn!("remind: {why}"),
                }
            },
            // A pick closes the menu after it is heard; Choose Time… leaves its field up.
            on_close: move |_| {
                if !choosing() {
                    done();
                }
            },
        }
    }
}

/// What a typed time is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asking {
    Snooze,
    Reminder,
}

impl Asking {
    fn read(
        self,
        typed: &str,
        now: Timestamp,
        zone: &TimeZone,
        clock: HourCycle,
    ) -> Result<Timestamp, String> {
        match self {
            Asking::Snooze => chosen_time(typed, now, zone, clock),
            Asking::Reminder => chosen_reminder(typed, now, zone, clock),
        }
    }
}

/// Choose Time…: a popover with one field taking a time in words, and under it the time it reads
/// or why it reads none. Return takes it; Esc or a click away closes it, doing nothing.
#[component]
fn ChooseTime(
    anchor: Anchor,
    asking: Asking,
    on_chosen: EventHandler<Timestamp>,
    on_close: EventHandler<()>,
) -> Element {
    let mut typed = use_signal(String::new);
    let now = crate::clock::now();
    let hours = crate::clock::hours();
    let reading = asking.read(&typed(), now, &jiff::tz::TimeZone::system(), hours);
    // What it reads is help under the field; a phrase it cannot read is the field's own refusal.
    let (validity, says) = match &reading {
        Ok(at) => {
            let when = when_in_sentence(*at, now, &jiff::tz::TimeZone::system(), hours);
            let says = match asking {
                Asking::Snooze => copy::fields::back_at(&when),
                Asking::Reminder => copy::fields::back_if_unanswered(&when),
            };
            (Validity::Valid, Some(says))
        }
        Err(why) if typed().trim().is_empty() => (Validity::Valid, Some(why.clone())),
        Err(why) => (
            Validity::Invalid(Invalid {
                message: why.clone().into(),
                stamp: EventStamp(u32::try_from(typed().len()).unwrap_or(0)),
            }),
            None,
        ),
    };
    rsx! {
        Popover {
            anchor,
            placement: Placement::new(Side::Bottom, Align::Start),
            gap: Px(4.0),
            arrow: false,
            onclose: move |()| on_close.call(()),
            div {
                class: css::popover_form,
    "data-ask": match asking {
        Asking::Snooze => "time",
        Asking::Reminder => "reminder",
    },
                onkeydown: move |event: KeyboardEvent| {
                    // A key pressed while an input method composes is the input method's.
                    if event.is_composing() {
                        return;
                    }
                    match menu_key(&event.key().to_string()) {
                        Some(MenuKey::Enter) => {
                            event.prevent_default();
                            if let Ok(at) = asking.read(&typed(), crate::clock::now(), &jiff::tz::TimeZone::system(), hours) {
                                on_chosen.call(at);
                            }
                        }
                        Some(MenuKey::Escape) => {
                            event.stop_propagation();
                            on_close.call(());
                        }
                        _ => {}
                    }
                },
                TextField {
                    label: match asking {
                        Asking::Snooze => copy::fields::SNOOZE_UNTIL,
                        Asking::Reminder => copy::fields::REMIND_AT,
                    }
                    .to_owned(),
                    placeholder: match asking {
                        Asking::Snooze => copy::fields::A_TIME,
                        Asking::Reminder => copy::fields::A_REMINDER_TIME,
                    }
                    .to_owned(),
                    value: typed(),
                    validity,
                    help: says.map(TextLine::from),
                    focus: FieldFocus::OnMount,
                    oninput: move |value: String| typed.set(value),
                    common: Common { extra_class: ExtraClass::parse(css::pick_field).ok(), ..Common::default() },
                }
            }
        }
    }
}

/// The labels on this conversation, and the ones it could wear: a checklist that stays open as
/// each is put on or taken off, anchored to the button that opened it.
#[component]
pub fn LabelMenu(
    on: On,
    summary: ThreadSummary,
    shell: Signal<Shell>,
    anchor: Option<MountedRef>,
    /// The Label button's rect once measured, which wins over `anchor`.
    #[props(default)]
    placed: Option<Rect>,
) -> Element {
    let mut done = move || shell.write().further = None;
    // A pick that makes a label closes the menu before the label is made, so what follows a pick
    // runs in the scope that holds the menus, which stays.
    let home = use_hook(|| dioxus::core::parent_scope().unwrap_or(ScopeId::ROOT));
    // The labels are in memory, so the list narrows on every keystroke. Escape closes the list
    // whatever the field holds, as in Move to (the UI kit's `PickList` owns the field's keys).
    let mut typed = use_signal(String::new);
    let own = shell.read().labels_of(&summary.account);
    let (create, base): (Vec<MenuItem>, Vec<MenuItem>) = label_items(&own, &summary, &typed())
        .into_iter()
        .partition(|item| item.key.starts_with("create:"));
    let mut items = crate::menu::narrowed(&base, &typed());
    items.extend(create);
    let account = summary.account.clone();
    let empty = if own.is_empty() {
        copy::empty::NO_LABELS
    } else {
        copy::empty::NO_LABEL_MATCHES
    };
    rsx! {
        PickList {
            anchor: anchor_for(anchor, placed),
            label: copy::headers::LABELS,
            placeholder: copy::menus::FIND_A_LABEL,
            query: typed(),
            groups: palette_groups(&items, AvatarSize::Size22, None),
            empty,
            oninput: move |value: String| typed.set(value),
            onpick: move |key: String| {
                let client = crate::live::client();
                let account = account.clone();
                // A label is one account's, so a picked row on another account is left alone.
                let picked = with_selection(shell, on);
                if key.starts_with("create:") {
                    done();
                }
                dioxus::core::Runtime::current().in_scope(home, || {
                    spawn(async move {
                        let mut targets: Vec<On> = Vec::with_capacity(picked.len());
                        for one in picked {
                            if one == on
                                || crate::move_to::account_of(&client, one.thread()).await
                                    == Some(account.clone())
                            {
                                targets.push(one);
                            }
                        }
                        if let Some(name) = key.strip_prefix("create:") {
                            // Made off the thread that draws, and put on the conversations once it is.
                            let keep = mail_core::client::act::Keep::Label {
                                account: account.clone(),
                                name: name.to_owned(),
                            };
                            let Some(mail_core::client::Acted {
                                done: Ok(Some(created)),
                                ..
                            }) = client.act(keep).await
                            else {
                                crate::motion::tell(
                                    copy::errors::LABEL_NOT_MADE.to_owned(),
                                    crate::motion::Follow::Nothing,
                                );
                                return;
                            };
                            let ops = targets
                                .into_iter()
                                .map(|on| (on, Op::Label(created, Membership::In)))
                                .collect();
                            act_all(&client, shell, ops);
                            return;
                        }
                        let Some(which) = shell
                            .read()
                            .labels
                            .iter()
                            .find(|(_, id)| id.to_string() == key)
                            .map(|(_, id)| *id)
                        else {
                            return;
                        };
                        label_all(&client, shell, &targets, which).await;
                    });
                });
            },
            onclose: move |()| done(),
        }
    }
}
