//! The list toolbar's Filter button and its menu: the order the list is in, what narrows it, and
//! in a search keeping it as a view. What narrows it is operators of the search line
//! ([`mail_ui_kit::quick`]), which this checks as they stand and writes as they are picked.

use crate::list::sort::{self, BestMatch, sort_list};
use dioxus::prelude::*;
use jiff::{Timestamp, tz::TimeZone};
use mail_core::client::provider::icon::Loaded;
use mail_domain::{AccountId, Hue};
use mail_logic::search::Order;
use mail_ui_kit::data::{AccountRow, use_account_rows};
use mail_ui_kit::menu::anchor_at;
use mail_ui_kit::press::on_primary;
use mail_ui_kit::provider_chip;
use mail_ui_kit::quick::{self, Edge, Span, Toggle};
use mail_ui_kit::row_menu::swatch;
use mail_ui_kit::view::{PageMenu, Shell};
use mail_ui_kit::widgets::when_picker::{Picks, WhenPopover};
use mail_ui_model::copy;
use ui_components::components::controls::button_model::{Bezel, ImagePosition};
use ui_components::components::menus::item::item::MenuImage;
use ui_components::host::measure::MountedRef;
use ui_components::prelude::*;
use ui_components::root::common::Common;
use ui_components::style::tokens::control_size::ControlSize;

/// What a row of the menu asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    Sort(Order),
    Toggle(Toggle),
    Flag(Hue),
    Dates(Span),
    /// A day of the person's own, asked for in the picker.
    Day(Edge),
    Account(AccountId),
    /// The mailbox this term names.
    Mailbox(&'static str),
    SaveAsView,
    Clear,
}

/// Put `line` in the search, from the first page of what it finds.
fn narrow(mut shell: Signal<Shell>, mut pages: Signal<u32>, line: String) {
    shell.write().narrow_to(line);
    pages.set(1);
}

/// Turn `toggle`'s operator on or off in the search.
pub fn toggle(shell: Signal<Shell>, pages: Signal<u32>, toggle: Toggle) {
    if !shell.peek().filterable() {
        return;
    }
    let line = toggle.flip(&shell.peek().search);
    narrow(shell, pages, line);
}

/// Everything the menu narrows by out of the search, the rest of the line left.
pub fn clear(shell: Signal<Shell>, pages: Signal<u32>) {
    let line = {
        let shell = shell.peek();
        quick::cleared(&shell.search, &shell.known())
    };
    narrow(shell, pages, line);
}

fn check(on: bool) -> Check {
    if on { Check::On } else { Check::Off }
}

fn submenu(title: &str, children: Vec<MenuItem<Pick>>) -> MenuItem<Pick> {
    MenuItem::Submenu {
        title: title.to_owned(),
        image: None,
        availability: Availability::Enabled,
        children,
    }
}

/// The menu's rows for `shell`'s list, `today` being the day it is. Account, In and Save as View
/// are a search's: a place is already somewhere, and the sidebar chooses where.
fn items(
    shell: &Shell,
    rows: &[AccountRow],
    icons: &Loaded,
    today: jiff::civil::Date,
) -> Vec<MenuItem<Pick>> {
    let line = shell.search.as_str();
    let searching = shell.replaces_place();
    let mut menu = Vec::new();
    if shell.sortable() {
        let best = match searching {
            false => BestMatch::Absent,
            true if mail_logic::search::has_words(line, &shell.known()) => BestMatch::Offered,
            true => BestMatch::Unranked,
        };
        let orders = sort::items(shell.order(), best)
            .into_iter()
            .map(|row| row.map(&Pick::Sort))
            .collect();
        menu.push(submenu(copy::menus::SORT_BY, orders));
        menu.push(MenuItem::Separator);
    }
    menu.extend(Toggle::ALL.map(|one| {
        MenuItem::new(Pick::Toggle(one), one.label()).with_check(check(one.is_on(line)))
    }));
    let colours = Hue::ALL
        .map(|hue| {
            MenuItem::new(Pick::Flag(hue), copy::menus::hue(hue))
                .with_image(MenuImage::Swatch(swatch(hue)))
                .with_check(check(quick::is_flagged(line, hue)))
        })
        .into();
    menu.push(submenu(copy::menus::FLAG_COLOUR, colours));
    let mut dates: Vec<MenuItem<Pick>> = Span::ALL
        .map(|span| {
            MenuItem::new(Pick::Dates(span), span.label())
                .with_check(check(span.is_on(line, today)))
        })
        .into();
    dates.push(MenuItem::Separator);
    dates.extend(
        [
            (Edge::After, copy::menus::DATE_AFTER),
            (Edge::Before, copy::menus::DATE_BEFORE),
        ]
        .map(|(edge, name)| {
            MenuItem::new(Pick::Day(edge), name).with_check(check(edge.is_on(line, today)))
        }),
    );
    menu.push(submenu(copy::menus::DATE, dates));
    if searching {
        let listed = shell.listed_scope().kept(rows.iter().map(|row| &row.id));
        let held = quick::accounts(line, &shell.known());
        let offered: Vec<MenuItem<Pick>> = rows
            .iter()
            .filter(|row| listed.contains(&row.id))
            // Local folders have no address for a search to name.
            .filter(|row| shell.accounts.iter().any(|(_, known)| *known == row.id))
            .map(|row| {
                MenuItem::new(Pick::Account(row.id.clone()), row.shown())
                    .with_image(provider_chip::account_image(icons, row))
                    .with_check(check(held.contains(&row.id)))
            })
            .collect();
        // With one account there is nothing to choose between.
        if offered.len() > 1 {
            menu.push(submenu(copy::menus::ACCOUNT, offered));
        }
        let mailboxes = quick::MAILBOXES
            .map(|(name, term)| {
                MenuItem::new(Pick::Mailbox(term), name)
                    .with_check(check(mail_logic::search::has_term(line, term)))
            })
            .into();
        menu.push(submenu(copy::menus::IN_PLACE, mailboxes));
    }
    menu.push(MenuItem::Separator);
    if searching {
        menu.push(MenuItem::new(Pick::SaveAsView, copy::menus::SAVE_AS_VIEW));
    }
    menu.push(
        MenuItem::new(Pick::Clear, copy::controls::CLEAR_FILTERS).with_availability(
            if quick::is_active(line, &shell.known()) {
                Availability::Enabled
            } else {
                Availability::Disabled
            },
        ),
    );
    menu
}

/// The toolbar's Filter button and the menu it opens. Pressed in while something narrows the
/// list. Disabled where the list holds no conversations, keeping its place among the toolbar's
/// buttons.
#[component]
pub fn FilterButton(shell: Signal<Shell>, pages: Signal<u32>) -> Element {
    let mut tool = use_signal(|| None::<MountedRef>);
    let mut asking = use_signal(|| None::<Edge>);
    let accounts = use_account_rows();
    let (open, offered, active) = {
        let current = shell.read();
        (
            current.page_menu == PageMenu::Filter,
            current.filterable(),
            quick::is_active(&current.search, &current.known()),
        )
    };
    let rows = if open {
        items(
            &shell.read(),
            &accounts.read(),
            &provider_chip::current(),
            mail_ui_kit::clock::now()
                .to_zoned(TimeZone::system())
                .date(),
        )
    } else {
        Vec::new()
    };
    let mut close = move || shell.write().page_menu = PageMenu::Closed;
    let picked = move |pick: Pick| {
        close();
        let today = mail_ui_kit::clock::now()
            .to_zoned(TimeZone::system())
            .date();
        let line = shell.peek().search.clone();
        match pick {
            Pick::Sort(order) => sort_list(shell, order),
            Pick::Toggle(one) => toggle(shell, pages, one),
            Pick::Flag(hue) => narrow(shell, pages, quick::flip_flag(&line, hue)),
            Pick::Dates(span) => narrow(shell, pages, span.flip(&line, today)),
            Pick::Day(edge) => asking.set(Some(edge)),
            Pick::Account(id) => {
                let line = {
                    let shell = shell.peek();
                    let names = shell.known();
                    shell
                        .accounts
                        .iter()
                        .find(|(_, known)| *known == id)
                        .map(|(address, _)| quick::flip_account(&line, &id, address, &names))
                };
                if let Some(line) = line {
                    narrow(shell, pages, line);
                }
            }
            Pick::Mailbox(term) => narrow(shell, pages, quick::flip_mailbox(&line, term)),
            Pick::SaveAsView => crate::list::views::open_new(shell, &line),
            Pick::Clear => clear(shell, pages),
        }
    };
    rsx! {
        Button {
            bezel: Bezel::Toolbar,
            size: ControlSize::Large,
            image: ImagePosition::Only,
            label: copy::aria::FILTER,
            icon: Some(IconSource::Glyph(Icon::Switches)),
            title: Some(copy::tooltips::FILTER.to_owned()),
            availability: if offered { Availability::Enabled } else { Availability::Disabled },
            value: Some(if active { Check::On } else { Check::Off }),
            shown: open,
            common: Common {
                mounted: Some(EventHandler::new(move |event: MountedEvent| {
                    tool.set(Some(MountedRef(event.data())));
                })),
                ..Common::default()
            },
            onclick: on_primary(move || {
                let next = match shell.peek().page_menu {
                    PageMenu::Filter => PageMenu::Closed,
                    PageMenu::Closed | PageMenu::More => PageMenu::Filter,
                };
                shell.write().page_menu = next;
            }),
        }
        if open {
            Menu::<Pick> {
                placement: MenuPlacement::Popup,
                anchor: anchor_at(tool()),
                items: rows,
                common: Common {
                    aria_label: Some(copy::aria::FILTER.to_owned()),
                    ..Common::default()
                },
                onpick: picked,
                onclose: move |()| close(),
            }
        }
        if let Some(edge) = asking() {
            WhenPopover {
                anchor: anchor_at(tool()),
                start: Some(mail_ui_kit::clock::now()),
                picks: Picks::Day,
                take: match edge {
                    Edge::After => copy::controls::DATE_AFTER,
                    Edge::Before => copy::controls::DATE_BEFORE,
                },
                on_chosen: move |at: Timestamp| {
                    asking.set(None);
                    let day = at.to_zoned(TimeZone::system()).date();
                    let line = edge.set(&shell.peek().search, day);
                    narrow(shell, pages, line);
                },
                on_close: move |()| asking.set(None),
            }
        }
    }
}
