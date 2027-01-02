//! The To, Cc and Bcc rows: chips, what is typed beside them, and the people menu under them.
//!
//! The menu offers the contact groups whose name fits what was typed above the people, and
//! choosing a group puts each of its members on the message (`contacts::groups`).

use dioxus::prelude::{ReadableExt, Signal, WritableExt};
use mail_core::client::Client;
use ui_components::prelude::Icon;

use super::float::people_rows;
use super::page::{Float, Misread, Page, person};
use mail_core::client::contacts::groups::Offer;
use mail_domain::Address;
use mail_logic::editor::Person;
use mail_ui_kit::book::{self, suggest};
use mail_ui_kit::lines::List;
use mail_ui_kit::menu::MenuItem;
use mail_ui_kit::motion::{Follow, Restore, tell};
use mail_ui_model::copy;

/// Someone typed into `list`'s field. A comma commits what came before it, and stays where that is
/// no address, so what is typed next is not run together with it.
///
/// The text is on the page when this returns, so a Return pressed next is about all of it; the
/// book's answer comes with the future, for the caller to run.
///
/// The suggestions are asked of the contact book here, on the keystroke, not debounced. One
/// read, measured in a debug build (`contacts::tests::a_suggestion_is_cheap_enough_for_every_
/// keystroke`): under 0.7 ms at a thousand contacts for any text, and at ten thousand under
/// 1 ms for most and about 6 ms for a first letter or a miss. The client's scale fixture's ten
/// thousand messages come from 97 senders. A menu that lags the field by a quiet period would
/// offer people for text that is no longer there.
pub fn typed(
    mut page: Signal<Page>,
    list: List,
    value: String,
    client: Client,
) -> impl Future<Output = ()> {
    let committed = {
        let mut write = page.write();
        unmark(&mut write, list);
        write.awaiting = None;
        // Text taken off the end makes no entry of what is left, or a separator put back after a
        // refused one could never be deleted.
        let taken_back = write.typed(list).starts_with(&value);
        if is_list(&value) {
            commit_list(&mut write, list, &value);
            true
        } else if let Some(done) = value
            .strip_suffix(Address::SEPARATORS)
            .filter(|_| !taken_back)
        {
            commit_list(&mut write, list, done);
            if !write.typed(list).is_empty() {
                write.typed_mut(list).push_str(", ");
            }
            true
        } else {
            *write.typed_mut(list) = value.clone();
            false
        }
    };
    async move {
        if committed {
            name_from_book(page, &client).await;
        } else {
            offer(page, list, value, &client).await;
        }
    }
}

/// Ask the book who fits `value`, typed into `list`, and open the menu on its answer.
async fn offer(mut page: Signal<Page>, list: List, value: String, client: &Client) {
    let (people, groups) = if value.trim().is_empty() {
        (Vec::new(), Vec::new())
    } else {
        (
            suggest(client, &value).await,
            client.contacts_groups().offers(&value).await,
        )
    };
    let mut page = page.write();
    // More was typed while the book was asked: its answer is for text that is no longer there.
    if page.typed(list) != value {
        return;
    }
    // It was given up as no address meanwhile, on leaving the field: a menu would open over
    // whatever has the keyboard now.
    if page.misread(list).is_some() {
        return;
    }
    (page.people, page.groups) = (people, groups);
    page.offered_for = value;
    let page = &mut *page;
    if page.awaiting.take_if(|waiting| *waiting == list).is_some() {
        match people_items(page, list).first() {
            Some(first) => pick_person(page, list, &first.key),
            None => {
                commit_typed(page, list);
            }
        }
        return;
    }
    page.float = if people_items(page, list).is_empty() {
        Float::Closed
    } else {
        Float::People { list, active: 0 }
    };
}

/// Whether `value` is a list that arrived at once, as a paste does: lines, or several addresses
/// parted by commas or semicolons.
fn is_list(value: &str) -> bool {
    value.contains(['\n', '\r'])
        || (value.matches('@').count() > 1 && value.contains(Address::SEPARATORS))
}

/// Each address in `value` as a chip; what is not one stays in the field, marked with why.
fn commit_list(page: &mut Page, list: List, value: &str) {
    use mail_core::client::compose::addresses::parse_addresses;
    let mut left = Vec::new();
    for line in value
        .split(['\n', '\r'])
        .filter(|line| !line.trim().is_empty())
    {
        // A whole line first: a quoted name may hold a comma.
        let entries: Vec<&str> = if parse_addresses(line).is_ok() {
            vec![line]
        } else {
            line.split(Address::SEPARATORS).collect()
        };
        for entry in entries.into_iter().filter(|entry| !entry.trim().is_empty()) {
            match parse_addresses(entry) {
                Ok(addresses) => {
                    for address in &addresses {
                        add(page, list, person(address));
                    }
                }
                Err(_) => left.push(entry.trim()),
            }
        }
    }
    *page.typed_mut(list) = left.join(", ");
    page.float = Float::Closed;
    commit_typed(page, list);
}

/// Give each chip that is only its address's local part the name the book holds for it, so an
/// address committed before the book's suggestions were read is named as one picked from them.
/// A chip the person named (`Name <address>`) or has since removed is left as it is.
pub async fn name_from_book(mut page: Signal<Page>, client: &Client) {
    let bare: Vec<String> = {
        let read = page.read();
        read.to
            .iter()
            .chain(&read.cc)
            .chain(&read.bcc)
            .filter(|chip| is_bare(chip))
            .map(|chip| chip.address.clone())
            .collect()
    };
    for address in bare {
        let Some(name) = client
            .stored()
            .contact(&address)
            .await
            // A book that cannot be read has no name for them: the chip keeps the address's.
            .ok()
            .flatten()
            .and_then(|contact| contact.name)
            .filter(|name| !name.trim().is_empty())
        else {
            continue;
        };
        let mut write = page.write();
        let on = &mut *write;
        let mut named = false;
        for chip in on
            .to
            .iter_mut()
            .chain(&mut on.cc)
            .chain(&mut on.bcc)
            .filter(|chip| chip.address == address && is_bare(chip))
        {
            chip.name.clone_from(&name);
            named = true;
        }
        if named {
            write.touch();
        }
    }
}

/// Whether `chip` shows nothing but its address's local part, as one made from a typed address.
fn is_bare(chip: &Person) -> bool {
    super::page::address(chip).is_some_and(|address| address.email.local() == chip.name)
}

/// Whether the menu under `list` answers what is typed there now. Until it does, Return and Tab
/// are about the text: a row found for fewer letters is somebody else.
pub fn menu_is_current(page: &Page, list: List) -> bool {
    page.offered_for == page.typed(list)
}

/// Return or Tab under a menu that answers fewer letters than are typed ([`menu_is_current`]):
/// an address is taken as typed, and anything else waits for the book, which was asked already.
pub fn commit_ahead(page: &mut Page, list: List) {
    use mail_core::client::compose::addresses::parse_addresses;
    page.float = Float::Closed;
    if parse_addresses(page.typed(list)).is_ok() {
        commit_typed(page, list);
    } else {
        page.awaiting = Some(list);
    }
}

/// The address of the person highlighted at `active` under `list`: what can be taken out of the
/// suggestions. A group is not one.
pub fn suggested(page: &Page, list: List, active: usize) -> Option<String> {
    let items = people_items(page, list);
    items
        .get(active.min(items.len().saturating_sub(1)))
        .filter(|item| !item.key.starts_with(GROUP_KEY))
        .map(|item| item.key.clone())
}

/// Remove from Suggestions: `address` is not offered again until it is written to, said with an
/// Undo. A contact's card stays.
pub async fn dismiss(mut page: Signal<Page>, list: List, address: String, client: Client) {
    if let Err(why) = book::dismiss(&client, &address).await {
        tell(why, Follow::Nothing);
        return;
    }
    {
        let mut write = page.write();
        write.people.retain(|person| person.address != address);
        let left = people_items(&write, list).len();
        if let Float::People { list: open, active } = write.float
            && open == list
        {
            write.float = match left {
                0 => Float::Closed,
                _ => Float::People {
                    list,
                    active: active.min(left - 1),
                },
            };
        }
    }
    tell(
        copy::toasts::suggestion_removed(&address),
        Follow::Restore(Restore::Suggestion(address)),
    );
}

/// What a group's row in the menu is keyed by: nothing an address can be, since an address's
/// local part holds no unquoted `:`.
const GROUP_KEY: &str = "group:";

/// The groups offered for what is typed, then the book's suggestions in its order less those
/// already on the message.
pub fn people_items(page: &Page, list: List) -> Vec<MenuItem> {
    if page.typed(list).trim().is_empty() {
        return Vec::new();
    }
    let listed = |person: &Person| on_message(page, &person.address);
    let mut items: Vec<MenuItem> = page.groups.iter().map(group_row).collect();
    items.extend(people_rows(
        page.people
            .iter()
            .filter(|person| !listed(person))
            .collect(),
    ));
    items
}

/// A group's row: its name, and how many people it adds.
fn group_row(offer: &Offer) -> MenuItem {
    let count = offer.expanded.people.len();
    let mut help = if count == 1 {
        "Group · 1 person".to_owned()
    } else {
        format!("Group · {count} people")
    };
    let missing = offer.expanded.unresolved.len();
    if missing > 0 {
        help.push_str(&format!(" · {missing} not found"));
    }
    MenuItem {
        help: Some(help),
        ..MenuItem::icon(
            format!("{GROUP_KEY}{}", offer.id),
            Icon::Group,
            offer.name.clone(),
        )
    }
}

/// Add the suggested person at `address` to `list`, or every member of the group it keys.
pub fn pick_person(page: &mut Page, list: List, address: &str) {
    if let Some(id) = address.strip_prefix(GROUP_KEY) {
        let Some(offer) = page.groups.iter().find(|g| g.id.0 == id).cloned() else {
            return;
        };
        for person in offer.expanded.people {
            add(page, list, person);
        }
        page.typed_mut(list).clear();
        page.float = Float::Closed;
        return;
    }
    let Some(found) = page
        .people
        .iter()
        .find(|person| person.address == address)
        .cloned()
    else {
        return;
    };
    add(page, list, found);
    page.typed_mut(list).clear();
    page.float = Float::Closed;
}

/// Turn what is typed in `list` into chips. An entry that is not an address stays typed and
/// the field is marked with why, rather than the entry vanishing or being guessed at.
pub fn commit_typed(page: &mut Page, list: List) -> bool {
    let typed = page
        .typed(list)
        .trim()
        .trim_end_matches(Address::SEPARATORS)
        .to_owned();
    if typed.is_empty() {
        unmark(page, list);
        return true;
    }
    match mail_core::client::compose::addresses::parse_addresses(&typed) {
        Ok(addresses) => {
            for address in &addresses {
                add(page, list, person(address));
            }
            page.typed_mut(list).clear();
            page.float = Float::Closed;
            unmark(page, list);
            true
        }
        Err(why) => {
            let count = page.misread.as_ref().map_or(0, |misread| misread.count) + 1;
            page.misread = Some(Misread {
                list,
                why: why.to_string(),
                count,
            });
            false
        }
    }
}

/// Take `list`'s mark off, if it has one.
fn unmark(page: &mut Page, list: List) {
    if page.misread(list).is_some() {
        page.misread = None;
    }
}

/// Whether `address` is already on the message, in To, Cc or Bcc.
fn on_message(page: &Page, address: &str) -> bool {
    page.to
        .iter()
        .chain(&page.cc)
        .chain(&page.bcc)
        .any(|other| other.address.eq_ignore_ascii_case(address))
}

fn add(page: &mut Page, list: List, joining: Person) {
    if on_message(page, &joining.address) {
        return;
    }
    page.reveal(list);
    page.list_mut(list).push(joining);
    page.touch();
}

/// Take `address` off `list`.
pub fn remove(page: &mut Page, list: List, address: &str) {
    page.list_mut(list)
        .retain(|person| person.address != address);
    page.touch();
}

/// Backspace in an empty field takes the last chip.
pub(crate) fn pop_last(page: &mut Page, list: List) {
    if page.typed_mut(list).is_empty() && page.list_mut(list).pop().is_some() {
        page.touch();
    }
}
