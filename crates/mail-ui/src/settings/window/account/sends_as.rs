//! Sending as, on an account's page: the name the account's own address goes out under, and the
//! other addresses it sends as, its aliases, each with its own name and Reply-To.
//!
//! The Full name field is kept when it is left or Return is pressed, as a Space's name is. An
//! alias is edited in fields of its own under the list, opened by its row or by Add Alias…, and
//! kept by Save, which is where a typed address is read: one that is not an address, or that the
//! account already sends as, is said under the fields and nothing is kept. The fields open with the
//! keyboard in Name and scrolled into view, and leaving them with something typed asks first
//! ([`crate::settings::unsaved`]). Remove Alias asks
//! first: a draft written as it goes back to the account's own address
//! (`mail_core::client::testing::core::identity::remove_alias`), and its signatures are deleted with it.
//!
//! The add sheet has no name field: its fields are what signs in, and a
//! browser sign-in has no form at all. So the name is given here, for a new account and an old
//! one alike.

use crate::settings::css;
use crate::settings::field::leave_field;
use crate::settings::unsaved::{Edits, leave, use_unsaved};
use dioxus::prelude::*;
use mail_core::client::identity::Typed;
use mail_domain::AccountId;
use mail_domain::{Identity, IdentityId, IsDefault};
use mail_ui_kit::common::Problem;
use mail_ui_kit::host::Host;
use mail_ui_kit::press::on_primary;
use mail_ui_model::copy;
use ui_components::components::content::label::Label;
use ui_components::components::fields::field_row::FieldRow;
use ui_components::components::lists::row::size::RowSize;
use ui_components::components::overlays::alert_model::{AlertButton, AlertRole, AlertStyle};
use ui_components::prelude::*;
use ui_components::root::common::Common;

/// The key of the Add Alias… row, which no identity's id can be.
const ADD: &str = " add-alias";

/// The element id of the row that opens `alias`'s fields.
pub fn alias_row_id(alias: IdentityId) -> String {
    format!("account-alias-{alias}")
}

/// The element id of the Add Alias… row.
pub const ADD_ALIAS_ROW: &str = "account-add-alias";

/// The alias whose fields are open: one being added (`id` none) or one being changed, as typed
/// so far, and what refused the last Save.
#[derive(Debug, Clone, PartialEq)]
struct Editing {
    id: Option<IdentityId>,
    typed: Typed,
    /// What the fields opened holding.
    opened: Typed,
    refused: Option<String>,
}

/// The account's identities, its own first; why not, when the client cannot say. Without a client
/// to ask there are none.
async fn identities(account: &AccountId) -> Result<Vec<Identity>, String> {
    match mail_ui_kit::live::try_client() {
        Some(client) => client
            .identities()
            .of_account(account.clone())
            .await
            .map_err(mail_ui_kit::remedy::told),
        None => Ok(Vec::new()),
    }
}

/// Keep `typed` as the name of `account`'s own address, when it differs from what is kept. The
/// revision moves only once it is kept; a client that refuses is said in `failed`.
fn keep_name(account: &AccountId, typed: &str, mut failed: Signal<Option<(&'static str, String)>>) {
    let Some(client) = mail_ui_kit::live::try_client() else {
        return;
    };
    let (account, typed) = (account.clone(), typed.to_owned());
    spawn(async move {
        let kept = match identities(&account).await {
            Ok(all) => all
                .into_iter()
                .find(|one| one.default == IsDefault::Default)
                .and_then(|own| own.from.name),
            Err(why) => {
                failed.set(Some((copy::titles::NOT_READ, why)));
                return;
            }
        };
        if kept.as_deref().unwrap_or("") == typed.trim() {
            return;
        }
        match client.identities().set_name(account, &typed).await {
            Ok(_) => {
                failed.set(None);
            }
            Err(why) => failed.set(Some((
                copy::titles::NOT_SAVED,
                mail_ui_kit::remedy::told(why),
            ))),
        }
    });
}

/// Save the alias being edited: added or changed, then the fields close; refused, they stay
/// with the reason under them.
fn save(account: &AccountId, mut editing: Signal<Option<Editing>>) {
    let Some(client) = mail_ui_kit::live::try_client() else {
        return;
    };
    let Some(open) = editing.peek().clone() else {
        return;
    };
    let account = account.clone();
    spawn(async move {
        let kept = match open.id {
            Some(id) => client.identities().edit(id, &open.typed).await.map(|_| ()),
            None => client
                .identities()
                .add_alias(account, &open.typed)
                .await
                .map(|_| ()),
        };
        match kept {
            Ok(()) => {
                editing.set(None);
            }
            Err(why) => {
                if let Some(open) = editing.write().as_mut() {
                    open.refused = Some(mail_ui_kit::remedy::told(why));
                }
            }
        }
    });
}

/// Take the alias off its account, and close its fields.
fn remove(id: IdentityId, mut editing: Signal<Option<Editing>>) {
    let Some(client) = mail_ui_kit::live::try_client() else {
        return;
    };
    spawn(async move {
        match client.identities().remove_alias(id).await {
            Ok(()) => {
                editing.set(None);
            }
            Err(why) => {
                if let Some(open) = editing.write().as_mut() {
                    open.refused = Some(mail_ui_kit::remedy::told(why));
                }
            }
        }
    });
}

/// One of an alias's fields: `label`, holding `value`, writing what is typed through `write`,
/// and Return saving. It takes the keyboard as `focus` says.
fn field(
    account: AccountId,
    label: &'static str,
    placeholder: &'static str,
    value: String,
    editing: Signal<Option<Editing>>,
    write: fn(&mut Typed, String),
    focus: FieldFocus,
) -> Element {
    let mut editing = editing;
    rsx! {
        FieldRow { label,
            TextField {
                label,
                value,
                placeholder,
                focus,
                onkey: leave_field,
                oninput: move |typed: String| {
                    if let Some(open) = editing.write().as_mut() {
                        write(&mut open.typed, typed);
                        open.refused = None;
                    }
                },
                onsubmit: move |_| save(&account, editing),
            }
        }
    }
}

/// The group: Full name, then the aliases and Add Alias…, then the open alias's fields.
#[component]
pub fn SendsAs(account: AccountId) -> Element {
    // Read again when an identity is added, changed or removed.
    let read = use_resource({
        let account = account.clone();
        move || {
            let _ = mail_ui_kit::live::moved_for(mail_core::client::Watch::ACCOUNTS);
            let account = account.clone();
            async move { identities(&account).await }
        }
    });
    let editing = use_signal(|| None::<Editing>);
    use_unsaved(move || match &*editing.peek() {
        Some(open) if open.typed != open.opened => Edits::Unsaved,
        Some(_) | None => Edits::Kept,
    });
    let mut failed = use_signal(|| None::<(&'static str, String)>);
    // An unreadable list is said, once, and drawn as an account with no name and no aliases; the
    // page's other groups are still worth showing.
    let mut unread_seen = use_signal(|| false);
    let (all, unread) = match read.read().clone() {
        Some(Ok(all)) => (all, None),
        Some(Err(why)) => (Vec::new(), Some(why)),
        None => (Vec::new(), None),
    };
    let own = all.iter().find(|one| one.default == IsDefault::Default);
    let kept_name = own
        .and_then(|own| own.from.name.clone())
        // No name is an empty field.
        .unwrap_or_default();
    let mut name = use_signal(|| kept_name.clone());
    // Another window, or Save, moved the kept name on: the field follows it.
    use_effect(use_reactive!(|kept_name| name.set(kept_name)));
    let aliases: Vec<Identity> = all
        .iter()
        .filter(|one| one.default == IsDefault::Alternate)
        .cloned()
        .collect();
    let open = editing();
    let mut items: Vec<ListItem<String>> = aliases
        .iter()
        .map(|alias| {
            let shown = alias.from.email.to_string();
            let detail = alias.from.display_name().map(TextLine::from);
            let opened = Editing {
                id: Some(alias.id),
                typed: Typed::of(alias),
                opened: Typed::of(alias),
                refused: None,
            };
            let on = open.as_ref().is_some_and(|open| open.id == Some(alias.id));
            ListItem::row(
                alias.id.to_string(),
                shown.clone(),
                rsx! {
                    Row {
                        title: shown.clone(),
                        detail,
                        size: RowSize::Settings,
                        accessory: if on { Accessory::Check(Check::On) } else { Accessory::Chevron },
                        onclick: Some(EventHandler::new(move |_| open_fields(editing, opened.clone()))),
                        common: Common {
                            id: Some(alias_row_id(alias.id)),
                            aria_label: Some(copy::aria::details_for(&shown)),
                            ..Common::default()
                        },
                    }
                },
            )
        })
        .collect();
    items.push(ListItem::row(
        ADD.to_owned(),
        copy::controls::ADD_ALIAS.to_owned(),
        rsx! {
            Row {
                leading: mail_ui_kit::common::add_mark(),
                title: copy::controls::ADD_ALIAS,
                size: RowSize::Settings,
                onclick: Some(EventHandler::new(move |_| open_fields(editing, Editing {
                    id: None,
                    typed: Typed::default(),
                    opened: Typed::default(),
                    refused: None,
                }))),
                common: Common {
                    id: Some(ADD_ALIAS_ROW.to_owned()),
                    aria_label: Some(copy::controls::ADD_ALIAS.to_owned()),
                    ..Common::default()
                },
            }
        },
    ));
    let for_name = account.clone();
    let for_submit = account.clone();
    rsx! {
        FormSection { title: Some(copy::headers::SENDING_AS.to_owned()),
            FieldRow { label: copy::fields::FULL_NAME,
                TextField {
                    label: copy::fields::FULL_NAME,
                    value: name(),
                    placeholder: copy::fields::FULL_NAME_EXAMPLE,
                    onkey: leave_field,
                    oninput: move |typed: String| name.set(typed),
                    onblur: move |()| keep_name(&for_name, &name.peek(), failed),
                    onsubmit: move |_| keep_name(&for_submit, &name.peek(), failed),
                }
            }
            mail_ui_kit::key_list::KeyList {
                label: copy::aria::ALIASES,
                items,
                onpick: move |key: String| {
                    // Add Alias…'s key names no alias, and opens empty fields.
                    let alias = aliases.iter().find(|alias| alias.id.to_string() == key);
                    let typed = alias.map(Typed::of).unwrap_or_default(); // a new alias
                    let id = alias.map(|alias| alias.id);
                    let opened = typed.clone();
                    open_fields(editing, Editing { id, typed, opened, refused: None });
                },
            }
        }
        if let Some(why) = unread.filter(|_| !unread_seen()) {
            Problem { title: copy::titles::NOT_READ, why, onclose: move |()| unread_seen.set(true) }
        }
        if let Some((title, why)) = failed() {
            Problem { title, why, onclose: move |()| failed.set(None) }
        }
        // One keyed to what it edits, so another alias's fields take the keyboard afresh.
        for open in open {
            AliasFields { key: "{open.id:?}", account: account.clone(), open: open.clone(), editing }
        }
    }
}

/// Show `open`'s fields, over any already open: with something typed in those, ask first.
fn open_fields(editing: Signal<Option<Editing>>, open: Editing) {
    leave(move || {
        let mut editing = editing;
        editing.set(Some(open.clone()));
    });
}

/// The id of the open alias's buttons, the last of its fields to scroll into view.
const ACTIONS: &str = "account-alias-actions";

/// The open alias's fields and its buttons.
#[component]
fn AliasFields(account: AccountId, open: Editing, editing: Signal<Option<Editing>>) -> Element {
    let mut editing = editing;
    let mut removing = use_signal(|| false);
    let address = open.opened.email.clone();
    use_effect(|| Host::scroll_into_view("#account-alias-actions"));
    rsx! {
        FormSection { title: Some(copy::headers::ALIAS.to_owned()),
            {field(account.clone(), copy::fields::NAME, copy::fields::FULL_NAME_EXAMPLE, open.typed.name.clone(), editing, |typed, text| typed.name = text, FieldFocus::OnMount)}
            {field(account.clone(), copy::fields::EMAIL, copy::fields::ALIAS_EXAMPLE, open.typed.email.clone(), editing, |typed, text| typed.email = text, FieldFocus::Manual)}
            {field(account.clone(), copy::fields::REPLY_TO, copy::fields::REPLY_TO_EXAMPLE, open.typed.reply_to.clone(), editing, |typed, text| typed.reply_to = text, FieldFocus::Manual)}
            if let Some(why) = open.refused.clone() {
                FieldRow { label: copy::fields::STATUS,
                    Label { text: why }
                }
            }
        }
        div { id: ACTIONS, class: css::alias_actions,
            Button {
                label: copy::controls::SAVE,
                common: Common { aria_label: Some(copy::controls::SAVE.to_owned()), ..Common::default() },
                onclick: on_primary({
                    let account = account.clone();
                    move || save(&account, editing)
                }),
            }
            if open.id.is_some() {
                Button {
                    label: copy::controls::REMOVE_ALIAS,
                    destructive: true,
                    common: Common { aria_label: Some(copy::controls::REMOVE_ALIAS.to_owned()), ..Common::default() },
                    onclick: on_primary(move || removing.set(true)),
                }
            }
            Button {
                label: copy::controls::CANCEL,
                common: Common { aria_label: Some(copy::controls::CANCEL.to_owned()), ..Common::default() },
                onclick: on_primary(move || editing.set(None)),
            }
        }
        if let Some(id) = open.id.filter(|_| removing()) {
            Alert {
                title: copy::confirm::remove_alias(&address),
                message: Some(TextLine::from(copy::confirm::REMOVE_ALIAS_LOSES)),
                style: AlertStyle::Critical,
                buttons: vec![
                    AlertButton::new(copy::controls::REMOVE, AlertRole::Destructive, EventHandler::new(move |()| {
                        removing.set(false);
                        remove(id, editing);
                    })),
                    AlertButton::new(
                        copy::controls::CANCEL,
                        AlertRole::Cancel,
                        EventHandler::new(move |()| removing.set(false)),
                    ),
                ],
            }
        }
    }
}
