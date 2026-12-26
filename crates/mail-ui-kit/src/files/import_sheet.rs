//! The Import sheet: a path, what is at it, where it goes, and the run.

use crate::style::css;
use ui_components::base::press::Press;
use ui_components::components::content::avatar::AvatarSize;
use ui_components::components::controls::button_model::Answers;
use ui_components::components::fields::field_row::{FieldGroup, FieldRow, RowLayout};
use ui_components::components::fields::text_field_model::Invalid;
use ui_components::host::measure::MountedRef;
use ui_components::motion::detail::stamp::EventStamp;
use ui_components::prelude::*;
use ui_components::root::common::Common;

use crate::common::in_card;
use dioxus::prelude::*;

use super::work::{self, Dest, Looked};
use super::{Phase, Report, outdated, run, tilde_here};
use crate::common::classed;
use crate::debounce::use_debounced;
use crate::menu::{MenuItem, Right, anchor_at, narrowed, palette_groups};
use crate::pick::{Ask, choose};
use crate::press::{SheetClose, available, on_primary};
use crate::space::{Handle, Member, with_member};
use crate::view::{FileSheet, Shell};
use crate::widgets::pick_list::PickList;
use mail_core::client::Logged;
use mail_ui_model::copy;

/// The path the sheet's field holds.
fn typed(shell: &Shell) -> String {
    match &shell.files {
        Some(FileSheet::Import { path }) => path.clone(),
        _ => String::new(),
    }
}

fn set_typed(mut shell: Signal<Shell>, path: String) {
    shell.write().files = Some(FileSheet::Import { path });
}

/// Show local folders in the Space on screen when no Space does: mail just imported into them
/// would otherwise be in no list.
async fn show_local_folders(spaces: Handle) {
    let accounts = crate::live::client()
        .stored()
        .list_accounts()
        .await
        .or_log_default("the accounts could not be read");
    let Some(local) = accounts
        .into_iter()
        .find(|account| account.plan.address == mail_domain::presets::LOCAL_FOLDERS)
        .map(|account| account.id)
    else {
        return;
    };
    let shown = spaces
        .spaces()
        .peek()
        .list()
        .iter()
        .any(|space| space.payload.accounts.contains(&local));
    if !shown {
        spaces.apply(spaces.current(), |space| {
            space.payload.accounts = with_member(&space.payload.accounts, local, Member::In);
        });
    }
}

/// The sheet. Mounted while `shell.files` is an import.
#[component]
pub(super) fn ImportSheet(shell: Signal<Shell>) -> Element {
    let path = typed(&shell.read());
    let debounced = use_debounced(shell, typed);
    // The path the sheet opened with is looked at on the first frame; every later one once the
    // field is still, off the thread that draws, since counting reads the whole source.
    let mut looked = use_signal(|| work::look(&work::expand_here(&typed(&shell.peek()))));
    let _look = use_resource(move || {
        let settled = debounced.settled.read().clone();
        async move {
            if settled.generation == 0 {
                return;
            }
            let path = work::expand_here(&settled.text);
            let done = tokio::task::spawn_blocking(move || work::look(&path)).await;
            if let Ok(done) = done
                && debounced.is_latest(settled.generation)
            {
                looked.set(done);
            }
        }
    });
    let mut dest = use_signal(Dest::default);
    let spaces = use_hook(try_consume_context::<Handle>);
    let mut menu_open = use_signal(|| false);
    let mut into_button = use_signal(|| None::<MountedRef>);
    let mut find = use_signal(String::new);
    let phase = use_signal(|| Phase::Ready);
    let shown = looked();
    let (validity, look_words) = match &shown {
        Looked::Blank => (
            Validity::Valid,
            "A mail file or folder: mbox, Maildir, .eml, Apple Mail or Thunderbird".to_owned(),
        ),
        Looked::Mail { said, .. } => (Validity::Valid, said.clone()),
        Looked::Refused(why) => (
            Validity::Invalid(Invalid {
                message: why.clone().into(),
                stamp: EventStamp(u32::try_from(why.len()).unwrap_or(0)),
            }),
            String::new(),
        ),
    };
    let ready = match &shown {
        Looked::Mail { source, count, .. } => Some((source.clone(), *count)),
        _ => None,
    };
    let busy = phase.read().running();
    let can_run = ready.is_some() && !busy;
    let hint = format!("{}/Takeout/All mail.mbox", tilde_here(&super::save_dir()));
    let chosen = dest();
    let note = match chosen {
        Dest::Local => "Stays on this computer",
        Dest::Folder { .. } => "Uploaded to the account",
    };
    // Read only while the menu is open: it lists every IMAP account's folders.
    let mut listed = use_signal(Vec::<Dest>::new);
    let _folders = use_resource(move || {
        let open = menu_open();
        let client = crate::live::client();
        async move {
            if open {
                listed.set(work::destinations(&client).await);
            }
        }
    });
    let items = if menu_open() {
        dest_items(&listed.read(), &chosen)
    } else {
        Vec::new()
    };
    let start = move |(): ()| {
        let Some((source, count)) = ready.clone() else {
            return;
        };
        let into = dest();
        let client = crate::live::client();
        run(
            phase,
            count,
            move |report| async move {
                work::import_then_send(
                    &client,
                    &source,
                    &into,
                    jiff::Timestamp::now(),
                    move |so_far| report(so_far.read),
                )
                .await
            },
            // What it imported draws the window again.
            move || {
                if dest.peek().clone() == Dest::Local
                    && let Some(spaces) = spaces
                {
                    spawn(show_local_folders(spaces));
                }
            },
        );
    };
    // Return anywhere no control took it is Import, while the button is.
    let on_return = can_run.then(|| {
        let start = start.clone();
        EventHandler::new(move |()| start(()))
    });
    rsx! {
        Sheet {
            on_return,
            common: in_card(),
            label: "Import mail".to_owned(),
            onclose: move |()| super::close(shell),
            div { class: css::sheet_form,
                FieldGroup {
                    FieldRow {
                        label: copy::fields::FROM,
                        help: Some(look_words.into()),
                        layout: RowLayout::Form,
                        div { class: css::sheet_path,
                            TextField {
                                label: "The file or directory to import".to_owned(),
                                value: path,
                                placeholder: hint,
                                validity,
                                focus: FieldFocus::OnMount,
                                common: classed(css::sheet_path_field),
                                oninput: move |value: String| {
                                    outdated(phase);
                                    set_typed(shell, value);
                                },
                            }
                            Button {
                                label: "File…".to_owned(),
                                title: copy::tooltips::CHOOSE_MAIL_FILE.to_owned(),
                                onclick: on_primary(move || {
                                    choose(Ask::File, Some(super::save_dir()), move |paths| {
                                        outdated(phase);
                                        set_typed(shell, paths[0].display().to_string());
                                    });
                                }),
                            }
                            Button {
                                label: "Folder…".to_owned(),
                                title: copy::tooltips::CHOOSE_MAIL_FOLDER.to_owned(),
                                onclick: on_primary(move || {
                                    choose(Ask::Folder, Some(super::save_dir()), move |paths| {
                                        outdated(phase);
                                        set_typed(shell, paths[0].display().to_string());
                                    });
                                }),
                            }
                        }
                    }
                    FieldRow {
                        label: "Into",
                        help: Some(note.into()),
                        layout: RowLayout::Form,
                        Button {
                            label: chosen.label(),
                            icon: if chosen == Dest::Local { Icon::Inbox } else { Icon::Mail },
                            trailing: Some(Icon::ChevronDown),
                            shown: Some(menu_open()),
                            onclick: move |_: Press| menu_open.set(!menu_open()),
                            common: Common {
                                aria_label: Some(format!("Import into: {}", chosen.label())),
                                mounted: Some(EventHandler::new(move |event: MountedEvent| {
                                    into_button.set(Some(MountedRef(event.data())));
                                })),
                                ..Common::default()
                            },
                        }
                        // The folders are in memory, so the list narrows on every keystroke.
                        // Escape closes it whatever the field holds, as in Move to.
                        if menu_open() {
                            PickList {
                                anchor: anchor_at(into_button()),
                                label: copy::menus::IMPORT_INTO,
                                placeholder: copy::menus::FIND_A_FOLDER,
                                query: find(),
                                groups: palette_groups(&narrowed(&items, &find()), AvatarSize::Size22, None),
                                empty: copy::empty::NO_FOLDER_MATCHES,
                                oninput: move |text: String| find.set(text),
                                onpick: move |key: String| {
                                    let found = listed.read().iter().find(|one| one.key() == key).cloned();
                                    if let Some(found) = found {
                                        outdated(phase);
                                        dest.set(found);
                                    }
                                },
                                onclose: move |()| {
                                    menu_open.set(false);
                                    find.set(String::new());
                                },
                            }
                        }
                    }
                }
                Report { phase: phase(), verb: "Importing" }
                div { class: css::sheet_actions,
                    SheetClose { label: "Cancel".to_owned(), on_close: move |()| super::close(shell) }
                    Button {
                        answers: Answers::Return,
                        label: "Import",
                        availability: if busy { Availability::Busy } else { available(can_run) },
                        onclick: on_primary(move || start(())),
                    }
                }
            }
        }
    }
}

/// The destination menu: local folders, then each IMAP account's folders under its address.
pub(crate) fn dest_items(all: &[Dest], chosen: &Dest) -> Vec<MenuItem> {
    all.iter()
        .map(|one| {
            let (name, group, icon, help) = match one {
                Dest::Local => (
                    "Local folders".to_owned(),
                    "This computer".to_owned(),
                    Icon::Inbox,
                    Some("Not synced".to_owned()),
                ),
                Dest::Folder {
                    address, folder, ..
                } => (folder.clone(), address.clone(), Icon::Mail, None),
            };
            MenuItem {
                help,
                right: Right::Check(one == chosen),
                group: Some(group),
                ..MenuItem::icon(one.key(), icon, name)
            }
        })
        .collect()
}
