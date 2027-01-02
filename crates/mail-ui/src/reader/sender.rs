//! A person named in the reader's header — the sender, and each of whom it went to. A click on
//! their name opens their card, and a right click the same list at the pointer: what can be done
//! with them (`mail_ui_kit::person`, the list ⌘K's person offers). Edit Contact… there opens
//! their card in Settings › Contacts, the one place a person's details are kept, or a new card's
//! page filled in when they have none.

use crate::reader::{css, pressed};
use dioxus::prelude::*;
use mail_domain::Address;
use mail_ui_kit::style as shared;
use ui_components::base::geometry::placement::{Align, Side};
use ui_components::components::content::label::{LabelRole, LabelStyle};
use ui_components::components::controls::button_model::Bezel;
use ui_components::components::overlays::tooltip::Tooltip;
use ui_components::focus::soon::focus_soon;
use ui_components::host::measure::MountedRef;
use ui_components::prelude::*;
use ui_components::root::common::Common;

use mail_ui_kit::menu::{MenuItem, anchor_at};
use mail_ui_kit::person::{Act, Person};
use mail_ui_kit::press::on_primary;
use mail_ui_model::copy;
use ui_components::components::content::avatar::{
    AvatarFace, AvatarShape, AvatarSize, AvatarTone, person_hue,
};

/// Where a person's name is: at rest, its card open under it, or its menu open at the pointer.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Asked {
    Resting,
    Card,
    Menu(Rect),
}

/// The key of Edit Contact….
const EDIT: &str = "edit-contact";

/// What a name offers, in its card and its menu: [`mail_ui_kit::person::rows`], with Edit
/// Contact… ([`mail_ui_kit::person::edit_card`]) in the card's row.
fn offered(
    person: &Person,
    shell: Option<&mail_ui_kit::view::Shell>,
    space: Option<&mail_ui_kit::space::Mail>,
) -> Vec<MenuItem> {
    mail_ui_kit::person::rows(person, false, shell, space)
        .into_iter()
        .map(|row| match Act::of_key(&row.key) {
            Some(Act::Card) => MenuItem::icon(EDIT, Icon::Pen, copy::menus::EDIT_CONTACT),
            Some(
                Act::Write | Act::Copy | Act::Search | Act::MailWith | Act::Favourite | Act::Vip,
            )
            | None => row,
        })
        .collect()
}

/// A person's name in the reader's header: the sender's in the headline type, a recipient's
/// (`quiet`) in the body's, and the VIP mark after it when they are one. A click opens their
/// card under it — who they are, then what can be done with them, the list ⌘K's person offers —
/// and a right click the same list at the pointer. The acts that need the window (writing, a search, the VIP mark) are there
/// where the reader says where its shell is ([`mail_ui_kit::vip::Marking`]).
#[component]
pub fn PersonName(person: Person, #[props(default)] quiet: bool) -> Element {
    let mut asked = use_signal(|| Asked::Resting);
    let mut at = use_signal(|| None::<MountedRef>);
    let marking = try_use_context::<mail_ui_kit::vip::Marking>();
    let vip = marking.is_some_and(|marking| marking.shell.read().vips.includes(&person.address));
    let open = !matches!(asked(), Asked::Resting);
    let spaces = try_use_context::<mail_ui_kit::space::Handle>();
    let items = if open {
        offered(
            &person,
            marking.map(|marking| marking.shell.read().clone()).as_ref(),
            spaces
                .map(|handle| handle.spaces().read().current().payload.clone())
                .as_ref(),
        )
    } else {
        Vec::new()
    };
    let on_pick = {
        let person = person.clone();
        move |key: String| {
            asked.set(Asked::Resting);
            if key == EDIT {
                let (address, name) = (person.address.clone(), person.name.clone());
                spawn(async move { mail_ui_kit::person::edit_card(&address, &name).await });
                return;
            }
            let Some(act) = Act::of_key(&key) else {
                return;
            };
            mail_ui_kit::person::run(act, &person, marking.map(|marking| marking.shell), None);
        }
    };
    let style = if quiet {
        LabelStyle::Body
    } else {
        LabelStyle::Headline
    };
    let shown = person.shown().to_owned();
    rsx! {
        span {
            class: css::person_name,
            role: "button",
            "aria-haspopup": "menu",
            "aria-expanded": if open { "true" } else { "false" },
            tabindex: "0",
            onkeydown: move |event: KeyboardEvent| {
                if pressed(&event) {
                    event.prevent_default();
                    event.stop_propagation();
                    asked.set(Asked::Card);
                }
            },
            onclick: move |event: MouseEvent| {
                event.stop_propagation();
                asked.set(Asked::Card);
            },
            oncontextmenu: move |event: MouseEvent| {
                event.prevent_default();
                event.stop_propagation();
                asked.set(Asked::Menu(mail_ui_kit::menu::point_rect(event.client_coordinates())));
            },
            onmounted: move |event: MountedEvent| at.set(Some(MountedRef(event.data()))),
            // The address behind the name; one named by their address says all a tip would.
            if shown == person.address {
                Label { text: shown, style, common: mail_ui_kit::common::classed(shared::truncate) }
            } else {
                Tooltip { text: person.address.clone(),
                    Label { text: shown, style, common: mail_ui_kit::common::classed(shared::truncate) }
                }
            }
        }
        if vip {
            mail_ui_kit::vip::VipMark {}
        }
        match asked() {
            Asked::Resting => rsx! {},
            Asked::Card => rsx! {
                PersonCard {
                    person: person.clone(),
                    anchor: at(),
                    items,
                    on_pick,
                    on_close: move |()| {
                        if *asked.peek() == Asked::Card {
                            asked.set(Asked::Resting);
                        }
                    },
                }
            },
            Asked::Menu(placed) => rsx! {
                mail_ui_kit::menu::Floating {
                    anchor: None,
                    placed: Some(placed),
                    title: String::new(),
                    items,
                    on_pick,
                    on_close: move |()| {
                        if matches!(*asked.peek(), Asked::Menu(_)) {
                            asked.set(Asked::Resting);
                        }
                    },
                }
            },
        }
    }
}

/// A person's card, hung from their name: their face, their name and their address, then what
/// can be done with them as a menu drawn in the card.
#[component]
fn PersonCard(
    person: Person,
    anchor: Option<MountedRef>,
    items: Vec<MenuItem>,
    on_pick: EventHandler<String>,
    on_close: EventHandler<()>,
) -> Element {
    let face = AvatarFace {
        initial: crate::reader::reading::initial(person.shown()),
        size: AvatarSize::Size34,
        tone: AvatarTone::Person(person_hue(&person.address)),
        shape: AvatarShape::Round,
    };
    let named = !person.name.trim().is_empty();
    rsx! {
        Popover {
            anchor: anchor_at(anchor),
            placement: Placement::new(Side::Bottom, Align::Start),
            gap: Px(4.0),
            arrow: false,
            onclose: move |()| on_close.call(()),
            div { class: css::person_card,
                div { class: css::person_card_head,
                    Avatar { initial: face.initial, size: face.size, tone: face.tone }
                    div { class: css::person_card_who,
                        Label { text: person.shown().to_owned(), style: LabelStyle::Headline, common: mail_ui_kit::common::classed(shared::truncate) }
                        if named {
                            Label { text: person.address.clone(), role: LabelRole::Secondary, style: LabelStyle::Footnote, common: mail_ui_kit::common::classed(shared::truncate) }
                        }
                    }
                }
                mail_ui_kit::menu::Floating {
                    anchor: None,
                    title: String::new(),
                    items,
                    flow: Flow::Inline,
                    // The card takes the keyboard as it opens: its menu is walked, and Escape
                    // closes it alone and gives the name the keyboard back.
                    common: Common {
                        mounted: Some(EventHandler::new(|event: MountedEvent| focus_soon(event.data()))),
                        ..Common::default()
                    },
                    on_pick: move |key: String| on_pick.call(key),
                    on_close: move |()| on_close.call(()),
                }
            }
        }
    }
}

/// A line of recipients: the first [`NAMED`] by name (their address when they gave none), each
/// its own [`PersonName`], then how many more, which shows the rest when pressed.
#[component]
pub fn People(people: Vec<Address>) -> Element {
    let mut all = use_signal(|| false);
    let more = people.len().saturating_sub(NAMED);
    let shown = if all() || more == 0 {
        people.len()
    } else {
        NAMED
    };
    let last = shown.saturating_sub(1);
    rsx! {
        span { class: css::people, "data-all": if all() { "true" } else { "false" },
            for (at, person) in people.iter().take(shown).enumerate() {
                span { key: "{at}-{person.email}", class: css::person,
                    PersonName { person: person_of(person), quiet: true }
                    if at < last {
                        Label { text: copy::status::LIST_SEPARATOR.to_owned() }
                    }
                }
            }
            if more > 0 && !all() {
                Button {
                    label: copy::controls::more_people(more),
                    bezel: Bezel::Inline,
                    title: people.iter().skip(NAMED).map(Address::shown).collect::<Vec<_>>().join(copy::status::LIST_SEPARATOR),
                    common: Common { aria_label: Some(copy::aria::show_all_people(people.len())), ..Common::default() },
                    onclick: on_primary(move || all.set(true)),
                }
            }
        }
    }
}

/// How many names a line of recipients spells out before it counts the rest.
pub const NAMED: usize = 2;

/// `address` as a person: their address, and the name the mail gave.
pub fn person_of(address: &Address) -> Person {
    Person {
        address: address.email.to_string(),
        name: address.name.clone().unwrap_or_default(),
    }
}
