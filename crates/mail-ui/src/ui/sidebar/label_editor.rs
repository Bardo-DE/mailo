//! A label's editor: its right-click menu in the sidebar offers Edit Label…, and this popover hangs from the
//! row. It holds the label's colour, none or one of the seven a flag can be, as the UI kit's row of
//! swatches; a pick is kept at once, and Escape or a click outside closes it.
//!
//! The colour is this computer's: no server keeps a label's colour where mailo can write it.

use crate::ui::style::css;
use mail_core::client::Client;
use mail_core::client::label::{Carried, Refusal};

use dioxus::prelude::*;
use mail_domain::{Hue, Label, LabelId};
use ui_components::base::geometry::placement::{Align, Side};
use ui_components::components::content::label::{LabelRole, LabelStyle};
use ui_components::components::controls::radio_group::Arrangement;
use ui_components::components::overlays::alert_model::{AlertButton, AlertRole, AlertStyle};
use ui_components::focus::request::use_focus_request;
use ui_components::host::measure::MountedRef;
use ui_components::prelude::*;

use mail_ui_kit::menu::{MenuKey, anchor_at, menu_key};
use mail_ui_kit::motion::{Follow, tell};
use mail_ui_kit::space::{Handle, Pinned, SpaceId};
use mail_ui_model::copy;

/// The label `id`, on whichever account holds it.
pub(super) async fn label_of(client: &Client, id: LabelId) -> Option<Label> {
    // No accounts read is no label to edit; the row stays as it is.
    let accounts = client.stored().list_accounts().await.unwrap_or_default();
    for account in accounts {
        // An account whose labels cannot be read has none to edit.
        let Ok(labels) = client.stored().labels(account.id).await else {
            continue;
        };
        if let Some(found) = labels.into_iter().find(|label| label.id == id) {
            return Some(found);
        }
    }
    None
}

/// The editor's swatches: none, then the seven in Apple Mail's order.
pub(super) fn choices() -> Vec<Choice<Option<Hue>>> {
    std::iter::once(Choice::new(None, copy::menus::NO_COLOUR).with_swatch("--fill"))
        .chain(Hue::ALL.into_iter().map(|hue| {
            Choice::new(Some(hue), copy::menus::hue(hue)).with_swatch(format!("--tag-{hue}"))
        }))
        .collect()
}

/// Keep `hue` as `label`'s colour, saying only a failure. Written off the frame: the store's
/// writer may be held by a sync.
fn keep(label: &Label, hue: Option<Hue>) {
    let client = mail_ui_kit::live::client();
    let id = label.id;
    spawn(async move {
        let done = client.stored().set_label_colour(id, hue).await;
        if let Err(why) = done {
            tell(why.to_string(), Follow::Nothing);
        }
    });
}

/// The editor for `label`, hung from `anchor`. `on_change` hears each colour kept.
#[component]
pub(super) fn LabelEditor(
    label: Label,
    anchor: Option<MountedRef>,
    on_change: EventHandler<Option<Hue>>,
    on_close: EventHandler<()>,
) -> Element {
    let picked = label.color;
    let name = label.name.clone();
    // The menu it is opened from has gone, and the row it hangs from never had the keyboard: the
    // colour picked now takes it, so the arrows move and Escape closes.
    use_hook(|| {
        mail_ui_kit::host::Host::focus_next_frame(
            "[data-label-editor] [role=\"radio\"][tabindex=\"0\"]",
        );
    });
    rsx! {
        Popover {
            anchor: anchor_at(anchor),
            placement: Placement::new(Side::Bottom, Align::Start),
            gap: Px(4.0),
            arrow: false,
            onclose: move |()| on_close.call(()),
            div { class: css::label_editor, "data-label-editor": "",
                Label { text: name, role: LabelRole::Secondary, style: LabelStyle::Footnote }
                RadioGroup::<Option<Hue>> {
                    label: copy::fields::COLOUR.to_owned(),
                    choices: choices(),
                    value: picked,
                    arrangement: Arrangement::Swatches,
                    onchange: move |hue: Option<Hue>| {
                        keep(&label, hue);
                        on_change.call(hue);
                    },
                }
            }
        }
    }
}

/// A refusal to rename or delete the label `name`, in the window's words.
pub(super) fn refused(why: &Refusal, name: &str) -> String {
    match why {
        Refusal::Unknown => copy::errors::LABEL_GONE.to_owned(),
        Refusal::Blank => copy::errors::TYPE_A_NAME.to_owned(),
        Refusal::Taken(other) => copy::errors::label_exists(other),
        Refusal::IsFolder(_) => copy::errors::label_is_folder(name),
        Refusal::Folder(why) => super::folder_act::refused(why),
        Refusal::Store(why) => copy::errors::nothing_changed(&why.to_string()),
    }
}

/// Call `label` `to`, then have the Favourites that search for it by name follow.
///
/// The task is the window's: the rows are drawn again, in a new order, as soon as the name is
/// kept.
fn rename(label: Label, to: String, spaces: Option<Handle>) {
    let client = mail_ui_kit::live::client();
    let motion = mail_ui_kit::motion::motion();
    dioxus::core::spawn_forever(async move {
        let to = to.trim().to_owned();
        let done = client
            .label()
            .rename(label.id, to.clone(), jiff::Timestamp::now())
            .await;
        if let Err(why) = done {
            mail_ui_kit::motion::tell_through(motion, refused(&why, &label.name));
            return;
        }
        // A `label:` term means every label of that name: while another account still has one,
        // the search stays as it is.
        if let Some(spaces) = spaces
            && !named(&client, &label.name).await
        {
            follow(spaces, &label.name, &to);
        }
    });
}

/// Whether any account has a label called `name`.
async fn named(client: &Client, name: &str) -> bool {
    // Accounts that cannot be read are taken to have one, which leaves the searches alone.
    let Ok(accounts) = client.stored().list_accounts().await else {
        return true;
    };
    for account in accounts {
        match client.stored().labels(account.id).await {
            Ok(labels) => {
                if labels
                    .iter()
                    .any(|label| label.name.to_lowercase() == name.to_lowercase())
                {
                    return true;
                }
            }
            Err(_) => return true,
        }
    }
    false
}

/// Rewrite the searches every Space keeps that name the label `from`.
fn follow(spaces: Handle, from: &str, to: &str) {
    let ids: Vec<SpaceId> = spaces
        .spaces()
        .peek()
        .list()
        .iter()
        .map(|space| space.id)
        .collect();
    for id in ids {
        spaces.change(id, |space| {
            for pin in &mut space.payload.pins {
                if let Pinned::Search { query, .. } = pin
                    && let Some(renamed) = mail_logic::follow::query_relabelled(query, from, to)
                {
                    *query = renamed;
                }
            }
        });
    }
    spaces.commit();
}

/// Rename…: the label's name, in a field hung from its row. Return keeps it; Escape or a click
/// outside leaves it.
#[component]
pub(super) fn LabelRename(
    label: Label,
    anchor: Option<MountedRef>,
    on_close: EventHandler<()>,
) -> Element {
    let spaces = try_use_context::<Handle>();
    let mut typed = use_signal(|| label.name.clone());
    let focus = FieldFocus::Controlled(use_focus_request().with_select_all());
    rsx! {
        Popover {
            anchor: anchor_at(anchor),
            placement: Placement::new(Side::Bottom, Align::Start),
            gap: Px(4.0),
            arrow: false,
            onclose: move |()| on_close.call(()),
            div {
                class: css::label_editor,
                "data-label-rename": "",
                onkeydown: move |event: KeyboardEvent| match menu_key(&event.key().to_string()) {
                    // Return that takes an input method's candidate keeps nothing yet.
                    _ if event.is_composing() => {}
                    Some(MenuKey::Enter) => {
                        event.prevent_default();
                        rename(label.clone(), typed.peek().clone(), spaces);
                        on_close.call(());
                    }
                    Some(MenuKey::Escape) => {
                        event.stop_propagation();
                        on_close.call(());
                    }
                    _ => {}
                },
                TextField {
                    label: copy::fields::NAME.to_owned(),
                    placeholder: copy::fields::NAME.to_owned(),
                    value: typed(),
                    focus,
                    oninput: move |value: String| typed.set(value),
                }
            }
        }
    }
}

/// Delete Label…'s question: only its destructive button deletes, and no mail with it.
#[component]
pub(super) fn LabelDelete(label: Label, carried: Carried, on_close: EventHandler<()>) -> Element {
    let id = label.id;
    let name = label.name.clone();
    let confirm = EventHandler::new(move |()| {
        let client = mail_ui_kit::live::client();
        let motion = mail_ui_kit::motion::motion();
        let name = name.clone();
        on_close.call(());
        dioxus::core::spawn_forever(async move {
            if let Err(why) = client.label().delete(id, jiff::Timestamp::now()).await {
                mail_ui_kit::motion::tell_through(motion, refused(&why, &name));
            }
        });
    });
    rsx! {
        Alert {
            title: copy::confirm::delete_label(&label.name),
            message: Some(TextLine::from(copy::confirm::delete_label_loses(
                carried.conversations,
                carried.rules,
            ))),
            style: AlertStyle::Critical,
            buttons: vec![
                AlertButton::new(copy::controls::DELETE_LABEL, AlertRole::Destructive, confirm),
                AlertButton::new(
                    copy::controls::CANCEL,
                    AlertRole::Cancel,
                    EventHandler::new(move |()| on_close.call(())),
                ),
            ],
        }
    }
}
