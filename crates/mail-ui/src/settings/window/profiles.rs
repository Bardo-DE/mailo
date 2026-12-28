//! Profiles: a pane of two levels, as Accounts is. Its root lists each Profile by its name, a
//! chevron row that pushes the Profile's own page; then Add Profile…, which pushes a page with a
//! name field, where nothing is added until its Create Profile. A Profile added is opened at
//! once, in a window of its own.
//!
//! A Profile's page has its name with Rename, Open for one the window is not of, and, last and
//! alone, Remove Profile…, which asks first in an alert naming what is deleted. The default
//! Profile and the window's own say why they stay instead. Every rule is the core's
//! (`mail_core::client::profile`); what is refused is said in the words of `copy::errors`.
//!
//! A removal is waited for by a task of the window's, so turning to another page does not cut it
//! short.

use crate::settings::css;
use crate::settings::field::leave_field;
use dioxus::prelude::*;
use mail_core::client::profile::{Listed, ProfileId, Profiles as Held};
use mail_ui_kit::common::{Problem, add_mark};
use mail_ui_kit::key_list::KeyList;
use mail_ui_kit::press::on_primary;
use mail_ui_kit::profiles::{OpenProfile, use_profiles};
use mail_ui_kit::view::{ProfileStep, ProfilesPage, Shell};
use mail_ui_model::copy;
use ui_components::components::fields::field_row::FieldRow;
use ui_components::components::fields::text_field_model::{Invalid, Validity};
use ui_components::components::lists::row::size::RowSize;
use ui_components::components::overlays::alert_model::{AlertButton, AlertRole, AlertStyle};
use ui_components::motion::detail::stamp::EventStamp;
use ui_components::prelude::*;
use ui_components::root::common::Common;

/// The stack's element id: its back buttons are `profiles-pane-back-root` and `-detail`.
const STACK: &str = "profiles-pane";

/// The element id of the Add Profile… row, where the keyboard goes back to.
const NEW_ROW: &str = "profiles-pane-new";

/// The element id of the row that pushes `profile`.
fn row_id(profile: &ProfileId) -> String {
    format!("{STACK}-open-{profile}")
}

fn name_of(one: &Listed) -> String {
    copy::status::profile_name(one.profile.name())
}

/// The pane: the list at its root, a Profile's page over it.
#[component]
pub fn Profiles(shell: Signal<Shell>) -> Element {
    let path = shell.read().profiles_pane.path.clone();
    let listed = use_profiles();
    let title = use_callback(move |page: ProfilesPage| match page {
        ProfilesPage::List => copy::titles::PROFILES.to_owned(),
        ProfilesPage::Profile(id) => listed
            .read()
            .iter()
            .find(|one| *one.profile.id() == id)
            .map(name_of)
            .unwrap_or_default(),
        ProfilesPage::New => copy::titles::NEW_PROFILE.to_owned(),
    });
    let page = use_callback(move |page: ProfilesPage| match page {
        ProfilesPage::List => rsx! { Root { shell, listed } },
        ProfilesPage::Profile(id) => rsx! { ProfilePage { key: "{id}", shell, listed, id } },
        ProfilesPage::New => rsx! { NewPage { shell } },
    });
    let opener = use_callback(|page: ProfilesPage| match page {
        ProfilesPage::List => None,
        ProfilesPage::Profile(id) => Some(row_id(&id)),
        ProfilesPage::New => Some(NEW_ROW.to_owned()),
    });
    let step = shell.read().profiles_pane.step.clone();
    rsx! {
        PaneStack::<ProfilesPage> {
            path,
            title,
            page,
            opener: Some(opener),
            on_back: move |()| back(shell),
            common: Common { id: Some(STACK.to_owned()), ..Common::default() },
        }
        if let ProfileStep::Refused { title, why } = step.clone() {
            Problem { title, why, onclose: move |()| to(shell, ProfileStep::Showing) }
        }
        if let ProfileStep::Asking(leaving) = step {
            Alert {
                title: copy::confirm::remove_profile(&copy::status::profile_name(leaving.profile.name())),
                message: Some(TextLine::from(copy::confirm::remove_profile_loses(&leaving))),
                style: AlertStyle::Critical,
                buttons: vec![
                    AlertButton::new(copy::controls::REMOVE, AlertRole::Destructive, EventHandler::new({
                        let id = leaving.profile.id().clone();
                        move |()| confirm(shell, id.clone())
                    })),
                    AlertButton::new(
                        copy::controls::CANCEL,
                        AlertRole::Cancel,
                        EventHandler::new(move |()| to(shell, ProfileStep::Showing)),
                    ),
                ],
            }
        }
    }
}

/// The root: every Profile, then Add Profile….
#[component]
fn Root(shell: Signal<Shell>, listed: Signal<Vec<Listed>>) -> Element {
    let mut items: Vec<ListItem<String>> = listed
        .read()
        .iter()
        .map(|one| {
            let id = one.profile.id().clone();
            let name = name_of(one);
            let detail = if one.removing {
                Some(TextLine::from(copy::status::PARTLY_REMOVED))
            } else {
                one.current
                    .then(|| TextLine::from(copy::status::THIS_WINDOW))
            };
            let element = row_id(&id);
            ListItem::row(
                element.clone(),
                name.clone(),
                rsx! {
                    Row {
                        title: name.clone(),
                        detail,
                        size: RowSize::Settings,
                        accessory: Accessory::Chevron,
                        onclick: move |_| push(shell, ProfilesPage::Profile(id.clone())),
                        common: Common {
                            id: Some(element.clone()),
                            aria_label: Some(copy::aria::details_for(&name)),
                            ..Common::default()
                        },
                    }
                },
            )
        })
        .collect();
    items.push(ListItem::row(
        NEW_ROW.to_owned(),
        copy::controls::ADD_PROFILE.to_owned(),
        rsx! {
            Row {
                leading: add_mark(),
                title: copy::controls::ADD_PROFILE,
                size: RowSize::Settings,
                onclick: move |_| push(shell, ProfilesPage::New),
                common: Common {
                    id: Some(NEW_ROW.to_owned()),
                    aria_label: Some(copy::controls::ADD_PROFILE.to_owned()),
                    ..Common::default()
                },
            }
        },
    ));
    let ids: Vec<ProfileId> = listed
        .read()
        .iter()
        .map(|one| one.profile.id().clone())
        .collect();
    let open_keyed = move |key: String| {
        if key == NEW_ROW {
            push(shell, ProfilesPage::New);
        } else if let Some(id) = ids.iter().find(|id| row_id(id) == key) {
            push(shell, ProfilesPage::Profile(id.clone()));
        }
    };
    rsx! {
        Form {
            FormSection {
                KeyList { label: copy::titles::PROFILES, items, onpick: open_keyed }
            }
        }
    }
}

/// A name field's error, when the name was refused.
fn validity(wrong: Option<String>) -> Validity {
    match wrong {
        None => Validity::Valid,
        Some(why) => Validity::Invalid(Invalid {
            message: why.into(),
            stamp: EventStamp(0),
        }),
    }
}

/// A Profile's page: its name, Open, and Remove Profile….
#[component]
fn ProfilePage(shell: Signal<Shell>, listed: Signal<Vec<Listed>>, id: ProfileId) -> Element {
    // What is being typed over the name, until it is taken.
    let mut typed = use_signal(|| None::<String>);
    let mut wrong = use_signal(|| None::<String>);
    let rename = use_callback({
        let id = id.clone();
        move |()| {
            let (Some(held), Some(to_be)) = (try_consume_context::<Held>(), typed.peek().clone())
            else {
                return;
            };
            match held.rename(&id, &to_be) {
                Ok(()) => {
                    typed.set(None);
                    wrong.set(None);
                }
                Err(why) => wrong.set(Some(copy::errors::profile(&why))),
            }
        }
    });
    let Some(one) = listed
        .read()
        .iter()
        .find(|one| *one.profile.id() == id)
        .cloned()
    else {
        // Removed from elsewhere while the page was shown.
        return rsx! {};
    };
    let name = name_of(&one);
    let given = one.profile.name().unwrap_or_default().to_owned(); // only the default has none
    let changed = typed().is_some_and(|typed| typed.trim() != given);
    let step = shell.read().profiles_pane.step.clone();
    let busy = if matches!(step, ProfileStep::Looking | ProfileStep::Removing) {
        Availability::Busy
    } else {
        Availability::Enabled
    };
    let stays = if one.profile.id().is_default() {
        Some(copy::status::DEFAULT_PROFILE_STAYS)
    } else {
        one.current.then_some(copy::status::SHOWN_PROFILE_STAYS)
    };
    rsx! {
        Form {
            if !one.removing {
                FormSection {
                    FieldRow { label: copy::fields::NAME,
                        div { class: css::vip_add,
                            TextField {
                                label: copy::fields::PROFILE_NAME,
                                value: typed().unwrap_or_else(|| given.clone()),
                                placeholder: name.clone(),
                                validity: validity(wrong()),
                                onkey: leave_field,
                                oninput: move |now: String| {
                                    typed.set(Some(now));
                                    wrong.set(None);
                                },
                                onsubmit: move |_| rename.call(()),
                            }
                            Button {
                                label: copy::controls::RENAME,
                                availability: if changed { Availability::Enabled } else { Availability::Disabled },
                                common: Common { aria_label: Some(copy::controls::RENAME.to_owned()), ..Common::default() },
                                onclick: on_primary(move || rename.call(())),
                            }
                        }
                    }
                }
            }
            if !one.current && !one.removing {
                div { class: css::acct_actions,
                    Button {
                        label: copy::controls::OPEN_IN_NEW_WINDOW,
                        common: Common { aria_label: Some(copy::aria::open_profile(&name)), ..Common::default() },
                        onclick: on_primary({
                            let id = id.clone();
                            move || open(shell, &id)
                        }),
                    }
                }
            }
            if let Some(why) = stays {
                FormSection {
                    FieldRow { label: why }
                }
            } else {
                div { class: css::acct_actions,
                    Button {
                        label: copy::controls::REMOVE_PROFILE,
                        destructive: true,
                        availability: busy,
                        common: Common { aria_label: Some(copy::aria::remove_profile(&name)), ..Common::default() },
                        onclick: on_primary({
                            let id = id.clone();
                            move || ask(shell, id.clone())
                        }),
                    }
                }
            }
        }
    }
}

/// A new Profile's page: its name, then Create Profile.
#[component]
fn NewPage(shell: Signal<Shell>) -> Element {
    let mut typed = use_signal(String::new);
    let mut wrong = use_signal(|| None::<String>);
    let create = use_callback(move |()| {
        let Some(held) = try_consume_context::<Held>() else {
            return;
        };
        let name = typed.peek().clone();
        if name.trim().is_empty() {
            return;
        }
        match held.add(&name) {
            Ok(made) => {
                let mut shell = shell;
                shell.write().profiles_pane.path = PanePath::new(ProfilesPage::List);
                open(shell, made.id());
            }
            Err(why) => wrong.set(Some(copy::errors::profile(&why))),
        }
    });
    rsx! {
        Form {
            FormSection {
                FieldRow { label: copy::fields::NAME,
                    TextField {
                        label: copy::fields::PROFILE_NAME,
                        value: typed(),
                        placeholder: copy::fields::PROFILE_NAME,
                        focus: FieldFocus::OnMount,
                        validity: validity(wrong()),
                        onkey: leave_field,
                        oninput: move |now: String| {
                            typed.set(now);
                            wrong.set(None);
                        },
                        onsubmit: move |_| create.call(()),
                    }
                }
            }
            div { class: css::acct_actions,
                Button {
                    label: copy::controls::CREATE_PROFILE,
                    availability: if typed.read().trim().is_empty() { Availability::Disabled } else { Availability::Enabled },
                    common: Common { aria_label: Some(copy::controls::CREATE_PROFILE.to_owned()), ..Common::default() },
                    onclick: on_primary(move || create.call(())),
                }
            }
        }
    }
}

/// Move the pane to `step`.
fn to(mut shell: Signal<Shell>, step: ProfileStep) {
    shell.write().profiles_pane.step = step;
}

/// Push `page` over the list.
fn push(mut shell: Signal<Shell>, page: ProfilesPage) {
    shell.write().profiles_pane.path = PanePath::new(ProfilesPage::List).pushed(page);
}

/// Back one page, as the back button, Escape and ⌘[ ask. Nothing while the question is up (the
/// alert answers Escape itself) or a removal is under way.
pub fn back(mut shell: Signal<Shell>) {
    let step = shell.peek().profiles_pane.step.clone();
    if matches!(step, ProfileStep::Asking(_) | ProfileStep::Removing) {
        return;
    }
    let popped = shell.peek().profiles_pane.path.popped();
    let mut write = shell.write();
    write.profiles_pane.path = popped;
    write.profiles_pane.step = ProfileStep::Showing;
}

/// Open `id`'s window, or bring it forward, saying so when it could not be started.
fn open(shell: Signal<Shell>, id: &ProfileId) {
    let Some(opens) = try_consume_context::<OpenProfile>() else {
        return;
    };
    if let Err(why) = (opens.0)(id) {
        to(
            shell,
            ProfileStep::Refused {
                title: copy::titles::PROFILE_NOT_OPENED,
                why: why.to_string(),
            },
        );
    }
}

fn not_removed(why: &mail_core::client::profile::Failed) -> ProfileStep {
    ProfileStep::Refused {
        title: copy::titles::PROFILE_NOT_REMOVED,
        why: copy::errors::profile(why),
    }
}

/// Look at what removing `id` would delete, and ask; or say why it may not be removed.
fn ask(mut shell: Signal<Shell>, id: ProfileId) {
    // One look at a time: a second would find the first holding the Profile.
    if matches!(
        shell.peek().profiles_pane.step,
        ProfileStep::Looking | ProfileStep::Removing
    ) {
        return;
    }
    let (Some(held), Some(client)) = (
        try_consume_context::<Held>(),
        mail_ui_kit::live::try_client(),
    ) else {
        return;
    };
    to(shell, ProfileStep::Looking);
    dioxus::core::spawn_forever(async move {
        let looked = client
            .on_runtime(move |_| async move { held.leaving(&id).await })
            .await;
        // The pane was turned away from while this looked: nothing is asked.
        if shell.peek().profiles_pane.step != ProfileStep::Looking {
            return;
        }
        shell.write().profiles_pane.step = match looked {
            Ok(leaving) => ProfileStep::Asking(leaving),
            Err(why) => not_removed(&why),
        };
    });
}

/// The confirming button: remove the Profile and go back to the list.
fn confirm(mut shell: Signal<Shell>, id: ProfileId) {
    if !matches!(shell.peek().profiles_pane.step, ProfileStep::Asking(_)) {
        return;
    }
    let (Some(held), Some(client)) = (
        try_consume_context::<Held>(),
        mail_ui_kit::live::try_client(),
    ) else {
        return;
    };
    to(shell, ProfileStep::Removing);
    dioxus::core::spawn_forever(async move {
        let removed = client
            .on_runtime(move |_| async move { held.remove(&id).await })
            .await;
        let mut write = shell.write();
        match removed {
            Ok(()) => {
                write.profiles_pane.step = ProfileStep::Showing;
                write.profiles_pane.path = PanePath::new(ProfilesPage::List);
            }
            Err(why) => write.profiles_pane.step = not_removed(&why),
        }
    });
}
