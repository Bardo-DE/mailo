//! Settings › Contacts: the address book, a pane of two levels as Spaces is. Its root lists every
//! person's card, found by a search field over their names and addresses, then New Contact; then
//! every group, then New Group. A card's row pushes the card's page, a group's row the group's.
//!
//! A card's page holds what a card says about a person: their photo, name, email addresses,
//! telephone numbers, postal addresses, organisation and a note. It is a draft until Save (Add
//! Contact for a new card), which keeps it as `mail_core::contacts::people` makes an edit: onto
//! the card as it is, so what the page does not show stays on the card, and a synced card goes
//! back to its address book on the next sync. A field left empty at the end of a list is how a
//! person adds one more address or number. Delete Contact… asks first, and is there only for a
//! card made here: a synced card is its address book's to delete.
//!
//! A group's page is written as it is used: its name when the field is left or on Return, a
//! member added from the field under the members, one taken out by its row's Remove. Every
//! write moves the pane's `edits`, which the pages read, so what they list follows.

use dioxus::prelude::*;
use mail_core::client::Client;
use mail_core::client::contacts::people::Details;
use mail_core::client::contacts::{CardId, GroupHome, GroupId, PersonCard};
use mail_domain::pim::Postal;
use ui_components::components::content::avatar::{
    AvatarFace, AvatarShape, AvatarSize, AvatarTone, person_hue,
};
use ui_components::components::fields::field_row::FieldRow;
use ui_components::components::fields::text_field_model::{FieldKind, FieldRows};
use ui_components::components::lists::list::model::ListStyle;
use ui_components::components::lists::row::size::RowSize;
use ui_components::components::overlays::alert_model::{AlertButton, AlertRole, AlertStyle};
use ui_components::prelude::*;
use ui_components::root::common::Common;

use mail_ui_kit::book;
use mail_ui_kit::debounce::use_debounced_text;
use mail_ui_kit::escape::clear_on_escape;
use mail_ui_kit::motion::{Follow, tell};
use mail_ui_kit::pick::{Ask, choose, file_name};
use mail_ui_kit::press::on_primary;
use mail_ui_kit::view::{ContactsPage, Shell};
use mail_ui_model::copy;

/// The stack's element id: its back buttons are `contacts-pane-back-root` and `-detail`.
const STACK: &str = "contacts-pane";

/// The element id of the New Contact row, where the keyboard goes back to from a new card.
pub const NEW_ROW: &str = "contacts-pane-new";

/// The element id of the row that opens `page`, where the keyboard goes back to.
fn row_id(page: &ContactsPage) -> Option<String> {
    match page {
        ContactsPage::List => None,
        ContactsPage::Person(id) => Some(format!("contacts-pane-card-{}", key_of(&id.0))),
        ContactsPage::NewPerson => Some(NEW_ROW.to_owned()),
        ContactsPage::Group(id) => Some(format!("contacts-pane-group-{}", key_of(&id.0))),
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

/// Back to the list, as the back button, Escape and ⌘[ ask.
pub fn back(mut shell: Signal<Shell>) {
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
fn face(card: &PersonCard, photo: Option<String>, size: AvatarSize) -> RowLeading {
    let address = card.addresses.first().cloned().unwrap_or_default();
    match photo {
        Some(src) => RowLeading::Element(rsx! {
            img { class: "contact-photo", "data-size": "row", src: "{src}", alt: "" }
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
    let path = shell.read().contacts_pane.clone();
    // The name of the card or group on top, read again with each write and each change.
    let named = use_resource(move || {
        let _ = edits();
        let _ = mail_ui_kit::live::moved_for(mail_core::client::Watch::CONTACTS);
        let top = shell.read().contacts_pane.current().clone();
        async move {
            let client = client();
            let name = match &top {
                ContactsPage::Person(id) => {
                    book::card(&client, id).await.map(|card| card.name)
                }
                ContactsPage::Group(id) => {
                    book::group(&client, id).await.map(|group| group.name)
                }
                ContactsPage::List | ContactsPage::NewPerson => None,
            };
            (top, name)
        }
    });
    let title = use_callback(move |page: ContactsPage| match page {
        ContactsPage::List => copy::titles::CONTACTS.to_owned(),
        ContactsPage::NewPerson => copy::controls::NEW_CONTACT.to_owned(),
        ContactsPage::Person(_) | ContactsPage::Group(_) => named
            .read()
            .clone()
            .filter(|(top, _)| *top == page)
            .and_then(|(_, name)| name)
            // A page not read yet, or whose card is gone, has no name to give.
            .unwrap_or_default(),
    });
    let page = use_callback(move |page: ContactsPage| match page {
        ContactsPage::List => rsx! { ContactList { shell, edits } },
        ContactsPage::Person(id) => rsx! { CardPage { key: "{id}", shell, edits, id: Some(id) } },
        ContactsPage::NewPerson => rsx! { CardPage { shell, edits, id: None } },
        ContactsPage::Group(id) => rsx! { GroupPage { key: "{id}", shell, edits, id } },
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

/// The root: the search field, every card found and New Contact, then every group and New Group.
#[component]
fn ContactList(shell: Signal<Shell>, edits: Signal<u64>) -> Element {
    let mut filter = use_signal(String::new);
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
                    None => None,
                };
                cards.push((card, photo));
            }
            (cards, book::every_group(&client).await)
        }
    });
    // Nothing is listed until the first read is in.
    let (cards, every_group) = found.read().clone().unwrap_or_default();
    let people: Vec<ListItem<String>> = cards
        .into_iter()
        .map(|(card, photo)| {
            let page = ContactsPage::Person(card.id.clone());
            let id = row_id(&page).unwrap_or_default();
            let name = card.name.clone();
            let address = card.addresses.first().cloned();
            ListItem::row(
                id.clone(),
                name.clone(),
                rsx! {
                    Row {
                        leading: face(&card, photo, AvatarSize::Size28),
                        title: name.clone(),
                        detail: address.filter(|a| *a != name).map(TextLine::from),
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
    let new_contact = vec![ListItem::row(
        NEW_ROW.to_owned(),
        copy::controls::NEW_CONTACT.to_owned(),
        rsx! {
            Row {
                leading: mail_ui_kit::common::add_mark(),
                title: copy::controls::NEW_CONTACT,
                size: RowSize::Settings,
                onclick: move |_| push(shell, ContactsPage::NewPerson),
                common: Common {
                    id: Some(NEW_ROW.to_owned()),
                    aria_label: Some(copy::aria::ADD_A_CONTACT.to_owned()),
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
                        accessory: Accessory::Text(copy::status::members(group.members.len())),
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
    let new_group = vec![ListItem::row(
        "contacts-pane-new-group".to_owned(),
        copy::controls::NEW_GROUP.to_owned(),
        rsx! {
            Row {
                leading: mail_ui_kit::common::add_mark(),
                title: copy::controls::NEW_GROUP,
                size: RowSize::Settings,
                onclick: move |_| make_group(shell, edits),
                common: Common {
                    id: Some("contacts-pane-new-group".to_owned()),
                    aria_label: Some(copy::aria::ADD_A_GROUP.to_owned()),
                    ..Common::default()
                },
            }
        },
    )];
    rsx! {
        Form {
            FormSection {
                TextField {
                    label: copy::fields::SEARCH_CONTACTS,
                    value: filter(),
                    placeholder: copy::fields::SEARCH_CONTACTS,
                    kind: FieldKind::Search,
                    oninput: move |typed: String| filter.set(typed),
                    // Escape empties the field; empty, it has nothing to close, so the key goes on.
                    onkey: move |event: KeyboardEvent| {
                        clear_on_escape(&event, &filter.cloned(), || filter.set(String::new()));
                    },
                    common: Common { id: Some("contacts-pane-find".to_owned()), ..Common::default() },
                }
            }
            FormSection { title: Some(copy::headers::PEOPLE.to_owned()),
                if !people.is_empty() {
                    List::<String> { label: copy::headers::PEOPLE, items: people, style: ListStyle::Grouped }
                }
            }
            FormSection {
                List::<String> { label: copy::aria::ADD_A_CONTACT, items: new_contact, style: ListStyle::Grouped }
            }
            FormSection { title: Some(copy::headers::GROUPS.to_owned()),
                if !groups.is_empty() {
                    List::<String> { label: copy::headers::GROUPS, items: groups, style: ListStyle::Grouped }
                }
            }
            FormSection {
                List::<String> { label: copy::aria::ADD_A_GROUP, items: new_group, style: ListStyle::Grouped }
            }
        }
    }
}

/// New Group: a group of nobody, named as the row is, and its page pushed to name it and fill it.
fn make_group(shell: Signal<Shell>, mut edits: Signal<u64>) {
    spawn(async move {
        match book::new_group(&client(), copy::controls::NEW_GROUP).await {
            Ok(group) => {
                edits += 1;
                push(shell, ContactsPage::Group(group.id));
            }
            Err(why) => tell(why, Follow::Nothing),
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
/// kept by Save; a new card's (`id` none) by Add Contact.
#[component]
fn CardPage(shell: Signal<Shell>, edits: Signal<u64>, id: Option<CardId>) -> Element {
    let read = use_resource({
        let id = id.clone();
        move || {
            let _ = mail_ui_kit::live::moved_for(mail_core::client::Watch::CONTACTS);
            let id = id.clone();
            async move {
                let client = client();
                match &id {
                    Some(id) => (
                        book::details(&client, id).await,
                        book::card(&client, id).await,
                    ),
                    None => (Details::default(), None),
                }
            }
        }
    });
    // The draft starts as the card is kept, once read; the fields are the person's from then on.
    let mut draft = use_signal(Details::default);
    let mut started = use_signal(|| false);
    use_effect(move || {
        if let Some((details, _)) = read.read().clone()
            && !*started.peek()
        {
            started.set(true);
            draft.set(details);
        }
    });
    let mut deleting = use_signal(|| Deleting::Showing);
    let held = read.read().clone().and_then(|(_, card)| card);
    let local = held
        .as_ref()
        .is_some_and(|card| card.home == GroupHome::Local);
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
        move || keep(shell, edits, id.as_ref(), &draft.peek())
    };
    let save_on_enter = save.clone();
    let photo = shown.photo.clone().filter(|p| p.starts_with("data:image/"));
    rsx! {
        Form {
            FormSection {
                FieldRow { label: copy::fields::PHOTO,
                    div { class: "contact-photo-row",
                        match photo {
                            Some(src) => rsx! {
                                img { class: "contact-photo", "data-size": "page", src: "{src}", alt: copy::aria::photo_of(&name) }
                            },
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
                            oninput: move |typed: String| typed_into(&mut draft.write().phones, at, typed),
                            common: Common { id: Some(format!("contact-phone-{at}")), ..Common::default() },
                        }
                    }
                }
                FieldRow { label: copy::fields::ORGANISATION,
                    TextField {
                        label: copy::fields::ORGANISATION,
                        value: shown.org.clone(),
                        oninput: move |typed: String| draft.write().org = typed,
                    }
                }
            }
            FormSection { title: Some(copy::headers::ADDRESSES.to_owned()),
                for (at, postal) in shown.postal.iter().cloned().enumerate() {
                    PostalFields { key: "postal-{at}", draft, at, postal }
                }
                div { class: "acct-actions",
                    Button {
                        label: copy::controls::ADD_ADDRESS,
                        onclick: on_primary(move || draft.write().postal.push(Postal::default())),
                    }
                }
            }
            FormSection {
                FieldRow { label: copy::fields::NOTE,
                    TextField {
                        label: copy::fields::NOTE,
                        value: shown.note.clone(),
                        kind: FieldKind::Multiline,
                        rows: FieldRows::Three,
                        oninput: move |typed: String| draft.write().note = typed,
                    }
                }
            }
            div { class: "acct-actions",
                Button {
                    label: if id.is_some() { copy::controls::SAVE } else { copy::controls::ADD_CONTACT },
                    onclick: on_primary(save),
                    common: Common { id: Some("contact-save".to_owned()), ..Common::default() },
                }
                if local {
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
                message: Some(TextLine::from(copy::confirm::DELETE_CONTACT_KEEPS)),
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
                oninput: move |typed: String| set(|p| &mut p.street, typed),
            }
        }
        FieldRow { label: copy::fields::CITY,
            TextField {
                label: copy::fields::CITY,
                value: postal.locality.clone(),
                oninput: move |typed: String| set(|p| &mut p.locality, typed),
            }
        }
        FieldRow { label: copy::fields::REGION,
            TextField {
                label: copy::fields::REGION,
                value: postal.region.clone(),
                oninput: move |typed: String| set(|p| &mut p.region, typed),
            }
        }
        FieldRow { label: copy::fields::POSTAL_CODE,
            TextField {
                label: copy::fields::POSTAL_CODE,
                value: postal.code.clone(),
                oninput: move |typed: String| set(|p| &mut p.code, typed),
            }
        }
        FieldRow { label: copy::fields::COUNTRY,
            TextField {
                label: copy::fields::COUNTRY,
                value: postal.country.clone(),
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
                    Err(why) => tell(why, Follow::Nothing),
                },
                _ => tell(copy::errors::cannot_read(&name), Follow::Nothing),
            }
        });
    });
}

/// Keep the draft as `id`'s card, or as a new one, and say only a failure. A new card's page
/// goes back to the list, which shows it.
fn keep(shell: Signal<Shell>, mut edits: Signal<u64>, id: Option<&CardId>, draft: &Details) {
    let (id, draft) = (id.cloned(), draft.clone());
    spawn(async move {
        match book::keep_card(&client(), id.as_ref(), &draft).await {
            Ok(_) => {
                edits += 1;
                if id.is_none() {
                    back(shell);
                }
            }
            Err(why) => tell(why, Follow::Nothing),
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
                back(shell);
            }
            Err(why) => tell(why, Follow::Nothing),
        }
    });
}

/// A group's page: its name, its members each with Remove, a field to add more, and Delete
/// Group… for a group made here.
#[component]
fn GroupPage(shell: Signal<Shell>, edits: Signal<u64>, id: GroupId) -> Element {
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
    // The name field starts as the group is named, once read; the field is the person's from then on.
    let mut named = use_signal(String::new);
    let mut started = use_signal(|| false);
    use_effect(move || {
        if let Some(Some((group, _))) = read.read().clone()
            && !*started.peek()
        {
            started.set(true);
            named.set(group.name);
        }
    });
    // Nothing is drawn until the group is read; a group gone from elsewhere draws nothing either.
    let Some(Some((group, listed))) = read.read().clone() else {
        return rsx! {};
    };
    let local = group.home == GroupHome::Local;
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
            let typed = named.peek().clone();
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
    let mut add_on_enter = add.clone();
    rsx! {
        Form {
            FormSection {
                FieldRow { label: copy::fields::NAME,
                    TextField {
                        label: copy::fields::GROUP_NAME,
                        value: named(),
                        placeholder: copy::fields::GROUP_NAME,
                        oninput: move |typed: String| named.set(typed),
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
                div { class: "acct-actions",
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
                                    back(shell);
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
            tell(why, Follow::Nothing);
            false
        }
    }
}
