//! Spaces: a pane of two levels, as Accounts is. Its root lists each Space by its colour and its
//! name, with how many accounts it shows, a chevron row that pushes the Space's own page; then
//! New Space, in a list of its own, which pushes a page of the same fields for a Space that is not
//! there yet: nothing is added until its Create Space, with a name, and going back drops it. A
//! Space's row leads with its grip: dragged up or down by it, the Space takes its new place in the
//! order, which is the sidebar's and ⌘1 to ⌘9's. A Space's page is what the Space's menu holds (Appearance, Accounts ▸), and where its
//! Edit Space… opens: its name, its colour (the UI kit's presets, and Custom, whose popover holds the
//! colour field), its theme, the accounts it shows, and, last and alone, Delete Space…, which asks
//! first and is there only while another Space is.
//!
//! The Space's menu, a right click on the Space's name, stays the quick way in; this is where
//! the same things are found. A Space needs a name: an emptied name field is its error and is
//! not kept, and leaving the field puts the name back. The window edits the Spaces through its
//! own the UI kit handle ([`super::root`]): a pick is written at once (`frame::keep`) and the other windows read the
//! file again. A name is changed as it is typed and written when the field is left, on Return,
//! or when the page is left. A colour is shown as it is dragged and written when Custom's popover
//! closes, or at once for a preset.

use crate::settings::css;
use crate::settings::field::leave_field;
use crate::settings::unsaved::{Edits, leave, use_unsaved};
use dioxus::prelude::*;
use mail_domain::AccountId;
use mail_ui_kit::account_face::{colour_of, initial};
use mail_ui_kit::common::hex_colour;
use mail_ui_kit::data::account_names as accounts;
use mail_ui_kit::key_list::KeyList;
use mail_ui_kit::space::toggled;
use mail_ui_kit::space::{Handle, Mail, Space, SpaceId};
use mail_ui_kit::spaces::colour::PresetSwatches;
use mail_ui_kit::view::{Shell, SpacesPage};
use mail_ui_model::copy;
use ui_components::components::content::avatar::{AvatarFace, AvatarShape, AvatarSize, AvatarTone};
use ui_components::components::controls::choice::Choice;
use ui_components::components::controls::segmented::{SegmentedControl, Tracking};
use ui_components::components::fields::field_row::FieldRow;
use ui_components::components::fields::text_field_model::{Invalid, Validity};
use ui_components::components::forms::icon_tile::TileFace;
use ui_components::components::lists::row::size::RowSize;
use ui_components::components::overlays::alert_model::{AlertButton, AlertRole, AlertStyle};
use ui_components::focus::request::use_focus_request;
use ui_components::motion::detail::stamp::EventStamp;
use ui_components::prelude::*;
use ui_components::root::common::Common;
use ui_components::style::appearance::theme::Theme;
use ui_components::style::scope::use_scope;
use ui_components::style::space::dot_paint::DotPaint;
use ui_components::style::space::look::SpaceLook;
use ui_components::style::space::palette::derive;

/// The key of the New Space row, which no Space's id can be.
const NEW: &str = " new";

/// The element id of the New Space row, where the keyboard goes back to from a new Space's page.
const NEW_ROW: &str = "spaces-pane-new";

/// The stack's element id: its back buttons are `spaces-pane-back-root` and `-detail`.
const STACK: &str = "spaces-pane";

/// The element id of the row that pushes `space`, where the keyboard goes back to.
fn row_id(space: SpaceId) -> String {
    format!("spaces-pane-open-{}", space.0)
}

/// Whether the name field has been emptied: a Space needs a name, so an empty one is the
/// field's error and is never kept; leaving the field puts the name back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Named {
    Named,
    Emptied,
}

/// Whether a Space's page is asking before the Space is deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Deleting {
    Showing,
    Asking,
}

/// The pane: the list at its root, a Space's page over it.
#[component]
pub fn Spaces(shell: Signal<Shell>, handle: Handle) -> Element {
    let path = shell.read().spaces_pane.clone();
    let title = use_callback(move |page: SpacesPage| match page {
        SpacesPage::List => copy::titles::SPACES.to_owned(),
        SpacesPage::Space(space) => handle
            .spaces()
            .read()
            .get(space)
            .map(|one| one.name.clone())
            .unwrap_or_default(),
        SpacesPage::New => copy::titles::NEW_SPACE.to_owned(),
    });
    let page = use_callback(move |page: SpacesPage| match page {
        SpacesPage::List => rsx! { SpaceList { shell, handle } },
        SpacesPage::Space(space) => rsx! { SpacePage { shell, handle, space } },
        SpacesPage::New => rsx! { NewSpacePage { shell, handle } },
    });
    let opener = use_callback(|page: SpacesPage| match page {
        SpacesPage::List => None,
        SpacesPage::Space(space) => Some(row_id(space)),
        SpacesPage::New => Some(NEW_ROW.to_owned()),
    });
    rsx! {
        PaneStack::<SpacesPage> {
            path,
            title,
            page,
            opener: Some(opener),
            on_back: move |()| back(shell, handle),
            common: Common { id: Some(STACK.to_owned()), ..Common::default() },
        }
    }
}

/// The root: every Space, then New Space.
#[component]
fn SpaceList(shell: Signal<Shell>, handle: Handle) -> Element {
    let scheme = use_scope().scheme;
    let held = handle.spaces();
    let spaces = held.read();
    // A Space alone has nowhere to be dragged.
    let several = spaces.count() > 1;
    let mut items: Vec<ListItem<String>> = Vec::new();
    for space in spaces.list() {
        let id = space.id;
        let paint = DotPaint::gradient(&derive(&space.look.dots, scheme).picked);
        let name = space.name.clone();
        items.push(ListItem::row(
            row_id(id),
            name.clone(),
            rsx! {
                Row {
                    leading: RowLeading::Element(rsx! {
                        span {
                            class: css::space_swatch,
                            "data-stops": paint.count(),
                            style: paint.style_attr(),
                        }
                    }),
                    title: name.clone(),
                    detail: Some(TextLine::from(copy::status::accounts_shown(space.payload.accounts.len()))),
                    accessory: Accessory::Chevron,
                    size: RowSize::Settings,
                    onclick: move |_| push(shell, id),
                    common: Common {
                        id: Some(row_id(id)),
                        aria_label: Some(copy::aria::details_for(&name)),
                        ..Common::default()
                    },
                }
            },
        ));
    }
    let new = vec![ListItem::row(
        NEW.to_owned(),
        copy::controls::NEW_SPACE_ROW.to_owned(),
        rsx! {
            Row {
                leading: mail_ui_kit::common::add_mark(),
                title: copy::controls::NEW_SPACE_ROW,
                size: RowSize::Settings,
                onclick: move |_| new_space(shell),
                common: Common {
                    id: Some(NEW_ROW.to_owned()),
                    aria_label: Some(copy::controls::NEW_SPACE_ROW.to_owned()),
                    ..Common::default()
                },
            }
        },
    )];
    let ids: Vec<SpaceId> = spaces.list().iter().map(|space| space.id).collect();
    let listed = ids.clone();
    let open_keyed = move |key: String| {
        if let Some(id) = listed.iter().find(|id| row_id(**id) == key) {
            push(shell, *id);
        }
    };
    rsx! {
        Form {
            FormSection {
                KeyList {
                    label: copy::titles::SPACES,
                    items,
                    onpick: open_keyed,
                    onreorder: several.then(|| EventHandler::new(move |keys: Vec<String>| reorder(handle, &ids, &keys))),
                }
            }
            FormSection {
                KeyList { label: copy::aria::ADD_A_SPACE, items: new, onpick: move |_| new_space(shell) }
            }
        }
    }
}

/// Push the New Space page over the list.
fn new_space(mut shell: Signal<Shell>) {
    shell.write().spaces_pane = PanePath::new(SpacesPage::List).pushed(SpacesPage::New);
}

/// A Space's page: its name, colour and theme, the accounts it shows, and Delete Space….
#[component]
fn SpacePage(shell: Signal<Shell>, handle: Handle, space: SpaceId) -> Element {
    let accounts_now = mail_ui_kit::data::use_account_rows();
    let mut deleting = use_signal(|| Deleting::Showing);
    let mut named = use_signal(|| Named::Named);
    let held = handle.spaces();
    let spaces = held.read();
    let Some(one) = spaces.get(space) else {
        // Deleted from elsewhere while the page was shown.
        return rsx! {};
    };
    let name = one.name.clone();
    let look = one.look.clone();
    let shown = one.payload.accounts.clone();
    let several = spaces.count() > 1;
    let rows: Vec<Element> = accounts(&accounts_now.read())
        .into_iter()
        .map(|(account, label)| {
            let on = shown.contains(&account);
            let toggle = EventHandler::new({
                let account = account.clone();
                move |()| {
                    let account = account.clone();
                    handle.apply(space, |one| {
                        one.payload.accounts = toggled(&one.payload.accounts, account);
                    });
                }
            });
            account_row(&account, label, on, toggle)
        })
        .collect();
    let theme = look.theme;
    rsx! {
        Form {
            FormSection {
                FieldRow { label: copy::fields::NAME,
                    TextField {
                        label: copy::fields::SPACE_NAME,
                        value: if named() == Named::Emptied { String::new() } else { name.clone() },
                        placeholder: copy::fields::SPACE_NAME,
                        validity: name_validity(named()),
                        onkey: leave_field,
                        oninput: move |typed: String| {
                            if typed.trim().is_empty() {
                                named.set(Named::Emptied);
                            } else {
                                named.set(Named::Named);
                                handle.change(space, |one| one.name = typed);
                            }
                        },
                        onblur: move |()| {
                            named.set(Named::Named);
                            handle.commit();
                        },
                        onsubmit: move |_| {
                            if named() == Named::Named {
                                handle.commit();
                            }
                        },
                    }
                }
                FieldRow { label: copy::fields::COLOUR,
                    PresetSwatches {
                        look: look.clone(),
                        onchange: move |look: SpaceLook| handle.change(space, |one| one.look = look),
                        oncommit: move |()| handle.commit(),
                        common: Common { aria_label: Some(copy::fields::COLOUR.to_owned()), ..Common::default() },
                    }
                }
                FieldRow { label: copy::fields::APPEARANCE,
                    SegmentedControl::<Theme> {
                        label: copy::fields::APPEARANCE,
                        choices: Choice::pairs(Theme::ALL.iter().copied().map(|theme| (theme, theme.label().to_string())).collect::<Vec<_>>()),
                        tracking: Tracking::SelectOne(theme),
                        onchange: move |theme: Theme| handle.apply(space, |one| one.look.theme = theme),
                    }
                }
            }
            if !rows.is_empty() {
                FormSection { title: Some(copy::titles::ACCOUNTS.to_owned()),
                    for row in rows {
                        {row}
                    }
                }
            }
            // Deleting is the page's last part, alone and outside any group, as Remove Account…
            // is: it cannot be undone, so it asks first. The last Space cannot go.
            if several {
                div { class: css::acct_actions,
                    Button {
                        label: copy::controls::DELETE_SPACE,
                        destructive: true,
                        common: Common { aria_label: Some(copy::confirm::delete_space(&name)), ..Common::default() },
                        onclick: mail_ui_kit::press::on_primary(move || deleting.set(Deleting::Asking)),
                    }
                }
            }
        }
        if deleting() == Deleting::Asking {
            Alert {
                title: copy::confirm::delete_space(&name),
                message: Some(TextLine::from(copy::confirm::DELETE_SPACE_KEEPS)),
                style: AlertStyle::Critical,
                buttons: vec![
                    AlertButton::new(copy::controls::DELETE, AlertRole::Destructive, EventHandler::new(move |()| {
                        deleting.set(Deleting::Showing);
                        delete(shell, handle, space);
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

/// A new Space's page, before there is one: the name, colour, theme and accounts a Space's page
/// has, drafted here, then Create Space, which adds it once it has a name. Back drops it,
/// asking first when something was changed.
#[component]
fn NewSpacePage(shell: Signal<Shell>, handle: Handle) -> Element {
    let accounts_now = mail_ui_kit::data::use_account_rows();
    // The Space as the page first drafted it, then as Create Space added it: what leaving would
    // lose is what differs from it.
    let kept = use_signal(|| drafted(&handle.spaces().peek()));
    let mut draft = use_signal(|| kept.peek().clone());
    use_unsaved(move || match *draft.peek() == *kept.peek() {
        true => Edits::Kept,
        false => Edits::Unsaved,
    });
    let request = use_focus_request().with_select_all();
    let Some(made) = draft() else {
        return rsx! {};
    };
    let named = if made.name.trim().is_empty() {
        Named::Emptied
    } else {
        Named::Named
    };
    let shown = made.payload.accounts.clone();
    let rows: Vec<Element> = accounts(&accounts_now.read())
        .into_iter()
        .map(|(account, label)| {
            let on = shown.contains(&account);
            let toggle = EventHandler::new({
                let account = account.clone();
                move |()| {
                    if let Some(made) = draft.write().as_mut() {
                        made.payload.accounts = toggled(&made.payload.accounts, account.clone());
                    }
                }
            });
            account_row(&account, label, on, toggle)
        })
        .collect();
    let theme = made.look.theme;
    rsx! {
        Form {
            FormSection {
                FieldRow { label: copy::fields::NAME,
                    TextField {
                        label: copy::fields::SPACE_NAME,
                        value: made.name.clone(),
                        placeholder: copy::fields::SPACE_NAME,
                        validity: name_validity(named),
                        focus: FieldFocus::Controlled(request),
                        onkey: leave_field,
                        oninput: move |typed: String| {
                            if let Some(made) = draft.write().as_mut() {
                                made.name = typed;
                            }
                        },
                        onsubmit: move |_| create(shell, handle, draft.peek().clone(), kept),
                    }
                }
                FieldRow { label: copy::fields::COLOUR,
                    PresetSwatches {
                        look: made.look.clone(),
                        onchange: move |look: SpaceLook| {
                            if let Some(made) = draft.write().as_mut() {
                                made.look = look;
                            }
                        },
                        oncommit: move |()| {},
                        common: Common { aria_label: Some(copy::fields::COLOUR.to_owned()), ..Common::default() },
                    }
                }
                FieldRow { label: copy::fields::APPEARANCE,
                    SegmentedControl::<Theme> {
                        label: copy::fields::APPEARANCE,
                        choices: Choice::pairs(Theme::ALL.iter().copied().map(|theme| (theme, theme.label().to_string())).collect::<Vec<_>>()),
                        tracking: Tracking::SelectOne(theme),
                        onchange: move |theme: Theme| {
                            if let Some(made) = draft.write().as_mut() {
                                made.look.theme = theme;
                            }
                        },
                    }
                }
            }
            if !rows.is_empty() {
                FormSection { title: Some(copy::titles::ACCOUNTS.to_owned()),
                    for row in rows {
                        {row}
                    }
                }
            }
            div { class: css::acct_actions,
                Button {
                    label: copy::controls::CREATE_SPACE,
                    availability: if named == Named::Named { Availability::Enabled } else { Availability::Disabled },
                    onclick: mail_ui_kit::press::on_primary(move || create(shell, handle, draft.peek().clone(), kept)),
                    common: Common { aria_label: Some(copy::controls::CREATE_SPACE.to_owned()), ..Common::default() },
                }
            }
        }
    }
}

/// The Space New Space would add now, "Space N" and tinted from the next preset as the kit
/// makes one, over no account; in no list yet.
fn drafted(spaces: &mail_ui_kit::space::Spaces) -> Option<Space> {
    let mut probe = spaces.clone();
    let id = probe.add(Mail::default());
    probe.get(id).cloned()
}

/// Add `draft` as it was drafted, when it has a name, turn the windows to it and go back to the
/// list, which shows it.
fn create(
    mut shell: Signal<Shell>,
    handle: Handle,
    draft: Option<Space>,
    mut kept: Signal<Option<Space>>,
) {
    let Some(draft) = draft.filter(|made| !made.name.trim().is_empty()) else {
        return;
    };
    kept.set(Some(draft.clone()));
    let id = handle.add(draft.payload);
    handle.apply(id, |one| {
        one.name = draft.name;
        one.look = draft.look;
    });
    shell.write().spaces_pane = PanePath::new(SpacesPage::List);
}

/// The name field's error while it is empty.
fn name_validity(named: Named) -> Validity {
    match named {
        Named::Named => Validity::Valid,
        Named::Emptied => Validity::Invalid(Invalid {
            message: copy::errors::SPACE_NEEDS_A_NAME.into(),
            stamp: EventStamp(0),
        }),
    }
}

/// An account's face as its tile has it, small enough for a row.
fn face_of(name: &str) -> AvatarFace {
    AvatarFace {
        initial: initial(name),
        size: AvatarSize::Size22,
        tone: AvatarTone::Account(hex_colour(&colour_of(name))),
        shape: AvatarShape::Round,
    }
}

/// One account's row on a Space's page: a switch for whether the Space shows it, which
/// `on_toggle` hears.
fn account_row(
    account: &AccountId,
    label: String,
    on: bool,
    on_toggle: EventHandler<()>,
) -> Element {
    let value = if on { Check::On } else { Check::Off };
    rsx! {
        FieldRow {
            key: "{account}",
            label: TextLine::from(label.clone()),
            leading: TileFace::Avatar(face_of(&label)),
            Toggle {
                label,
                value,
                onchange: move |_| on_toggle.call(()),
            }
        }
    }
}

/// Put the Spaces in the order `keys` (their rows' ids) were dropped in, and write it. `ids` are
/// the Spaces the list was drawn with; a key that names none of them is passed over.
fn reorder(handle: Handle, ids: &[SpaceId], keys: &[String]) {
    let order = keys
        .iter()
        .filter_map(|key| ids.iter().copied().find(|id| row_id(*id) == *key));
    let mut spaces = handle.spaces();
    {
        let mut spaces = spaces.write();
        for (index, id) in order.enumerate() {
            spaces.move_to(id, index);
        }
    }
    handle.commit();
}

/// Push `space`'s page over the list.
pub fn push(mut shell: Signal<Shell>, space: SpaceId) {
    shell.write().spaces_pane = PanePath::new(SpacesPage::List).pushed(SpacesPage::Space(space));
}

/// Back one page, as the back button, Escape and ⌘[ ask: a name being typed is written first,
/// and a new Space with changes not created asks first.
pub fn back(shell: Signal<Shell>, handle: Handle) {
    handle.commit();
    leave(move || {
        let mut shell = shell;
        let popped = shell.peek().spaces_pane.popped();
        shell.write().spaces_pane = popped;
    });
}

/// Delete `space` and go back to the list. The first window forgets the Space's Today when it
/// reads the Spaces again (`app`).
fn delete(mut shell: Signal<Shell>, handle: Handle, space: SpaceId) {
    if handle.delete(space).is_ok() {
        shell.write().spaces_pane = PanePath::new(SpacesPage::List);
    }
}
