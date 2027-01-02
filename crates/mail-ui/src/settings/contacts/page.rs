//! Settings › Contacts: the address book, a pane of two levels as Spaces is. Its root is a search
//! field over people's names and addresses with a button beside it that makes a contact or a group,
//! every person's card found, then the groups when there are any. A card's row pushes the card's
//! page, a group's row the group's.
//!
//! A card's page holds what a card says about a person: their photo, name, email addresses,
//! telephone numbers, postal addresses, organisation and a note. It is a draft until Save (Add
//! Contact for a new card), which keeps it as `mail_core::client::testing::core::contacts::people` makes an edit: onto
//! the card as it is, so what the page does not show stays on the card, and a synced card goes
//! back to its address book on the next sync. A field left empty at the end of a list is how a
//! person adds one more address or number. Delete Contact… asks first, and is there only for a
//! card made here or one whose address book can be written to: a card of a book only read is that
//! book's to delete.
//!
//! Merge Contacts… in that button's menu turns the rows into ones to choose from, and Merge makes
//! the chosen cards one, with Undo in the toast; Merge Duplicates… offers the same, already
//! chosen, when cards share an address.
//!
//! A group's page is written as it is used: its name when the field is left or on Return, a
//! member added from the field under the members, one taken out by its row's Remove. Every
//! write moves the pane's `edits`, which the pages read, so what they list follows.

use super::sync::BooksPage;
use crate::settings::css;
use crate::settings::field::leave_field;
use crate::settings::unsaved::{Edits, leave, use_unsaved};
use dioxus::prelude::*;
use mail_core::client::Client;
use mail_core::client::contacts::people::Details;
use mail_core::client::contacts::{Card, CardId, GroupId, Home};
use mail_domain::pim::Postal;
use ui_components::components::content::avatar::{
    AvatarFace, AvatarShape, AvatarSize, AvatarTone, person_hue,
};
use ui_components::components::fields::field_row::FieldRow;
use ui_components::components::fields::text_field_model::{FieldKind, FieldRows};
use ui_components::components::lists::list::model::ListStyle;
use ui_components::components::lists::row::size::RowSize;
use ui_components::components::menus::item::item::MenuItem;
use ui_components::components::overlays::alert_model::{AlertButton, AlertRole, AlertStyle};
use ui_components::focus::request::use_focus_request;
use ui_components::host::measure::MountedRef;
use ui_components::prelude::*;
use ui_components::root::common::Common;

use mail_ui_kit::book;
use mail_ui_kit::debounce::use_debounced_text;
use mail_ui_kit::escape::clear_on_escape;
use mail_ui_kit::key_list::KeyList;
use mail_ui_kit::motion::{Follow, Restore, tell};
use mail_ui_kit::pick::{Ask, choose, file_name};
use mail_ui_kit::press::on_primary;
use mail_ui_kit::settings_at::{SettingsAsked, SettingsAt};
use mail_ui_kit::view::{ContactsPage, Shell};
use mail_ui_kit::widgets::pull_down_button::PullDownButton;
use mail_ui_model::copy;

/// The stack's element id: its back buttons are `contacts-pane-back-root` and `-detail`.
const STACK: &str = "contacts-pane";

/// The element id of the button that makes a contact or a group, where the keyboard goes back to
/// from a new card.
pub const NEW_BUTTON: &str = "contacts-pane-new";

/// The element id of the Address Books row.
pub const BOOKS_ROW: &str = "contacts-pane-books";

/// The element id of the row that opens `page`, where the keyboard goes back to.
fn row_id(page: &ContactsPage) -> Option<String> {
    match page {
        ContactsPage::List => None,
        ContactsPage::Person(id) => Some(format!("contacts-pane-card-{}", key_of(&id.0))),
        ContactsPage::NewPerson(_) => Some(NEW_BUTTON.to_owned()),
        ContactsPage::Group(id) => Some(format!("contacts-pane-group-{}", key_of(&id.0))),
        ContactsPage::Books => Some(BOOKS_ROW.to_owned()),
    }
}

/// An id as an element id may hold it: letters and digits kept, anything else a dash.
pub fn key_of(id: &str) -> String {
    id.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// Push `page` over the list.
pub fn push(mut shell: Signal<Shell>, page: ContactsPage) {
    shell.write().contacts_pane = PanePath::new(ContactsPage::List).pushed(page);
}

/// Back to the list, as the back button, Escape and ⌘[ ask: a card with unsaved changes asks
/// first.
pub fn back(shell: Signal<Shell>) {
    leave(move || popped(shell));
}

/// Back to the list from a page that has nothing left to lose: it was saved or deleted.
fn popped(mut shell: Signal<Shell>) {
    let popped = shell.peek().contacts_pane.popped();
    shell.write().contacts_pane = popped;
}

fn client() -> Client {
    mail_ui_kit::live::client()
}

/// The first character of `name`, uppercased, for an avatar.
fn initial(name: &str) -> char {
    name.chars()
        .next()
        .and_then(|c| c.to_uppercase().next())
        .unwrap_or('?')
}

/// A card's face: its `photo` when it has one written in, else its initial on its address's hue.
fn face(card: &Card, photo: Option<String>, size: AvatarSize) -> RowLeading {
    let address = card.addresses.first().cloned().unwrap_or_default();
    match photo {
        Some(src) => RowLeading::Element(rsx! {
            img { class: css::contact_photo, "data-size": "row", src: "{src}", alt: "" }
        }),
        None => RowLeading::Avatar(AvatarFace {
            initial: initial(&card.name),
            size,
            tone: AvatarTone::Person(person_hue(&address)),
            shape: AvatarShape::Round,
        }),
    }
}

/// The pane: the people and groups at its root, a card or a group over them.
#[component]
pub fn Contacts(shell: Signal<Shell>) -> Element {
    let edits = use_signal(|| 0u64);
    // The group New Group just made, whose page puts the keyboard in its name once.
    let made = use_signal(|| None::<GroupId>);
    let path = shell.read().contacts_pane.clone();
    // The name of the card or group on top, read again with each write and each change.
    let named = use_resource(move || {
        let _ = edits();
        let _ = mail_ui_kit::live::moved_for(mail_core::client::Watch::CONTACTS);
        let top = shell.read().contacts_pane.current().clone();
        async move {
            let client = client();
            let name = match &top {
                ContactsPage::Person(id) => book::card(&client, id).await.map(|card| card.name),
                ContactsPage::Group(id) => book::group(&client, id).await.map(|group| group.name),
                ContactsPage::List | ContactsPage::NewPerson(_) | ContactsPage::Books => None,
            };
            (top, name)
        }
    });
    let title = use_callback(move |page: ContactsPage| match page {
        ContactsPage::List => copy::titles::CONTACTS.to_owned(),
        ContactsPage::NewPerson(_) => copy::titles::NEW_CONTACT.to_owned(),
        ContactsPage::Books => copy::titles::ADDRESS_BOOKS.to_owned(),
        ContactsPage::Person(_) | ContactsPage::Group(_) => named
            .read()
            .clone()
            .filter(|(top, _)| *top == page)
            .and_then(|(_, name)| name)
            // A page not read yet, or whose card is gone, has no name to give.
            .unwrap_or_default(),
    });
    let page = use_callback(move |page: ContactsPage| match page {
        ContactsPage::List => rsx! { ContactList { shell, edits, made } },
        ContactsPage::Person(id) => rsx! { CardPage { key: "{id}", shell, edits, id: Some(id) } },
        // Keyed by what it starts with: asked for another person, it is another page.
        ContactsPage::NewPerson(prefill) => {
            let key = format!("new-{}-{}", prefill.name, prefill.emails.join(","));
            rsx! { CardPage { key: "{key}", shell, edits, id: None, prefill } }
        }
        ContactsPage::Group(id) => rsx! { GroupPage { key: "{id}", shell, edits, made, id } },
        ContactsPage::Books => rsx! { BooksPage { edits } },
    });
    let opener = use_callback(|page: ContactsPage| row_id(&page));
    rsx! {
        PaneStack::<ContactsPage> {
            path,
            title,
            page,
            opener: Some(opener),
            on_back: move |()| back(shell),
            common: Common { id: Some(STACK.to_owned()), ..Common::default() },
        }
    }
}

/// The root: the search field and the button that makes a contact or a group, every card found,
/// then the groups when there are any.
#[component]
fn ContactList(shell: Signal<Shell>, edits: Signal<u64>, made: Signal<Option<GroupId>>) -> Element {
    let mut filter = use_signal(String::new);
    // The cards chosen to be merged, while they are being chosen.
    let mut chosen = use_signal(|| None::<Vec<CardId>>);
    // The store is asked once the box has been still, not once per keystroke; a write
    // elsewhere on the pane (`edits`) lists again.
    let quiet = use_debounced_text(filter);
    let found = use_resource(move || {
        let _ = edits();
        let _ = mail_ui_kit::live::moved_for(mail_core::client::Watch::CONTACTS);
        let text = quiet.settled.read().text.clone();
        async move {
            let client = client();
            let mut cards = Vec::new();
            for card in book::cards(&client, &text).await {
                let photo = match card.addresses.first() {
                    Some(address) => book::photo(&client, address).await,
                    // No address to look it up by: the card itself holds it.
                    None => book::details(&client, &card.id)
                        .await
                        .photo
                        .filter(|photo| photo.starts_with("data:image/")),
                };
                cards.push((card, photo));
            }
            let same = book::duplicates(&client).await;
            (text, cards, book::every_group(&client).await, same)
        }
    });
    // Nothing is listed, and nothing said to be missing, until the first read is in.
    let read = found.read().clone();
    let no_people = read
        .as_ref()
        .filter(|(_, cards, _, _)| cards.is_empty())
        .map(|(text, _, _, _)| match text.trim().is_empty() {
            true => copy::empty::NO_CONTACTS,
            false => copy::empty::NO_RESULTS,
        });
    // An unread book lists nobody.
    let (_, cards, every_group, same) = read.unwrap_or_default();
    // The first set of cards sharing an address, which the offer to merge starts with.
    let shared: Option<Vec<CardId>> = same
        .first()
        .map(|set| set.iter().map(|card| card.id.clone()).collect());
    let merging = chosen();
    let picked = merging.clone();
    let listed: Vec<CardId> = cards.iter().map(|(card, _)| card.id.clone()).collect();
    let people_pages: Vec<ContactsPage> = listed
        .iter()
        .map(|id| ContactsPage::Person(id.clone()))
        .collect();
    let group_pages: Vec<ContactsPage> = every_group
        .iter()
        .map(|group| ContactsPage::Group(group.id.clone()))
        .collect();
    let people: Vec<ListItem<String>> = cards
        .into_iter()
        .map(|(card, photo)| {
            let page = ContactsPage::Person(card.id.clone());
            let id = row_id(&page).unwrap_or_default();
            let name = card.name.clone();
            let address = card.addresses.first().cloned();
            let accessory = match &picked {
                None => Accessory::Chevron,
                Some(picked) if picked.contains(&card.id) => Accessory::Check(Check::On),
                Some(_) => Accessory::Check(Check::Off),
            };
            let this = card.id.clone();
            let choosing = picked.is_some();
            ListItem::row(
                id.clone(),
                name.clone(),
                rsx! {
                    Row {
                        leading: face(&card, photo, AvatarSize::Size28),
                        title: name.clone(),
                        detail: address.filter(|a| *a != name).map(TextLine::from),
                        accessory,
                        size: RowSize::Settings,
                        onclick: move |_| match choosing {
                            true => toggle(chosen, &this),
                            false => push(shell, page.clone()),
                        },
                        common: Common {
                            id: Some(id),
                            aria_label: Some(copy::aria::details_for(&name)),
                            ..Common::default()
                        },
                    }
                },
            )
        })
        .collect();
    let sync = vec![ListItem::row(
        BOOKS_ROW.to_owned(),
        copy::titles::ADDRESS_BOOKS.to_owned(),
        rsx! {
            Row {
                leading: RowLeading::Icon(Icon::Group),
                title: copy::titles::ADDRESS_BOOKS,
                accessory: Accessory::Chevron,
                size: RowSize::Settings,
                onclick: move |_| push(shell, ContactsPage::Books),
                common: Common {
                    id: Some(BOOKS_ROW.to_owned()),
                    aria_label: Some(copy::titles::ADDRESS_BOOKS.to_owned()),
                    ..Common::default()
                },
            }
        },
    )];
    let groups: Vec<ListItem<String>> = every_group
        .into_iter()
        .map(|group| {
            let page = ContactsPage::Group(group.id.clone());
            let id = row_id(&page).unwrap_or_default();
            let name = group.name.clone();
            ListItem::row(
                id.clone(),
                name.clone(),
                rsx! {
                    Row {
                        leading: RowLeading::Icon(Icon::Group),
                        title: name.clone(),
                        detail: Some(TextLine::from(copy::status::members(group.members.len()))),
                        accessory: Accessory::Chevron,
                        size: RowSize::Settings,
                        onclick: move |_| push(shell, page.clone()),
                        common: Common {
                            id: Some(id),
                            aria_label: Some(copy::aria::details_for(&name)),
                            ..Common::default()
                        },
                    }
                },
            )
        })
        .collect();
    rsx! {
        Form {
            div { class: "{css::contacts_find} {mail_ui_kit::style::on_page}",
                TextField {
                    label: copy::fields::SEARCH_CONTACTS,
                    value: filter(),
                    placeholder: copy::fields::SEARCH_CONTACTS,
                    kind: FieldKind::Search,
                    oninput: move |typed: String| filter.set(typed),
                    // Escape empties the field; empty, it leaves it.
                    onkey: move |event: KeyboardEvent| {
                        if !clear_on_escape(&event, &filter.cloned(), || filter.set(String::new())) {
                            leave_field(event);
                        }
                    },
                    common: Common { id: Some("contacts-pane-find".to_owned()), ..Common::default() },
                }
                Add { shell, edits, made, chosen }
            }
            FormSection {
                KeyList {
                    label: copy::titles::ADDRESS_BOOKS,
                    items: sync,
                    onpick: move |_| push(shell, ContactsPage::Books),
                }
            }
            if let Some(picked) = merging.clone() {
                div { class: css::acct_actions,
                    Button {
                        label: copy::controls::MERGE,
                        availability: if picked.len() > 1 { Availability::Enabled } else { Availability::Disabled },
                        onclick: on_primary(move || merge(edits, chosen)),
                        common: Common { id: Some("contacts-pane-merge".to_owned()), ..Common::default() },
                    }
                    Button {
                        label: copy::controls::CANCEL,
                        onclick: on_primary(move || chosen.set(None)),
                    }
                }
            } else if let Some(set) = shared {
                FormSection {
                    KeyList {
                        label: copy::menus::MERGE_DUPLICATES,
                        items: vec![ListItem::row(
                            "contacts-pane-duplicates".to_owned(),
                            copy::menus::MERGE_DUPLICATES.to_owned(),
                            rsx! {
                                Row {
                                    leading: RowLeading::Icon(Icon::Group),
                                    title: copy::menus::MERGE_DUPLICATES,
                                    size: RowSize::Settings,
                                    onclick: {
                                        let set = set.clone();
                                        move |_| chosen.set(Some(set.clone()))
                                    },
                                    common: Common { id: Some("contacts-pane-duplicates".to_owned()), ..Common::default() },
                                }
                            },
                        )],
                        onpick: move |_| chosen.set(Some(set.clone())),
                    }
                }
            }
            FormSection { title: Some(copy::headers::PEOPLE.to_owned()),
                if !people.is_empty() {
                    KeyList {
                        label: copy::headers::PEOPLE,
                        items: people,
                        onpick: move |key: String| {
                            if chosen.peek().is_none() {
                                push_keyed(shell, &people_pages, &key);
                                return;
                            }
                            let picked = listed.iter().find(|id| {
                                row_id(&ContactsPage::Person((*id).clone())).as_deref() == Some(key.as_str())
                            });
                            if let Some(id) = picked {
                                toggle(chosen, id);
                            }
                        },
                    }
                }
                if let Some(none) = no_people {
                    FieldRow { label: none }
                }
            }
            if !groups.is_empty() {
                FormSection { title: Some(copy::headers::GROUPS.to_owned()),
                    KeyList {
                        label: copy::headers::GROUPS,
                        items: groups,
                        onpick: move |key: String| push_keyed(shell, &group_pages, &key),
                    }
                }
            }
        }
    }
}

/// Choose `id` to be merged, or take it back.
fn toggle(mut chosen: Signal<Option<Vec<CardId>>>, id: &CardId) {
    if let Some(picked) = chosen.write().as_mut() {
        match picked.iter().position(|held| held == id) {
            Some(at) => {
                picked.remove(at);
            }
            None => picked.push(id.clone()),
        }
    }
}

/// Make the chosen cards one, saying so with an Undo.
fn merge(mut edits: Signal<u64>, mut chosen: Signal<Option<Vec<CardId>>>) {
    let Some(ids) = chosen.peek().clone() else {
        return;
    };
    spawn(async move {
        match book::merge(&client(), &ids).await {
            Ok(done) => {
                edits += 1;
                chosen.set(None);
                let said = copy::toasts::merged_contacts(&done.card.name);
                tell(said, Follow::Restore(Restore::Merged(Box::new(done))));
            }
            Err(why) => crate::settings::refused::say(copy::titles::NOT_SAVED, why),
        }
    });
}

/// What the button beside the search does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Does {
    Contact,
    Group,
    Import,
    Merge,
}

/// The button beside the search field, whose menu makes a contact or a group, imports a file of
/// contacts, or starts choosing cards to merge.
#[component]
fn Add(
    shell: Signal<Shell>,
    edits: Signal<u64>,
    made: Signal<Option<GroupId>>,
    chosen: Signal<Option<Vec<CardId>>>,
) -> Element {
    let mut button = use_signal(|| None::<MountedRef>);
    rsx! {
        // The button's own tip would say "Menu".
        Tooltip { text: copy::aria::ADD_CONTACT_OR_GROUP.to_owned(),
            PullDownButton::<Does> {
                items: vec![
                    MenuItem::new(Does::Contact, copy::controls::NEW_CONTACT),
                    MenuItem::new(Does::Group, copy::controls::NEW_GROUP),
                    MenuItem::new(Does::Import, copy::menus::IMPORT_FILE),
                    MenuItem::new(Does::Merge, copy::menus::MERGE_CONTACTS),
                ],
                icon: Icon::Plus,
                // A window with no renderer (the tests) has no rect to hang the menu from.
                anchor: Some(mail_ui_kit::menu::anchor_at(button())),
                common: Common {
                    id: Some(NEW_BUTTON.to_owned()),
                    aria_label: Some(copy::aria::ADD_CONTACT_OR_GROUP.to_owned()),
                    mounted: Some(EventHandler::new(move |event: MountedEvent| {
                        button.set(Some(MountedRef(event.data())));
                    })),
                    ..Common::default()
                },
                onpick: move |does: Does| match does {
                    Does::Contact => push(shell, ContactsPage::NewPerson(Details::default())),
                    Does::Group => make_group(shell, edits, made),
                    Does::Import => super::import_cards(),
                    Does::Merge => {
                        let mut chosen = chosen;
                        chosen.set(Some(Vec::new()));
                    }
                },
            }
        }
    }
}

/// Push the page among `pages` whose row has the list key `key`.
fn push_keyed(shell: Signal<Shell>, pages: &[ContactsPage], key: &str) {
    if let Some(page) = pages
        .iter()
        .find(|page| row_id(page).as_deref() == Some(key))
    {
        push(shell, page.clone());
    }
}

/// New Group: a group of nobody, named as the row is, and its page pushed to name it and fill it.
fn make_group(shell: Signal<Shell>, mut edits: Signal<u64>, mut made: Signal<Option<GroupId>>) {
    spawn(async move {
        match book::new_group(&client(), copy::controls::NEW_GROUP).await {
            Ok(group) => {
                edits += 1;
                made.set(Some(group.id.clone()));
                push(shell, ContactsPage::Group(group.id));
            }
            Err(why) => crate::settings::refused::say(copy::titles::NOT_SAVED, why),
        }
    });
}

/// Whether a card's page is asking before the card is deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Deleting {
    Showing,
    Asking,
}

/// A list of lines of a card — its addresses or its numbers — with one empty field after them
/// for one more. `at` is the line typed into, `typed` what it now says.
fn typed_into(lines: &mut Vec<String>, at: usize, typed: String) {
    if at < lines.len() {
        lines[at] = typed;
    } else {
        lines.push(typed);
    }
}

/// A card's page: its photo, name, addresses, numbers, postal addresses, organisation and note,
/// kept by Save; a new card's (`id` none) by Add Contact, starting as `prefill`, which leaving
/// unchanged loses nothing of.
#[component]
fn CardPage(
    shell: Signal<Shell>,
    edits: Signal<u64>,
    id: Option<CardId>,
    #[props(default)] prefill: Details,
) -> Element {
    let read = use_resource({
        let id = id.clone();
        move || {
            let _ = mail_ui_kit::live::moved_for(mail_core::client::Watch::CONTACTS);
            let id = id.clone();
            let prefill = prefill.clone();
            async move {
                let client = client();
                match &id {
                    Some(id) => {
                        let card = book::card(&client, id).await;
                        let deletable = match &card {
                            Some(card) => book::deletable(&client, card).await,
                            None => false,
                        };
                        (book::details(&client, id).await, card, deletable)
                    }
                    None => (prefill, None, false),
                }
            }
        }
    });
    // The draft starts as the card is kept, once read; the fields are the person's from then on.
    let mut draft = use_signal(Details::default);
    // What Save last kept, or the card as read: what leaving would fall back to.
    let mut kept = use_signal(Details::default);
    let mut started = use_signal(|| false);
    use_effect(move || {
        if let Some((details, _, _)) = read.read().clone()
            && !*started.peek()
        {
            started.set(true);
            kept.set(details.clone());
            draft.set(details);
        }
    });
    use_unsaved(
        move || match filled(&draft.peek()) == filled(&kept.peek()) {
            true => Edits::Kept,
            false => Edits::Unsaved,
        },
    );
    let mut deleting = use_signal(|| Deleting::Showing);
    // A card not read yet offers no deleting.
    let (held, deletable) = read
        .read()
        .clone()
        .map(|(_, card, deletable)| (card, deletable))
        .unwrap_or_default();
    // One its server has is deleted there too, which the question says.
    let on_server = held
        .as_ref()
        .is_some_and(|card| card.home != Home::Local && !card.home.is_unsent());
    let deletes = match on_server {
        true => copy::confirm::DELETE_SYNCED_CONTACT,
        false => copy::confirm::DELETE_CONTACT_KEEPS,
    };
    let shown = draft();
    let name = shown.name.clone();
    let emails: Vec<String> = shown
        .emails
        .iter()
        .cloned()
        .chain([String::new()])
        .collect();
    let phones: Vec<String> = shown
        .phones
        .iter()
        .cloned()
        .chain([String::new()])
        .collect();
    let save = {
        let id = id.clone();
        move || keep(shell, edits, kept, id.as_ref(), &draft.peek())
    };
    let save_on_enter = save.clone();
    let photo = shown.photo.clone().filter(|p| p.starts_with("data:image/"));
    rsx! {
        Form {
            FormSection {
                FieldRow { label: copy::fields::PHOTO,
                    div { class: css::contact_photo_row,
                        match photo {
                            Some(src) => rsx! {
                                img { class: css::contact_photo, "data-size": "page", src: "{src}", alt: copy::aria::photo_of(&name) }
                            },
                            // Nobody yet has no face.
                            None if name.trim().is_empty() => rsx! {},
                            None => rsx! {
                                Avatar {
                                    initial: initial(&name),
                                    size: AvatarSize::Size48,
                                    tone: AvatarTone::Person(person_hue(shown.emails.first().map_or("", String::as_str))),
                                }
                            },
                        }
                        Button {
                            label: copy::controls::CHOOSE_PHOTO,
                            onclick: on_primary(move || choose_photo(draft)),
                        }
                        if shown.photo.is_some() {
                            Button {
                                label: copy::controls::REMOVE_PHOTO,
                                onclick: on_primary(move || draft.write().photo = None),
                            }
                        }
                    }
                }
                FieldRow { label: copy::fields::NAME,
                    TextField {
                        label: copy::fields::NAME,
                        value: name.clone(),
                        placeholder: copy::fields::NAME,
                        focus: if id.is_none() { FieldFocus::OnMount } else { FieldFocus::Manual },
                        onkey: leave_field,
                        oninput: move |typed: String| draft.write().name = typed,
                        onsubmit: move |_| save_on_enter(),
                        common: Common { id: Some("contact-name".to_owned()), ..Common::default() },
                    }
                }
                for (at, email) in emails.into_iter().enumerate() {
                    FieldRow { key: "email-{at}", label: copy::fields::EMAIL,
                        TextField {
                            label: copy::fields::EMAIL,
                            value: email,
                            placeholder: copy::fields::ANOTHER_EMAIL,
                            onkey: leave_field,
                            oninput: move |typed: String| typed_into(&mut draft.write().emails, at, typed),
                            common: Common { id: Some(format!("contact-email-{at}")), ..Common::default() },
                        }
                    }
                }
                for (at, phone) in phones.into_iter().enumerate() {
                    FieldRow { key: "phone-{at}", label: copy::fields::PHONE,
                        TextField {
                            label: copy::fields::PHONE,
                            value: phone,
                            placeholder: copy::fields::ANOTHER_PHONE,
                            onkey: leave_field,
                            oninput: move |typed: String| typed_into(&mut draft.write().phones, at, typed),
                            common: Common { id: Some(format!("contact-phone-{at}")), ..Common::default() },
                        }
                    }
                }
                FieldRow { label: copy::fields::ORGANISATION,
                    TextField {
                        label: copy::fields::ORGANISATION,
                        value: shown.org.clone(),
                        onkey: leave_field,
                        oninput: move |typed: String| draft.write().org = typed,
                    }
                }
            }
            FormSection { title: Some(copy::headers::ADDRESSES.to_owned()),
                for (at, postal) in shown.postal.iter().cloned().enumerate() {
                    PostalFields { key: "postal-{at}", draft, at, postal }
                }
                KeyList {
                    label: copy::controls::ADD_ADDRESS,
                    items: vec![ListItem::row(
                        "contact-add-address".to_owned(),
                        copy::controls::ADD_ADDRESS.to_owned(),
                        rsx! {
                            Row {
                                leading: mail_ui_kit::common::add_mark(),
                                title: copy::controls::ADD_ADDRESS,
                                size: RowSize::Settings,
                                onclick: move |_| draft.write().postal.push(Postal::default()),
                                common: Common { id: Some("contact-add-address".to_owned()), ..Common::default() },
                            }
                        },
                    )],
                    onpick: move |_| draft.write().postal.push(Postal::default()),
                }
            }
            FormSection {
                FieldRow { label: copy::fields::NOTE,
                    TextField {
                        label: copy::fields::NOTE,
                        value: shown.note.clone(),
                        kind: FieldKind::Multiline,
                        rows: FieldRows::Three,
                        onkey: leave_field,
                        oninput: move |typed: String| draft.write().note = typed,
                    }
                }
            }
            div { class: css::acct_actions,
                Button {
                    label: if id.is_some() { copy::controls::SAVE } else { copy::controls::ADD_CONTACT },
                    onclick: on_primary(save),
                    common: Common { id: Some("contact-save".to_owned()), ..Common::default() },
                }
                if deletable {
                    Button {
                        label: copy::controls::DELETE_CONTACT,
                        destructive: true,
                        common: Common { aria_label: Some(copy::confirm::delete_contact(&name)), ..Common::default() },
                        onclick: on_primary(move || deleting.set(Deleting::Asking)),
                    }
                }
            }
        }
        if deleting() == Deleting::Asking {
            Alert {
                title: copy::confirm::delete_contact(&name),
                message: Some(TextLine::from(deletes)),
                style: AlertStyle::Critical,
                buttons: vec![
                    AlertButton::new(copy::controls::DELETE, AlertRole::Destructive, EventHandler::new({
                        let id = id.clone();
                        move |()| {
                            deleting.set(Deleting::Showing);
                            if let Some(id) = &id {
                                forget(shell, edits, id);
                            }
                        }
                    })),
                    AlertButton::new(
                        copy::controls::CANCEL,
                        AlertRole::Cancel,
                        EventHandler::new(move |()| deleting.set(Deleting::Showing)),
                    ),
                ],
            }
        }
    }
}

/// One postal address of the draft: its street, city, region, code and country.
#[component]
fn PostalFields(draft: Signal<Details>, at: usize, postal: Postal) -> Element {
    let mut draft = draft;
    let mut set = move |part: fn(&mut Postal) -> &mut String, typed: String| {
        if let Some(postal) = draft.write().postal.get_mut(at) {
            *part(postal) = typed;
        }
    };
    rsx! {
        FieldRow { label: copy::fields::STREET,
            TextField {
                label: copy::fields::STREET,
                value: postal.street.clone(),
                onkey: leave_field,
                oninput: move |typed: String| set(|p| &mut p.street, typed),
            }
        }
        FieldRow { label: copy::fields::CITY,
            TextField {
                label: copy::fields::CITY,
                value: postal.locality.clone(),
                onkey: leave_field,
                oninput: move |typed: String| set(|p| &mut p.locality, typed),
            }
        }
        FieldRow { label: copy::fields::REGION,
            TextField {
                label: copy::fields::REGION,
                value: postal.region.clone(),
                onkey: leave_field,
                oninput: move |typed: String| set(|p| &mut p.region, typed),
            }
        }
        FieldRow { label: copy::fields::POSTAL_CODE,
            TextField {
                label: copy::fields::POSTAL_CODE,
                value: postal.code.clone(),
                onkey: leave_field,
                oninput: move |typed: String| set(|p| &mut p.code, typed),
            }
        }
        FieldRow { label: copy::fields::COUNTRY,
            TextField {
                label: copy::fields::COUNTRY,
                value: postal.country.clone(),
                onkey: leave_field,
                oninput: move |typed: String| set(|p| &mut p.country, typed),
            }
        }
    }
}

/// Ask for a picture and put it on the draft, or say why it cannot go there.
fn choose_photo(mut draft: Signal<Details>) {
    choose(Ask::Picture, None, move |paths| {
        spawn(async move {
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let name = file_name(&path);
            let read = tokio::task::spawn_blocking(move || std::fs::read(path)).await;
            match read {
                Ok(Ok(bytes)) => match book::photo_url(&name, &bytes) {
                    Ok(url) => draft.write().photo = Some(url),
                    Err(why) => crate::settings::refused::say(copy::titles::NOT_SAVED, why),
                },
                _ => crate::settings::refused::say(
                    copy::titles::NOT_READ,
                    copy::errors::cannot_read(&name),
                ),
            }
        });
    });
}

/// What `details` says, without the empty lines a field leaves once it is typed in and emptied,
/// or a postal address added and not filled.
fn filled(details: &Details) -> Details {
    let mut filled = details.clone();
    filled.emails.retain(|line| !line.is_empty());
    filled.phones.retain(|line| !line.is_empty());
    filled.postal.retain(|postal| *postal != Postal::default());
    filled
}

/// Keep the draft as `id`'s card, or as a new one, and say only a failure; `kept` holds it from
/// then. A new card's page goes back to the list, which shows it; one that was asked for filled
/// in is from then on that card's page, so that Settings opened again does not offer to make the
/// same person twice.
fn keep(
    shell: Signal<Shell>,
    mut edits: Signal<u64>,
    mut kept: Signal<Details>,
    id: Option<&CardId>,
    draft: &Details,
) {
    let (id, draft) = (id.cloned(), draft.clone());
    let asked = try_consume_context::<SettingsAsked>();
    spawn(async move {
        match book::keep_card(&client(), id.as_ref(), &draft).await {
            Ok(card) => {
                if id.is_none()
                    && let Some(asked) = asked
                    && matches!(asked.at(), SettingsAt::NewCard(_))
                {
                    asked.remember(SettingsAt::Card(card.id));
                }
                edits += 1;
                kept.set(draft);
                if id.is_none() {
                    popped(shell);
                }
            }
            Err(why) => crate::settings::refused::say(copy::titles::NOT_SAVED, why),
        }
    });
}

/// Delete a card and go back to the list.
fn forget(shell: Signal<Shell>, mut edits: Signal<u64>, id: &CardId) {
    let id = id.clone();
    spawn(async move {
        match book::forget_card(&client(), &id).await {
            Ok(()) => {
                edits += 1;
                popped(shell);
            }
            Err(why) => crate::settings::refused::say(copy::titles::NOT_SAVED, why),
        }
    });
}

/// A group's page: its name, its members each with Remove, a field to add more, and Delete
/// Group… for a group made here.
#[component]
fn GroupPage(
    shell: Signal<Shell>,
    edits: Signal<u64>,
    made: Signal<Option<GroupId>>,
    id: GroupId,
) -> Element {
    // A group just made opens with its name selected, for the first key to replace.
    let request = use_focus_request().with_select_all();
    let name_focus = use_hook(|| {
        let mut made = made;
        if *made.peek() == Some(id.clone()) {
            made.set(None);
            FieldFocus::Controlled(request)
        } else {
            FieldFocus::Manual
        }
    });
    // Read, so each write here draws the group again.
    let read = use_resource({
        let id = id.clone();
        move || {
            let _ = edits();
            let _ = mail_ui_kit::live::moved_for(mail_core::client::Watch::CONTACTS);
            let id = id.clone();
            async move {
                let client = client();
                match book::group(&client, &id).await {
                    Some(group) => {
                        let members = book::members(&client, &group).await;
                        Some((group, members))
                    }
                    None => None,
                }
            }
        }
    });
    let mut adding = use_signal(String::new);
    let mut deleting = use_signal(|| Deleting::Showing);
    // What the person typed for the name; until then the field is the group as named.
    let mut named = use_signal(|| None::<String>);
    // Nothing is drawn until the group is read; a group gone from elsewhere draws nothing either.
    let Some(Some((group, listed))) = read.read().clone() else {
        return rsx! {};
    };
    let local = group.home == Home::Local;
    let name = group.name.clone();
    let members: Vec<ListItem<String>> = listed
        .into_iter()
        .map(|(uri, said)| {
            let remove = EventHandler::new({
                let (id, uri) = (id.clone(), uri.clone());
                move |()| {
                    let (id, uri) = (id.clone(), uri.clone());
                    spawn(async move {
                        write(edits, |client| async move {
                            book::remove_member(&client, &id, &uri).await
                        })
                        .await;
                    });
                }
            });
            ListItem::row(
                uri.clone(),
                said.clone(),
                rsx! {
                    Row {
                        title: said.clone(),
                        size: RowSize::Settings,
                        accessory: Accessory::Slot(rsx! {
                            Button {
                                label: copy::controls::REMOVE,
                                common: Common { aria_label: Some(copy::aria::remove_member(&said)), ..Common::default() },
                                onclick: on_primary(move || remove.call(())),
                            }
                        }),
                    }
                },
            )
        })
        .collect();
    let rename = {
        let id = id.clone();
        move || {
            let Some(typed) = named.peek().clone() else {
                return;
            };
            if typed.trim() != name.trim() {
                let id = id.clone();
                spawn(async move {
                    write(edits, |client| async move {
                        book::rename_group(&client, &id, &typed).await
                    })
                    .await;
                });
            }
        }
    };
    let rename_on_enter = rename.clone();
    let add = {
        let id = id.clone();
        move || {
            let typed = adding.peek().clone();
            if typed.trim().is_empty() {
                return;
            }
            let id = id.clone();
            spawn(async move {
                let added = write(edits, |client| async move {
                    book::add_members(&client, &id, &typed).await
                })
                .await;
                if added {
                    adding.set(String::new());
                }
            });
        }
    };
    let add_on_enter = add.clone();
    rsx! {
        Form {
            FormSection {
                FieldRow { label: copy::fields::NAME,
                    TextField {
                        label: copy::fields::GROUP_NAME,
                        // Until something is typed, the field is the group as named.
                        value: named().unwrap_or_else(|| group.name.clone()),
                        placeholder: copy::fields::GROUP_NAME,
                        focus: name_focus,
                        onkey: leave_field,
                        oninput: move |typed: String| named.set(Some(typed)),
                        onblur: move |()| rename(),
                        onsubmit: move |_| rename_on_enter(),
                        common: Common { id: Some("group-name".to_owned()), ..Common::default() },
                    }
                }
            }
            FormSection { title: Some(copy::headers::MEMBERS.to_owned()),
                if !members.is_empty() {
                    List::<String> { label: copy::headers::MEMBERS, items: members, style: ListStyle::Grouped }
                }
                FieldRow { label: copy::fields::EMAIL,
                    TextField {
                        label: copy::fields::ADD_MEMBERS,
                        value: adding(),
                        placeholder: copy::fields::ADD_MEMBERS,
                        onkey: leave_field,
                        oninput: move |typed: String| adding.set(typed),
                        onsubmit: move |_| add_on_enter(),
                        common: Common { id: Some("group-add".to_owned()), ..Common::default() },
                    }
                    Button {
                        label: copy::controls::ADD,
                        onclick: on_primary(add),
                        common: Common { id: Some("group-add-button".to_owned()), ..Common::default() },
                    }
                }
            }
            if local {
                div { class: css::acct_actions,
                    Button {
                        label: copy::controls::DELETE_GROUP,
                        destructive: true,
                        common: Common { aria_label: Some(copy::confirm::delete_group(&group.name)), ..Common::default() },
                        onclick: on_primary(move || deleting.set(Deleting::Asking)),
                    }
                }
            }
        }
        if deleting() == Deleting::Asking {
            Alert {
                title: copy::confirm::delete_group(&group.name),
                message: Some(TextLine::from(copy::confirm::DELETE_GROUP_KEEPS)),
                style: AlertStyle::Critical,
                buttons: vec![
                    AlertButton::new(copy::controls::DELETE, AlertRole::Destructive, EventHandler::new({
                        let id = id.clone();
                        move |()| {
                            deleting.set(Deleting::Showing);
                            let id = id.clone();
                            spawn(async move {
                                let forgotten = write(edits, |client| async move {
                                    book::forget_group(&client, &id).await
                                })
                                .await;
                                if forgotten {
                                    popped(shell);
                                }
                            });
                        }
                    })),
                    AlertButton::new(
                        copy::controls::CANCEL,
                        AlertRole::Cancel,
                        EventHandler::new(move |()| deleting.set(Deleting::Showing)),
                    ),
                ],
            }
        }
    }
}

/// Make one write of the pane's, move `edits` when it is made, and say why when it is not.
/// Whether it was made.
async fn write<Fut>(mut edits: Signal<u64>, made: impl FnOnce(Client) -> Fut) -> bool
where
    Fut: std::future::Future<Output = Result<(), String>>,
{
    match made(client()).await {
        Ok(()) => {
            edits += 1;
            true
        }
        Err(why) => {
            crate::settings::refused::say(copy::titles::NOT_SAVED, why);
            false
        }
    }
}
