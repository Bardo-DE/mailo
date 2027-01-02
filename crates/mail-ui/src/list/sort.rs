//! Sorting the list: the keys offered, and the choice kept. Another order is another question to
//! the client, kept on the saved view it sorts, or under the place's key in `settings.toml`.

use dioxus::prelude::*;
use mail_domain::{Property, Sort, SortDir};
use mail_logic::search::Order;
use mail_ui_kit::view::{Shell, SortKept};
use mail_ui_model::copy;
use ui_components::prelude::*;

/// The keys a saved view's sheet offers, in its order. Sender is
/// [`Property::From`], the one a saved view already says.
pub const SORT_KEYS: [Property; 6] = [
    Property::Date,
    Property::From,
    Property::Subject,
    Property::Size,
    Property::Unread,
    Property::Starred,
];

/// The keys Sort By offers after the two ways the dates run: a place's, and a search's, whose
/// Unread and Starred are filters beside it.
fn keys(searching: bool) -> &'static [Property] {
    match searching {
        true => &[Property::From, Property::Subject, Property::Size],
        false => &[
            Property::From,
            Property::Subject,
            Property::Size,
            Property::Unread,
            Property::Starred,
        ],
    }
}

/// Whether Sort By offers Best Match: nowhere but in a search, and only where words are searched
/// for, since operators match everything they find equally well.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BestMatch {
    /// The list is a place.
    Absent,
    /// A search of operators alone.
    Unranked,
    Offered,
}

fn check(on: bool) -> Check {
    if on { Check::On } else { Check::Off }
}

/// Whether a list sorted by `property` is sorted by the offered `key`: Sender stands for both
/// of the sender's properties.
pub fn sorts_by(key: Property, property: Property) -> bool {
    key == property || (key == Property::From && property == Property::Sender)
}

/// Sort By's rows, the one the list is in checked: the two ways the dates run, then Best Match in a
/// search and the other keys, then, under one of those, the two ways it runs.
pub fn items(order: Order, best: BestMatch) -> Vec<MenuItem<Order>> {
    let row = |sort: Sort, name: &'static str, on: bool| {
        MenuItem::new(Order::By(sort), name).with_check(check(on))
    };
    let held = match order {
        Order::By(sort) => Some(sort),
        Order::Best => None,
    };
    let ways = |property: Property| {
        let [up, down] = copy::menus::sort_dirs(property);
        // The way the key runs when it is picked comes first.
        let mut ways = [(SortDir::Asc, up), (SortDir::Desc, down)];
        if property.natural() == SortDir::Desc {
            ways.reverse();
        }
        ways.map(|(dir, name)| {
            let sort = Sort { property, dir };
            row(sort, name, held == Some(sort))
        })
    };
    let mut rows: Vec<MenuItem<Order>> = ways(Property::Date).into();
    rows.push(MenuItem::Separator);
    if best != BestMatch::Absent {
        rows.push(
            MenuItem::new(Order::Best, copy::menus::BEST_MATCH)
                .with_check(check(order == Order::Best))
                .with_availability(match best {
                    BestMatch::Offered => Availability::Enabled,
                    BestMatch::Absent | BestMatch::Unranked => Availability::Disabled,
                }),
        );
    }
    rows.extend(keys(best != BestMatch::Absent).iter().map(|key| {
        let sort = Sort {
            property: *key,
            dir: key.natural(),
        };
        let on = held.is_some_and(|held| sorts_by(*key, held.property));
        row(sort, copy::menus::sort_key(*key), on)
    }));
    if let Some(held) = held.filter(|held| held.property != Property::Date) {
        rows.push(MenuItem::Separator);
        rows.extend(ways(held.property));
    }
    rows
}

/// Put the list in `order`, and keep the choice: a saved view kept again in the client, which
/// every window reads after `revision` moves; any other place's under its key in
/// `settings.toml`, beside the window's other choices; a search's only while it is searched. The list shows the new order at once; the
/// write runs off the drawing thread, and a choice that cannot be kept puts the list back in the
/// order it had and says why.
pub fn sort_list(mut shell: Signal<Shell>, order: Order) {
    let previous = shell.peek().sort();
    let Some(kept) = shell.write().sort_by(order) else {
        return;
    };
    let motion = mail_ui_kit::motion::motion();
    let write: std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>>>> =
        match &kept {
            SortKept::View(view) => Box::pin(mail_ui_kit::motion::kept(
                mail_core::client::act::Keep::View(view.clone()),
            )),
            SortKept::Place(key, sort) => {
                let (key, sort) = (key.clone(), *sort);
                Box::pin(mail_ui_kit::prefs::change_later(move |settings| {
                    settings
                        .window
                        .sorts
                        .insert(key, mail_ui_model::settings::ListOrder(sort));
                }))
            }
        };
    spawn(async move {
        if let Err(why) = write.await {
            shell.write().unsort(&kept, previous);
            mail_ui_kit::motion::tell_through(motion, copy::status::sort_not_kept(&why));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_logic::search::NEWEST_FIRST;

    /// The rows as a person reads them, a checked one with `✓`, one that cannot be picked in
    /// brackets.
    fn read(order: Order, best: BestMatch) -> String {
        items(order, best)
            .iter()
            .map(|row| match row {
                MenuItem::Item {
                    title,
                    check,
                    availability,
                    ..
                } => {
                    let mark = if *check == Some(Check::On) { "✓" } else { "" };
                    match availability {
                        Availability::Disabled => format!("({mark}{title})"),
                        _ => format!("{mark}{title}"),
                    }
                }
                _ => "-".to_owned(),
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    #[test]
    fn sort_by_lists_the_dates_then_the_keys_then_the_ways_the_chosen_one_runs() {
        let by = |property, dir| Order::By(Sort { property, dir });
        let cases = [
            (
                Order::By(NEWEST_FIRST),
                BestMatch::Absent,
                "✓Newest First, Oldest First, -, Sender, Subject, Size, Unread, Starred",
            ),
            (
                by(Property::Subject, SortDir::Desc),
                BestMatch::Absent,
                "Newest First, Oldest First, -, Sender, ✓Subject, Size, Unread, Starred, -, A to Z, ✓Z to A",
            ),
            (
                // A saved view sorted by `Sender` is the menu's Sender.
                by(Property::Sender, SortDir::Asc),
                BestMatch::Absent,
                "Newest First, Oldest First, -, ✓Sender, Subject, Size, Unread, Starred, -, ✓A to Z, Z to A",
            ),
            (
                Order::Best,
                BestMatch::Offered,
                "Newest First, Oldest First, -, ✓Best Match, Sender, Subject, Size",
            ),
            (
                by(Property::Size, SortDir::Desc),
                BestMatch::Unranked,
                "Newest First, Oldest First, -, (Best Match), Sender, Subject, ✓Size, -, ✓Largest First, Smallest First",
            ),
        ];
        for (order, best, want) in cases {
            assert_eq!(read(order, best), want, "{order:?} {best:?}");
        }
    }
}
