//! The header rows between the subject and the body, as a message's header is set: one
//! label column of one width starting on the pane's leading edge, no colons, every value at one x.
//!
//! A new message draws To and nothing else. Cc and Bcc are drawn once added (their keys, or their
//! words at the end of the To row) or while someone is on them; From only when more than one
//! address can send; Sends, Remind, Security, Receipt, Delivery and Priority only while they are not the default, each
//! with a menu that sets it back ("Now", "Off", "None"). The choices themselves live under Send ▾
//! and the foot's ⋯ (`foot.rs`). Every choice is a the UI kit `Menu` and every input a the UI kit
//! `TextField`.

use crate::compose::css;
use ui_components::components::content::avatar::{
    AvatarFace, AvatarShape, AvatarSize, AvatarTone, person_hue,
};

use jiff::tz::TimeZone;
use mail_ui_kit::press::on_primary;
use ui_components::components::controls::button_marks::Leading;
use ui_components::components::controls::button_model::Bezel;
use ui_components::components::controls::chip::{Chip, ChipVariant};
use ui_components::components::fields::text_field_model::Invalid;
use ui_components::host::measure::MountedRef;
use ui_components::motion::detail::stamp::EventStamp;
use ui_components::prelude::*;
use ui_components::root::common::Common;
use ui_components::root::pass_through::ExtraClass;

use dioxus::prelude::*;
use ui_components::components::overlays::tooltip::Tooltip;

use super::foot::{DeliveryRow, PriorityRow};
use super::later::{PICK_KEY, PICK_LABEL};
use super::page::{Float, Guard, Notice, Page, PageKind, When, day_of};
use super::protection::ProtectionRow;
use super::receipt::ReceiptRow;
use super::recipients::{
    commit_ahead, commit_typed, menu_is_current, name_from_book, people_items, pick_person,
    pop_last, remove, typed,
};
use super::remind::RemindRow;
use mail_core::client::provider::{provider, service_name};
use mail_ui_kit::actions::{self, Own};
use mail_ui_kit::lines::List;
use mail_ui_kit::lines::{Line, list_label};
use mail_ui_kit::menu::{
    Floating, MenuItem, MenuKey, Right, Tile, anchor_at, menu_items, menu_key,
};
use mail_ui_kit::provider_chip::ProvChip;
use mail_ui_model::copy;

#[component]
pub fn Props(page: Signal<Page>) -> Element {
    let read = page.read();
    let cc = read.row_shown(List::Cc);
    let bcc = read.row_shown(List::Bcc);
    let guard = read.guard;
    drop(read);
    let refused = match guard {
        Guard::NoRecipient(count) => Some(count),
        _ => None,
    };
    // Every address that sends, read again when an account or identity is written.
    let sending = use_resource(|| {
        let _ = mail_ui_kit::live::moved_for(mail_core::client::Watch::ACCOUNTS);
        let client = mail_ui_kit::live::client();
        async move { client.compose().sending_identities().await }
    });
    // Not read yet is none to offer: there is no choice to draw.
    let all = sending.read().clone().unwrap_or_default();
    // One address to send from is no choice: the row is drawn only when there is another.
    let senders = offered(all.clone(), &page.read()).len();
    rsx! {
        div { class: css::c_props,
            if senders > 1 {
                FromRow { page, all }
            }
            Line {
                label: list_label(List::To),
                row: "to",
                // The chips wrap among themselves, so "Cc" and "Bcc" keep to the first line.
                div { class: css::c_to,
                    Recipients { page, list: List::To, refused }
                }
                if !cc {
                    Reveal { page, list: List::Cc }
                }
                if !bcc {
                    Reveal { page, list: List::Bcc }
                }
            }
            if cc {
                Line {
                    label: list_label(List::Cc),
                    row: "cc",
                    Recipients { page, list: List::Cc, refused: None }
                }
            }
            if bcc {
                Line {
                    label: list_label(List::Bcc),
                    row: "bcc",
                    Recipients { page, list: List::Bcc, refused: None }
                }
            }
            super::signoff::SignatureRow { page }
            SendsRow { page }
            RemindRow { page }
            ProtectionRow { page }
            ReceiptRow { page }
            DeliveryRow { page }
            PriorityRow { page }
        }
    }
}

/// The key that adds `list`'s row, when it has one.
pub(crate) fn reveal_key(list: List) -> Option<Own> {
    match list {
        List::To => None,
        List::Cc => Some(Own::AddCc),
        List::Bcc => Some(Own::AddBcc),
    }
}

/// The input of `list`'s field, for the keyboard to go to once the row is drawn.
fn field_of(list: List) -> &'static str {
    match list {
        List::To => ".c-props [data-row=to] .pinput input",
        List::Cc => ".c-props [data-row=cc] .pinput input",
        List::Bcc => ".c-props [data-row=bcc] .pinput input",
    }
}

/// The `data-row` of `list`'s row.
fn row_of(list: List) -> &'static str {
    match list {
        List::To => "to",
        List::Cc => "cc",
        List::Bcc => "bcc",
    }
}

/// A chip whose cross was pressed: its place, and how many chips there were.
type Landing = Signal<Option<(usize, usize)>>;

/// Note that the chip at `place` of `count` is being taken off, for [`use_landing`].
fn taking(mut landing: Landing, place: usize, count: usize) {
    landing.set(Some((place, count)));
}

/// Where the keyboard goes once a chip [`taking`] named has left the `row` of `count` chips: to
/// the cross of the chip now in its place, else to `field`. Asked after the render that takes it
/// away, so it is not the leaving chip that is found.
fn use_landing(
    count: impl Fn() -> usize + 'static,
    row: &'static str,
    field: &'static str,
) -> Landing {
    let mut landing: Landing = use_signal(|| None);
    use_effect(move || {
        let now = count();
        let Some((place, before)) = *landing.peek() else {
            return;
        };
        if now >= before {
            return;
        }
        landing.set(None);
        if place < now {
            mail_ui_kit::host::Host::focus_built(format!(
                "[data-row={row}] .ds-hover-target:nth-of-type({}) .ds-chip-remove",
                place + 1
            ));
        } else {
            mail_ui_kit::host::Host::focus_next_frame(field);
        }
    });
    landing
}

/// Draw `list`'s row and put the keyboard in it: its word at the end of the To row, or its key.
pub fn reveal(mut page: Signal<Page>, list: List) {
    page.write().reveal(list);
    mail_ui_kit::host::Host::focus_after_task(field_of(list));
}

/// "Cc" or "Bcc" at the end of the To row, until that row is drawn.
#[component]
fn Reveal(page: Signal<Page>, list: List) -> Element {
    let name = list_label(list);
    rsx! {
        Button {
            bezel: Bezel::Inline,
            label: name.to_owned(),
            title: format!("Add {name}"),
            title_shortcut: reveal_key(list).and_then(actions::tip_own),
            onclick: on_primary(move || reveal(page, list)),
            common: Common {
                extra_class: ExtraClass::parse(css::c_reveal).ok(),
                aria_label: Some(format!("Add {name}")),
                ..Common::default()
            },
        }
    }
}

/// A row that says one choice which is not the default, and the menu to change it, whose first
/// item sets it back: Sends, Remind, Security, Receipt, Delivery and Priority. The menu is open while the page's
/// float is `float`.
#[component]
pub(super) fn ChoiceRow(
    page: Signal<Page>,
    label: &'static str,
    row: &'static str,
    value: String,
    float: Float,
    items: Vec<MenuItem>,
    on_pick: EventHandler<String>,
) -> Element {
    let open = page.read().float == float;
    let mut at = use_signal(|| None::<MountedRef>);
    let closing = float.clone();
    let toggling = float.clone();
    rsx! {
        Line {
            label,
            row,
            Button {
                bezel: Bezel::Inline,
                label: value.clone(),
                trailing: Some(Icon::ChevronDown),
                shown: Some(open),
                onclick: on_primary(move || {
                    let next = if open { Float::Closed } else { toggling.clone() };
                    page.write().float = next;
                }),
                common: Common {
                    aria_label: Some(format!("{label}: {value}")),
                    mounted: Some(EventHandler::new(move |event: MountedEvent| at.set(Some(MountedRef(event.data()))))),
                    ..Common::default()
                },
            }
            if open {
                Floating {
                    placement: MenuPlacement::Popup,
                    anchor: at(),
                    title: String::new(),
                    items,
                    on_pick,
                    on_close: move |_| close(page, &closing),
                }
            }
        }
    }
}

/// The addresses the page's From offers: on a new message every address any account sends as,
/// each account's own first and then its aliases; on a reply only those of the account it
/// answers from, since the conversation is that account's.
fn offered(all: Vec<mail_domain::Identity>, page: &Page) -> Vec<mail_domain::Identity> {
    match page.kind {
        PageKind::New => all,
        PageKind::Reply => all
            .into_iter()
            .filter(|identity| identity.account == page.from)
            .collect(),
    }
}

#[component]
fn FromRow(
    page: Signal<Page>,
    /// Every address that sends.
    all: Vec<mail_domain::Identity>,
) -> Element {
    let chosen = page.read().identity;
    let open = page.read().float == Float::From;
    let identities = offered(all, &page.read());
    let rows = mail_ui_kit::data::use_account_rows()();
    let account_of =
        |identity: &mail_domain::Identity| rows.iter().find(|row| row.id == identity.account);
    let current = identities.iter().find(|identity| identity.id == chosen);
    // A draft from an address that is not offered still says where it leaves from.
    let address = current.map_or_else(
        || {
            let from = page.read().from.clone();
            rows.iter()
                .find(|row| row.id == from)
                .map(|row| row.address.clone())
                .unwrap_or_default()
        },
        |identity| identity.from.email.to_string(),
    );
    // A provider's mark says which one only when the addresses are on more than one.
    let mut providers: Vec<&str> = rows
        .iter()
        .filter(|row| !row.is_local())
        .map(|row| provider(&row.plan).title())
        .collect();
    providers.sort_unstable();
    providers.dedup();
    let via = current
        .and_then(account_of)
        .filter(|_| providers.len() > 1)
        .map(|row| provider(&row.plan));
    // Each address by itself, under the name it goes out with, or its service's when it has
    // none. Local folders send nothing, and have no identity to offer.
    let items: Vec<MenuItem> = identities
        .iter()
        .map(|identity| {
            let email = &identity.from.email;
            let service = account_of(identity).map(|row| service_name(&row.plan).to_owned());
            MenuItem {
                tile: Tile::Avatar {
                    letter: email.chars().next().unwrap_or('?').to_ascii_uppercase(),
                    color: mail_ui_kit::avatar::avatar_color(email),
                },
                help: identity.from.display_name().map(str::to_owned).or(service),
                right: Right::Check(identity.id == chosen),
                ..MenuItem::plain(identity.id.to_string(), email.clone())
            }
        })
        .collect();
    let mut value = use_signal(|| None::<MountedRef>);
    rsx! {
        Line {
            label: copy::fields::FROM,
            row: "from",
            Button {
                bezel: Bezel::Inline,
                label: address,
                // The provider's mark leads the value, inside it: the UI kit's `ProviderMark` at its
                // inline size, drawn from the cached icon or the letter.
                leading: via.map(|via| Leading::Mark(rsx! {
                    ProvChip { provider: via }
                })),
                trailing: Some(Icon::ChevronDown),
                shown: Some(open),
                onclick: on_primary(move || {
                    let next = if open { Float::Closed } else { Float::From };
                    page.write().float = next;
                }),
                common: Common {
                    mounted: Some(EventHandler::new(move |event: MountedEvent| value.set(Some(MountedRef(event.data()))))),
                    ..Common::default()
                },
            }
            if open {
                Floating {
                    placement: MenuPlacement::Popup,
                    anchor: value(),
                    title: "Send from".to_owned(),
                    items,
                    on_pick: move |key: String| move_to(page, &key),
                    on_close: move |_| close(page, &Float::From),
                }
            }
        }
    }
}

/// A menu closed: the page's float goes back to closed, unless its pick already opened another.
fn close(mut page: Signal<Page>, was: &Float) {
    if page.peek().float == *was {
        page.write().float = Float::Closed;
    }
}

/// Move the draft to the address `key` names, and to its account. Saved first, so nothing typed
/// is read back over.
fn move_to(mut page: Signal<Page>, key: &str) {
    let key = key.to_owned();
    page.write().float = Float::Closed;
    spawn(async move {
        let client = mail_ui_kit::live::client();
        let now = jiff::Timestamp::now();
        let all = client.compose().sending_identities().await;
        let Some(identity) = offered(all, &page.peek())
            .into_iter()
            .find(|identity| identity.id.to_string() == key)
            .map(|identity| identity.id)
        else {
            return;
        };
        let moved = async {
            let draft = super::life::save_shown(&client, page, now).await?;
            client
                .compose()
                .move_draft_to_identity(draft.id, identity, now)
                .await
                .map_err(mail_ui_kit::remedy::told)
        }
        .await;
        match moved {
            Ok(draft) => {
                // A copy to myself moved with the draft (`move_draft_to_identity`): the page shows
                // where it now goes, or its next save would put the old address back.
                {
                    let mut write = page.write();
                    write.cc = draft.cc.iter().map(super::page::person).collect();
                    write.bcc = draft.bcc.iter().map(super::page::person).collect();
                }
                // Before the identity changes: the signature follows it from the one it leaves.
                super::signoff::follow_from(&client, page, &draft).await;
                let mut write = page.write();
                write.from = draft.account;
                write.identity = draft.identity;
            }
            Err(why) => page.write().notice = Some(Notice::Failed(why)),
        }
    });
}

/// The Sends row's menu: "Now" first, the way back to the default, then the two named times and
/// "Pick a Time…". A named time's hint is the day it falls on, its name already saying the hour.
pub fn sends_items(
    page: &Page,
    now: jiff::Timestamp,
    zone: &TimeZone,
    clock: mail_logic::when::HourCycle,
) -> Vec<MenuItem> {
    let when = page.when;
    let row = |key: &str, icon, name: String, help: Option<String>, on: bool| MenuItem {
        help,
        right: Right::Check(on),
        ..MenuItem::icon(key, icon, name)
    };
    let mut items: Vec<MenuItem> = When::ALL
        .into_iter()
        .map(|choice| {
            let help = choice.due(now, zone).map(|at| day_of(at, zone));
            let icon = if choice == When::Now {
                Icon::Send
            } else {
                Icon::Clock
            };
            row(
                choice.key(),
                icon,
                choice.label(clock),
                help,
                choice == when,
            )
        })
        .collect();
    let (help, on) = match when {
        When::At(at) => (
            Some(mail_ui_kit::menus::when_words(at, now, zone, clock)),
            true,
        ),
        _ => (None, false),
    };
    items.push(row(PICK_KEY, Icon::Clock, PICK_LABEL.to_owned(), help, on));
    items
}

/// The Sends row, only while the message is scheduled: when it leaves, and the menu that sends it
/// "Now" instead.
#[component]
fn SendsRow(page: Signal<Page>) -> Element {
    let when = page.read().when;
    if when == When::Now {
        return rsx! {};
    }
    let now = jiff::Timestamp::now();
    let hours = mail_ui_kit::clock::hours();
    let items = sends_items(&page.read(), now, &jiff::tz::TimeZone::system(), hours);
    rsx! {
        ChoiceRow {
            page,
            label: "Sends",
            row: "sends",
            value: when.shown(now, &jiff::tz::TimeZone::system(), hours),
            float: Float::Sends,
            items,
            on_pick: move |key: String| {
                let mut page = page;
                pick_sends(&mut page.write(), &key);
            },
        }
    }
}

/// A choice from the Sends row's menu or Send ▾ › Send Later: when it goes. "Pick a Time…" opens
/// the field by Send ▾; the choice is made when a time is entered there.
pub fn pick_sends(page: &mut Page, key: &str) {
    if let Some(choice) = When::from_key(key) {
        page.when = choice;
        page.touch();
    } else if key == PICK_KEY {
        page.float = Float::PickTime(String::new());
        return;
    }
    page.float = Float::Closed;
}

/// The files on the draft, as one strip at the end of the body: each its name and size.
#[component]
pub(super) fn Attached(page: Signal<Page>) -> Element {
    let landing = use_landing(move || page.read().attached.len(), "attached", ".c-body");
    let attached = page.read().attached.clone();
    if attached.is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: css::c_attached, role: "group", aria_label: "Attachments", "data-row": "attached",
            for (index, file) in attached.iter().cloned().enumerate() {
                {
                    // How many the strip shows of this file, which is what a press on its cross
                    // was made over.
                    let copies = attached
                        .iter()
                        .filter(|other| other.blob == file.blob && other.name == file.name)
                        .count();
                    let pressed = file.clone();
                    rsx! {
                        Chip {
                            key: "{index}-{file.name}",
                            variant: ChipVariant::Neutral,
                            text: format!("{} · {}", kind_of(&file.name), file.name),
                            trailing: Some(file.size.clone()),
                            onremove: move |()| {
                                taking(landing, index, page.peek().attached.len());
                                super::attach::remove(page, pressed.clone(), copies);
                            },
                        }
                    }
                }
            }
            super::sizing::Sizing { page }
        }
    }
}

/// The short kind a file chip shows: its extension, upper-cased.
fn kind_of(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, ext)| ext.chars().take(4).collect::<String>().to_uppercase())
        .unwrap_or_else(|| "FILE".to_owned())
}

/// The chips of one list, the field beside them, and the people menu under it.
#[component]
fn Recipients(page: Signal<Page>, list: List, refused: Option<u32>) -> Element {
    // To takes the keyboard as a new, unaddressed message opens (`super::opening`).
    let focus = use_hook(|| match (list, super::opening(&page.peek())) {
        (List::To, super::Opening::To) => FieldFocus::OnMount,
        _ => FieldFocus::Manual,
    });
    let landing = use_landing(
        move || page.read().list(list).len(),
        row_of(list),
        field_of(list),
    );
    // The field's box, which the people menu floats under.
    let mut field_at = use_signal(|| None::<MountedRef>);
    let read = page.read();
    let people = read.list(list).to_vec();
    let value = read.typed(list).to_owned();
    let menu = match read.float {
        Float::People { list: open, active } if open == list => Some(active),
        _ => None,
    };
    let items = people_items(&read, list);
    // What is typed that is not an address says so first: mended, the field may still be the
    // empty To a send was refused for.
    let validity = match (read.misread(list), refused) {
        (Some(misread), _) => Validity::Invalid(Invalid {
            message: misread.why.clone().into(),
            stamp: EventStamp(misread.count),
        }),
        (None, Some(count)) => Validity::Invalid(Invalid {
            message: copy::errors::ADD_A_RECIPIENT.into(),
            stamp: EventStamp(count),
        }),
        (None, None) => Validity::Valid,
    };
    let placeholder = if people.is_empty() {
        copy::fields::ADD_A_PERSON
    } else {
        ""
    };
    drop(read);
    rsx! {
        for (index, person) in people.into_iter().enumerate() {
            {
                let address = person.address.clone();
                let avatar = AvatarFace {
                    initial: person.name.chars().next().and_then(|ch| ch.to_uppercase().next()).unwrap_or('?'),
                    size: AvatarSize::Size18,
                    tone: AvatarTone::Person(person_hue(&address)),
                    shape: AvatarShape::Round,
                };
                rsx! {
                    // Who a name stands for, before anything is sent to them.
                    Tooltip { key: "{address}", text: address.clone(),
                        Chip {
                            variant: ChipVariant::Person(avatar),
                            text: person.name.clone(),
                            onremove: move |()| {
                                taking(landing, index, page.peek().list(list).len());
                                remove(&mut page.write(), list, &address);
                            },
                        }
                    }
                }
            }
        }
        div {
            class: css::c_pin,
            onmounted: move |event| field_at.set(Some(MountedRef(event.data()))),
            // Lines pasted at once are a list of people; the field would join them into one.
            onpaste: move |event: ClipboardEvent| {
                let Some(text) = event
                    .data_transfer()
                    .get_as_text()
                    .filter(|text| text.trim().contains(['\n', '\r']))
                else {
                    return;
                };
                event.prevent_default();
                let before = page.peek().typed(list).to_owned();
                let value = if before.is_empty() { text } else { format!("{before}\n{text}") };
                spawn(typed(page, list, value, mail_ui_kit::live::client()));
            },
            onkeydown: move |event: KeyboardEvent| {
                // A key pressed while an input method composes is the input method's.
                if event.is_composing() {
                    return;
                }
                // Only a key that changes the page writes it: a write is a render, and one under
                // every key the field types would race the text the field is editing.
                let key = event.key().to_string();
                let chosen = menu.filter(|_| menu_is_current(&page.peek(), list));
                // Tab takes the highlighted person and goes on to the next field; the menu never
                // stays behind over another one.
                if key == "Tab"
                    && let Some(active) = chosen
                {
                    let mut write = page.write();
                    let items = people_items(&write, list);
                    if let Some(item) = items.get(active.min(items.len().saturating_sub(1))) {
                        pick_person(&mut write, list, &item.key);
                    }
                    write.float = Float::Closed;
                    return;
                }
                if menu.is_some() && chosen.is_none() && matches!(key.as_str(), "Tab" | "Enter") {
                    commit_ahead(&mut page.write(), list);
                    spawn(async move {
                        name_from_book(page, &mail_ui_kit::live::client()).await;
                    });
                    if key == "Enter" {
                        event.prevent_default();
                    }
                    return;
                }
                match (menu_key(&key), menu) {
                    (Some(MenuKey::Enter), None) => {
                        commit_typed(&mut page.write(), list);
                        spawn(async move {
                            name_from_book(page, &mail_ui_kit::live::client()).await;
                        });
                        event.prevent_default();
                    }
                    (Some(MenuKey::Down), Some(active)) => {
                        page.write().float = Float::People { list, active: active + 1 };
                        event.prevent_default();
                    }
                    (Some(MenuKey::Up), Some(active)) => {
                        page.write().float = Float::People { list, active: active.saturating_sub(1) };
                        event.prevent_default();
                    }
                    (Some(MenuKey::Enter), Some(active)) => {
                        let mut write = page.write();
                        let items = people_items(&write, list);
                        if let Some(item) = items.get(active.min(items.len().saturating_sub(1))) {
                            pick_person(&mut write, list, &item.key);
                        }
                        event.prevent_default();
                    }
                    (Some(MenuKey::Escape), Some(_)) => {
                        page.write().float = Float::Closed;
                        event.stop_propagation();
                    }
                    // Backspace in an empty field takes the last chip; in a field with text it
                    // is the field's.
                    (Some(MenuKey::Backspace), _)
                        if page.peek().typed(list).is_empty() && !page.peek().list(list).is_empty() =>
                    {
                        pop_last(&mut page.write(), list);
                    }
                    _ => {}
                }
            },
            TextField {
                label: list_label(list).to_owned(),
                bezeled: false,
                placeholder: placeholder.to_owned(),
                focus,
                validity,
                value,
                oninput: move |value: String| {
                    spawn(typed(page, list, value, mail_ui_kit::live::client()));
                },
                onblur: move |_| {
                    let mut write = page.write();
                    if write.float == (Float::People { list, active: menu.unwrap_or(0) }) {
                        return;
                    }
                    if write.awaiting == Some(list) {
                        return;
                    }
                    commit_typed(&mut write, list);
                    drop(write);
                    spawn(async move {
                        name_from_book(page, &mail_ui_kit::live::client()).await;
                    });
                },
                common: Common { extra_class: ExtraClass::parse(css::pinput).ok(), ..Common::default() },
            }
            if let Some(active) = menu {
                if !items.is_empty() {
                    // the UI kit's menu under the field, its cursor the field's: the field keeps the
                    // keyboard and picks with the row it knows.
                    Menu::<String> {
                        placement: MenuPlacement::Popup,
                        anchor: anchor_at(field_at()),
                        items: menu_items("From your contacts", &items, false),
                        onpick: move |key: String| pick_person(&mut page.write(), list, &key),
                        onclose: move |()| {
                            if matches!(page.peek().float, Float::People { list: open, .. } if open == list) {
                                page.write().float = Float::Closed;
                            }
                        },
                        active: MenuCursor::Controlled(Some(active.min(items.len().saturating_sub(1)))),
                        on_active: move |to: Option<usize>| {
                            if let Some(to) = to {
                                page.write().float = Float::People { list, active: to };
                            }
                        },
                    }
                }
            }
        }
    }
}
