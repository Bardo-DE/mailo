//! Group and Row Properties, applied to the loaded page only, and the list toolbar's ⋯ that
//! holds them with Organise by Conversation and Sync Now.
//!
//! Neither Group nor Row Properties asks the client for a different query. Organise by
//! Conversation does: it is the place's own choice ([`super::organise`]), and a message to a row
//! is another list.

use std::collections::BTreeMap;
use ui_components::prelude::*;

use dioxus::prelude::*;
use mail_domain::{SortDir, ThreadSummary, Threading};
use mail_ui_kit::fetching::use_status;
use mail_ui_kit::menu::anchor_at;
use mail_ui_kit::press::on_primary;
use mail_ui_kit::view::{PageMenu, Shell};
use mail_ui_model::copy;
use mail_ui_model::settings::{GroupByDate, LabelChips, Snippets};
use std::borrow::Borrow;
use ui_components::components::controls::button_model::{Bezel, ImagePosition};
use ui_components::host::measure::MountedRef;
use ui_components::root::common::Common;
use ui_components::style::tokens::control_size::ControlSize;

/// One band of the loaded page: its rows, each a conversation's summary or something that holds
/// one (a message to a row holds its own, beside which message it is).
#[derive(Debug)]
pub struct Band<T = ThreadSummary> {
    pub title: Option<String>,
    pub threads: Vec<T>,
}

/// A row the list can band by date: the date that orders its list.
pub trait Dated: Borrow<ThreadSummary> {
    /// When the latest message arrived, unless the list is ordered by another time.
    fn date(&self) -> jiff::Timestamp {
        self.borrow().last_date
    }
}

impl Dated for ThreadSummary {}

/// Group `threads` the way the page menu says. The input order is the list order, by date
/// `dates`.
pub fn group_page<T: Dated>(
    threads: Vec<T>,
    by: GroupByDate,
    dates: SortDir,
    now: jiff::Timestamp,
    zone: &jiff::tz::TimeZone,
) -> Vec<Band<T>> {
    match by {
        GroupByDate::Off => vec![Band {
            title: None,
            threads,
        }],
        GroupByDate::On => date_bands(threads, dates, now, zone),
    }
}

pub fn by_key<T: Borrow<ThreadSummary>>(
    threads: Vec<T>,
    key: impl Fn(&ThreadSummary) -> String,
) -> Vec<Band<T>> {
    let mut order: Vec<String> = Vec::new();
    let mut bands: BTreeMap<String, Vec<T>> = BTreeMap::new();
    for thread in threads {
        let name = key(thread.borrow());
        if !bands.contains_key(&name) {
            order.push(name.clone());
        }
        bands.entry(name).or_default().push(thread);
    }
    order
        .into_iter()
        .map(|title| Band {
            threads: bands.remove(&title).unwrap_or_default(),
            title: Some(title),
        })
        .collect()
}

/// `threads` by day, the newest days first, or the oldest where the list is that way round.
pub fn date_bands<T: Dated>(
    threads: Vec<T>,
    dates: SortDir,
    now: jiff::Timestamp,
    zone: &jiff::tz::TimeZone,
) -> Vec<Band<T>> {
    let mut today = Vec::new();
    let mut yesterday = Vec::new();
    let mut week = Vec::new();
    let mut older = Vec::new();
    let today_date = now.to_zoned(zone.clone()).date();
    for thread in threads {
        let days = (today_date - thread.date().to_zoned(zone.clone()).date()).get_days();
        if days <= 0 {
            today.push(thread);
        } else if days == 1 {
            yesterday.push(thread);
        } else if days < 7 {
            week.push(thread);
        } else {
            older.push(thread);
        }
    }
    let mut bands = [
        (copy::headers::TODAY, today),
        (copy::headers::YESTERDAY, yesterday),
        (copy::headers::THIS_WEEK, week),
        (copy::headers::OLDER, older),
    ];
    if dates == SortDir::Asc {
        bands.reverse();
    }
    titled(bands)
}

pub fn titled<T, const N: usize>(bands: [(&str, Vec<T>); N]) -> Vec<Band<T>> {
    bands
        .into_iter()
        .filter(|(_, threads)| !threads.is_empty())
        .map(|(title, threads)| Band {
            title: Some(title.to_owned()),
            threads,
        })
        .collect()
}

/// What a row of the list's ⋯ asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum More {
    /// Band the loaded page by date, or stop.
    GroupByDate,
    /// List conversations, or a message to a row, in the place shown ([`super::organise`]).
    Conversations,
    /// Show or hide the line of the latest message on every row.
    Snippets,
    /// Show or hide the labels on every row.
    LabelChips,
    /// Fetch what the list shows.
    Sync,
    /// History's: ask whether to forget all of it.
    ClearHistory,
}

fn check(on: bool) -> Check {
    if on { Check::On } else { Check::Off }
}

/// The ⋯'s rows: Group by Date with a check while the page is banded (`group` is `None` where the
/// place offers no choice, and `dated` is whether it can be picked), Organise by Conversation with a check while the
/// place lists conversations (`organise` is `None` where the place offers no choice), then the
/// snippets' and the labels' Show or Hide (a pick switches it and leaves the menu up, so both can
/// be), then Sync Now with what the sync mark says under it. `sync` is `None` while the sidebar,
/// which holds the mark, is shown, and with only local folders in view.
pub fn more_items(
    group: Option<GroupByDate>,
    dated: Availability,
    organise: Option<Threading>,
    snippets: Snippets,
    label_chips: LabelChips,
    sync: Option<String>,
) -> Vec<MenuItem<More>> {
    let toggle = |pick: More, shown: bool, show: &str, hide: &str| {
        MenuItem::new(pick, if shown { hide } else { show }).with_keep_open(true)
    };
    let mut rows = Vec::new();
    if let Some(group) = group {
        rows.push(
            MenuItem::new(More::GroupByDate, copy::menus::GROUP_BY_DATE)
                .with_check(check(group.is_on()))
                .with_availability(dated),
        );
    }
    if let Some(threading) = organise {
        rows.push(
            MenuItem::new(More::Conversations, copy::menus::ORGANISE_BY_CONVERSATION)
                .with_check(check(threading == Threading::Threaded)),
        );
    }
    if !rows.is_empty() {
        rows.push(MenuItem::Separator);
    }
    rows.extend([
        toggle(
            More::Snippets,
            snippets.is_on(),
            copy::menus::SHOW_SNIPPETS,
            copy::menus::HIDE_SNIPPETS,
        ),
        toggle(
            More::LabelChips,
            label_chips.is_on(),
            copy::menus::SHOW_LABELS,
            copy::menus::HIDE_LABELS,
        ),
    ]);
    if let Some(said) = sync {
        let item = MenuItem::new(More::Sync, copy::menus::SYNC_NOW);
        rows.push(MenuItem::Separator);
        rows.push(match said.is_empty() {
            true => item,
            false => item.with_subtitle(said),
        });
    }
    rows
}

/// What the list menu changed, kept in `settings.toml` so the next window opens the same way.
/// Shown at once whatever the write does; a window with nowhere to write keeps it until it closes.
fn kept(edit: impl FnOnce(&mut mail_ui_model::settings::WindowSettings)) {
    mail_ui_kit::prefs::remember(|settings| edit(&mut settings.window));
}

/// The list toolbar's ⋯: what the list offers beyond New Message and Search, folded into one
/// menu so the header is its title and four icons. Grouping and the rows' parts are kept as settings ([`kept`]), so every window
/// opens with them. Sync Now is the sidebar's sync mark's press, so it is here only while the
/// sidebar is hidden; `syncs` is false with only local folders in view.
#[component]
pub fn ListMore(shell: Signal<Shell>, syncs: bool, side: mail_ui_kit::side::Side) -> Element {
    let open = shell.read().page_menu == PageMenu::More;
    let mut tool = use_signal(|| None::<MountedRef>);
    let line = use_status(shell);
    let items = if open {
        let sync =
            (syncs && !side.in_column()).then(|| line.map(|line| line.text).unwrap_or_default());
        let organise = shell.read().organises().then(|| shell.read().threading());
        let shown = shell.read();
        // Bands of dates are bands of the date order: under another order there is nothing to
        // group.
        let dated = match shown.sortable() && !shown.dated() {
            true => Availability::Disabled,
            false => Availability::Enabled,
        };
        let group = (!shown.lists_history()).then(|| shown.page_group());
        let mut rows = more_items(
            group,
            dated,
            organise,
            shown.snippets,
            shown.label_chips,
            sync,
        );
        if shown.lists_history() {
            rows.push(MenuItem::Separator);
            rows.push(MenuItem::new(
                More::ClearHistory,
                copy::menus::CLEAR_HISTORY,
            ));
        }
        rows
    } else {
        Vec::new()
    };
    rsx! {
        Button {
            bezel: Bezel::Toolbar,
            size: ControlSize::Large,
            image: ImagePosition::Only,
            label: copy::aria::MORE,
            title: Some(copy::tooltips::MORE.to_owned()),
            icon: Some(IconSource::Glyph(Icon::Ellipsis)),
            shown: open,
            common: Common {
                mounted: Some(EventHandler::new(move |event: MountedEvent| {
                    tool.set(Some(MountedRef(event.data())));
                })),
                ..Common::default()
            },
            onclick: on_primary(move || {
                let next = if shell.peek().page_menu == PageMenu::More {
                    PageMenu::Closed
                } else {
                    PageMenu::More
                };
                shell.write().page_menu = next;
            }),
        }
        if open {
            Menu::<More> {
                placement: MenuPlacement::Popup,
                anchor: anchor_at(tool()),
                items,
                common: Common {
                    aria_label: Some(copy::aria::LIST_OPTIONS.to_owned()),
                    ..Common::default()
                },
                onpick: move |pick: More| match pick {
                    More::GroupByDate => {
                        let group = {
                            let mut written = shell.write();
                            written.group = written.group.toggled();
                            written.page_menu = PageMenu::Closed;
                            written.group
                        };
                        kept(|window| window.group_by_date = group);
                    }
                    More::Conversations => {
                        shell.write().page_menu = PageMenu::Closed;
                        crate::list::organise::turn(shell);
                    }
                    // The menu stays up for the next toggle (`MenuItem::with_keep_open`).
                    More::Snippets => {
                        let snippets = {
                            let mut written = shell.write();
                            written.snippets = written.snippets.toggled();
                            written.snippets
                        };
                        kept(|window| window.snippets = snippets);
                    }
                    More::LabelChips => {
                        let label_chips = {
                            let mut written = shell.write();
                            written.label_chips = written.label_chips.toggled();
                            written.label_chips
                        };
                        kept(|window| window.label_chips = label_chips);
                    }
                    More::ClearHistory => {
                        shell.write().page_menu = PageMenu::Closed;
                        mail_ui_kit::history::ask_clear(shell);
                    }
                    More::Sync => {
                        shell.write().page_menu = PageMenu::Closed;
                        mail_ui_kit::fetching::sync_now(&shell.read());
                    }
                },
                onclose: move |()| shell.write().page_menu = PageMenu::Closed,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use mail_domain::*;

    fn thread(name: &str, email: &str, days_ago: i64, unread: bool) -> ThreadSummary {
        let now = jiff::civil::date(2026, 9, 23)
            .at(15, 0, 0, 0)
            .to_zoned(jiff::tz::TimeZone::UTC)
            .unwrap()
            .timestamp();
        ThreadSummary {
            subject: name.to_owned(),
            from: Some(Address {
                name: Some(name.to_owned()),
                email: email.parse().unwrap(),
            }),
            last_date: now - jiff::SignedDuration::from_hours(24 * days_ago),
            read: if unread {
                ReadState::Unread
            } else {
                ReadState::Read
            },
            ..mail_domain::testing::summary()
        }
    }

    /// The ⋯'s rows as a person reads them: a submenu as `Name ▸ [children]`, a checked item
    /// with `✓`, a rule as `-`, an item's second line after `/`.
    fn read(rows: &[MenuItem<More>]) -> Vec<String> {
        rows.iter()
            .map(|row| match row {
                MenuItem::Item {
                    title, check, text, ..
                } => {
                    let mark = if *check == Some(Check::On) { "✓" } else { "" };
                    match &text.subtitle {
                        Some(under) => format!("{mark}{title} / {under}"),
                        None => format!("{mark}{title}"),
                    }
                }
                MenuItem::Submenu {
                    title, children, ..
                } => format!("{title} ▸ [{}]", read(children).join(", ")),
                MenuItem::Separator => "-".to_owned(),
                MenuItem::Header(title) | MenuItem::Info { title, .. } => title.clone(),
                MenuItem::Swatches(row) => row.title.clone(),
            })
            .collect()
    }

    /// The ⋯ holds Group by Date with its check, the snippets' and labels' Show or Hide, and
    /// Sync Now under a rule, saying how fresh the mail is, only where it is offered (the
    /// sidebar hidden, something to sync).
    #[test]
    fn the_more_menu_holds_group_by_date_the_parts_and_sync_now() {
        let (snippets, label_chips) = (Snippets::default(), LabelChips::default());
        let cases: [(GroupByDate, Option<&str>, &[&str]); 4] = [
            (
                GroupByDate::Off,
                None,
                &[
                    mail_ui_model::copy::menus::GROUP_BY_DATE,
                    "-",
                    mail_ui_model::copy::menus::HIDE_SNIPPETS,
                    mail_ui_model::copy::menus::HIDE_LABELS,
                ],
            ),
            (
                GroupByDate::On,
                None,
                &[
                    "✓Group by Date",
                    "-",
                    mail_ui_model::copy::menus::HIDE_SNIPPETS,
                    mail_ui_model::copy::menus::HIDE_LABELS,
                ],
            ),
            (
                GroupByDate::Off,
                Some(""),
                &[
                    mail_ui_model::copy::menus::GROUP_BY_DATE,
                    "-",
                    mail_ui_model::copy::menus::HIDE_SNIPPETS,
                    mail_ui_model::copy::menus::HIDE_LABELS,
                    "-",
                    mail_ui_model::copy::menus::SYNC_NOW,
                ],
            ),
            (
                GroupByDate::Off,
                Some("Not updated since 14:05"),
                &[
                    mail_ui_model::copy::menus::GROUP_BY_DATE,
                    "-",
                    mail_ui_model::copy::menus::HIDE_SNIPPETS,
                    mail_ui_model::copy::menus::HIDE_LABELS,
                    "-",
                    "Sync Now / Not updated since 14:05",
                ],
            ),
        ];
        for (group, sync, want) in cases {
            let rows = read(&more_items(
                Some(group),
                Availability::Enabled,
                None,
                snippets,
                label_chips,
                sync.map(str::to_owned),
            ));
            assert_eq!(rows, want, "{group:?} {sync:?}");
        }
        // Where the place offers it, Organise by Conversation follows Group by Date, checked
        // while the place lists conversations.
        for (threading, want) in [
            (Threading::Threaded, "✓Organise by Conversation"),
            (
                Threading::Single,
                mail_ui_model::copy::menus::ORGANISE_BY_CONVERSATION,
            ),
        ] {
            let rows = read(&more_items(
                Some(GroupByDate::Off),
                Availability::Enabled,
                Some(threading),
                snippets,
                label_chips,
                None,
            ));
            assert_eq!(
                rows[..3],
                [mail_ui_model::copy::menus::GROUP_BY_DATE, want, "-"],
                "{threading:?}"
            );
        }
        // A part hidden is offered back, and each part's pick leaves the menu up.
        let rows = more_items(
            Some(GroupByDate::Off),
            Availability::Enabled,
            None,
            Snippets::Off,
            LabelChips::Off,
            None,
        );
        assert_eq!(
            read(&rows)[2..],
            [
                mail_ui_model::copy::menus::SHOW_SNIPPETS,
                mail_ui_model::copy::menus::SHOW_LABELS
            ]
        );
        assert!(rows[2..].iter().all(|row| matches!(
            row,
            MenuItem::Item {
                keep_open: true,
                ..
            }
        )));
    }

    /// History is ordered by when each was opened and always banded so: its ⋯ offers no Group by
    /// Date.
    #[test]
    fn a_place_with_no_choice_of_grouping_offers_none() {
        let rows = more_items(
            None,
            Availability::Enabled,
            None,
            Snippets::default(),
            LabelChips::default(),
            None,
        );
        assert_eq!(
            read(&rows),
            [
                mail_ui_model::copy::menus::HIDE_SNIPPETS,
                mail_ui_model::copy::menus::HIDE_LABELS
            ]
        );
    }

    /// Bands of dates are offered only under the date order.
    #[test]
    fn a_list_out_of_its_dates_cannot_be_grouped_by_them() {
        for dated in [Availability::Enabled, Availability::Disabled] {
            let rows = more_items(
                Some(GroupByDate::Off),
                dated,
                None,
                Snippets::default(),
                LabelChips::default(),
                None,
            );
            let MenuItem::Item { availability, .. } = &rows[0] else {
                panic!("the first row is not Group by Date");
            };
            assert_eq!(*availability, dated);
        }
    }

    /// The page menu's grouping: dates fall into the four bands, and no grouping is one band
    /// with no header.
    #[test]
    fn group_page_bands() {
        let now = jiff::civil::date(2026, 9, 23)
            .at(15, 0, 0, 0)
            .to_zoned(jiff::tz::TimeZone::UTC)
            .unwrap()
            .timestamp();
        type Row = (
            &'static str,
            Vec<ThreadSummary>,
            GroupByDate,
            &'static [Option<&'static str>],
        );
        let cases: [Row; 2] = [
            (
                "by date",
                vec![
                    thread("today", "a@b.c", 0, true),
                    thread("yesterday", "a@b.c", 1, true),
                    thread("week", "a@b.c", 3, false),
                    thread("old", "a@b.c", 20, false),
                ],
                GroupByDate::On,
                &[
                    Some(mail_ui_model::copy::headers::TODAY),
                    Some(mail_ui_model::copy::headers::YESTERDAY),
                    Some(mail_ui_model::copy::headers::THIS_WEEK),
                    Some(mail_ui_model::copy::headers::OLDER),
                ],
            ),
            (
                "none",
                vec![thread("a", "a@b.c", 0, true)],
                GroupByDate::Off,
                &[None],
            ),
        ];
        for (name, threads, group, want) in cases {
            let bands = group_page(
                threads.clone(),
                group,
                SortDir::Desc,
                now,
                &jiff::tz::TimeZone::UTC,
            );
            let titles: Vec<Option<&str>> =
                bands.iter().map(|band| band.title.as_deref()).collect();
            assert_eq!(titles, want, "{name}");
            let oldest = group_page(threads, group, SortDir::Asc, now, &jiff::tz::TimeZone::UTC);
            let titles: Vec<Option<&str>> = oldest
                .iter()
                .rev()
                .map(|band| band.title.as_deref())
                .collect();
            assert_eq!(titles, want, "{name}, oldest first");
        }
    }
}
