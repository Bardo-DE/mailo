//! One folder's row, the menu under it, and what its picks do.

use super::folder_act::{act, refused, renamed_path};
use super::folder_parts::{NameField, Naming, Said, actions};
use super::folder_tree::{Kind, Node};
use super::folders::{Note, Open, Spot, Wires};
use super::lit::{Landing, Under, lit};
use dioxus::prelude::*;
use mail_core::client::folder::Refusal;
use mail_domain::AccountId;
use mail_domain::{Filter, FolderError, FolderWork, Holds, MailboxRef, NonEmpty, Subscription};
use mail_ui_kit::common::tagged;
use mail_ui_kit::fetching;
use mail_ui_kit::menu::{Floating, MenuItem};
use mail_ui_kit::move_to;
use mail_ui_kit::view::{Source, folder_of};
use mail_ui_model::copy;
use ui_components::base::press::Press;
use ui_components::base::vocab::RowState;
use ui_components::components::lists::row::row::{Outline, RowMounted};
use ui_components::components::overlays::alert_model::{AlertButton, AlertRole, AlertStyle};
use ui_components::host::measure::MountedRef;
use ui_components::prelude::*;

/// One folder and, beneath it, what it holds: the UI kit's `Row`, a branch while it has children or
/// something open under it, drawn as the places above it are, with a folder's glyph and the same
/// unread badge. Its name chooses it, and a right-click opens the folder's menu.
#[component]
pub(super) fn FolderRow(
    node: Node,
    account: AccountId,
    delimiter: Option<char>,
    wires: Wires,
) -> Element {
    let (shell, pages, badges) = (wires.shell, wires.pages, wires.badges);
    let (mut open, mut note) = (wires.open, wires.note);
    let spot = Spot {
        account: account.clone(),
        path: node.path.clone(),
    };
    let name = node.name.clone();
    let label = match &node.kind {
        Kind::Listed { label, .. } => *label,
        Kind::Implied => None,
    };
    // Where folders are labels its mail is the label's, and the label is a place: listing it
    // is choosing that place. Elsewhere the folder is a place of its own, and choosing it
    // fetches it too.
    let mailbox = MailboxRef {
        account: account.clone(),
        path: node.path.clone(),
    };
    let fetched = label.is_none().then(|| mailbox.clone());
    let place = shell.read().places.iter().position(|p| match label {
        Some(id) => p.source == Source::Mail(Filter::HasLabel(id)),
        None => folder_of(p) == Some(&mailbox),
    });
    let count = place.and_then(|index| badges().get(index).copied().flatten());
    let current = place.is_some_and(|index| shell.read().place_selected(index));
    let dim = matches!(
        node.kind,
        Kind::Listed {
            subscription: Subscription::Unsubscribed,
            ..
        }
    );
    // A folder that holds mail takes a dragged row: filed into it, as "Move to…" files.
    let takes = matches!(
        node.kind,
        Kind::Listed {
            holds: Holds::Mail,
            ..
        }
    );
    let mut over = use_signal(|| Under::No);
    // Outlined while a dragged row could land here, lit under the pointer, as a place's is.
    let landing = if takes && move_to::dragging_of(&mailbox.account) {
        Landing::Possible
    } else {
        Landing::Impossible
    };
    let drop = lit(landing, over());
    let target = mailbox.clone();
    let on_up = move |event: Event<PointerData>| {
        over.set(Under::No);
        if takes && move_to::drop_on(shell, &target) {
            event.stop_propagation();
        }
    };
    let from = mailbox.account.clone();
    let on_enter = move |_: Event<PointerData>| {
        over.set(if takes && move_to::dragging_of(&from) {
            Under::Yes
        } else {
            Under::No
        });
    };
    let on_leave = move |_: Event<PointerData>| over.set(Under::No);
    let parent = !node.children.is_empty();
    // Open until the person closes it; a folder whose new-folder field or note is showing stays
    // open so they show.
    let mut disclosure = use_signal(|| true);
    let now = open.read().clone();
    let renaming = match &now {
        Open::Renaming { spot: at, text } if *at == spot => Some(text.clone()),
        _ => None,
    };
    let naming_here = matches!(
        &now,
        Open::Naming { account: at, parent: Some(inside), .. }
            if *at == account && *inside == spot.path
    );
    let said_here =
        wires.note.read().as_ref().is_some_and(|note| {
            note.account == account && note.path.as_deref() == Some(&spot.path)
        });
    let showing_below = naming_here || said_here;
    let items = actions(&node, delimiter);
    let closing = spot.clone();
    let rename_spot = spot.clone();
    // The row itself: the menu and its confirmation hang from it.
    let row_ref = use_signal(|| None::<MountedRef>);
    let path = node.path.clone();
    // Choosing the folder is the row's press; a folder that is no place has a name only. A
    // right-click is the menu's, whatever the folder is.
    let context_spot = spot.clone();
    let onclick = EventHandler::new(move |press: Press| {
        if press.button == ui_components::base::press::PointerButton::Secondary {
            note.set(None);
            open.set(Open::Actions(context_spot.clone()));
            return;
        }
        let Some(index) = place else { return };
        // Going to another folder ends a rename in progress.
        if matches!(*open.peek(), Open::Renaming { .. }) {
            open.set(Open::Closed);
        }
        super::go_to(shell, pages, index);
        super::chosen();
        if let Some(mailbox) = fetched.clone() {
            fetching::opened(mailbox);
        }
    });
    // A rename is written where the name is; taking `renaming` away, when `open` moves on,
    // ends it.
    let editing = renaming.map(|text| {
        rsx! {
            NameField {
                value: text,
                placeholder: copy::fields::FOLDER_NAME.to_owned(),
                on_input: move |text: String| {
                    open.set(Open::Renaming { spot: rename_spot.clone(), text });
                },
                on_commit: { let account = account.clone(); move |()| {
                    let Open::Renaming { spot, text } = open.peek().clone() else { return };
                    let to = match renamed_path(&spot.path, &text, delimiter) {
                        Ok(to) if to == spot.path => {
                            open.set(Open::Closed);
                            return;
                        }
                        Ok(to) => to,
                        Err(text) => {
                            note.set(Some(Note { account: account.clone(), path: Some(spot.path.clone()), text }));
                            return;
                        }
                    };
                    let work = FolderWork::Rename { from: spot.path.clone(), to };
                    run(wires, account.clone(), Some(spot.path.clone()), work, delimiter);
                } },
                on_cancel: move |()| open.set(Open::Closed),
            }
        }
    });
    let below = rsx! {
        Naming {
            wires,
            at: Some(spot.clone()),
            delimiter_of: Callback::new(move |_| delimiter),
        }
        Said { wires, account: Some(account.clone()), path: Some(node.path.clone()) }
    };
    // A right-click opens the folder's menu against the row, which has no ⋯ of its own.
    let menus = match now.clone() {
        Open::Actions(at) if at == spot => rsx! {
            Floating {
                anchor: row_ref(),
                title: name.clone(),
                items: items.clone(),
                on_pick: { let account = account.clone(); move |key: String| pick(wires, &key, account.clone(), path.clone(), delimiter) },
                // A pick that opened a field or the confirmation keeps it open.
                on_close: move |_| close(open, |now| matches!(now, Open::Actions(at) if *at == closing)),
            }
        },
        Open::Moving { spot: at, homes } if at == spot => {
            let items: Vec<MenuItem> = homes
                .iter()
                .enumerate()
                .map(|(index, home)| {
                    let words = home.as_deref().unwrap_or(copy::menus::TOP_LEVEL);
                    super::folder_parts::item(&index.to_string(), Icon::Folder, words, None)
                })
                .collect();
            let account = account.clone();
            let from = at.path.clone();
            rsx! {
                Floating {
                    anchor: row_ref(),
                    title: name.clone(),
                    items,
                    on_pick: move |key: String| {
                        let picked = key.parse::<usize>().ok().and_then(|at| homes.get(at));
                        let (Some(home), Some(delimiter)) = (picked, delimiter) else { return };
                        let to = super::folder_act::moved_path(&from, home.as_deref(), delimiter);
                        let work = FolderWork::Rename { from: from.clone(), to };
                        run(wires, account.clone(), Some(from.clone()), work, Some(delimiter));
                    },
                    on_close: move |_| close(open, |now| matches!(now, Open::Moving { .. })),
                }
            }
        }
        _ => rsx! {},
    };
    let outline = if parent || showing_below {
        Outline::Branch(showing_below || disclosure())
    } else {
        Outline::Leaf
    };
    // Deleting a folder that holds mail asks in an alert: the row is too narrow for the question.
    let confirm = match &now {
        Open::Confirm { spot: at, messages } if *at == spot => {
            let delete = at.clone();
            let account = account.clone();
            let on_confirm = EventHandler::new(move |()| {
                let work = FolderWork::Delete {
                    path: delete.path.clone(),
                    non_empty: NonEmpty::Allow,
                };
                open.set(Open::Closed);
                run(
                    wires,
                    account.clone(),
                    Some(delete.path.clone()),
                    work,
                    delimiter,
                );
            });
            rsx! {
                Alert {
                    title: copy::confirm::delete_folder(&name),
                    message: Some(TextLine::from(copy::confirm::delete_folder_loses(&copy::status::messages(*messages)))),
                    style: AlertStyle::Critical,
                    buttons: vec![
                        AlertButton::new(
                            copy::controls::DELETE_FOLDER_AND_MAIL,
                            AlertRole::Destructive,
                            on_confirm,
                        ),
                        AlertButton::new(
                            copy::controls::CANCEL,
                            AlertRole::Cancel,
                            EventHandler::new(move |()| open.set(Open::Closed)),
                        ),
                    ],
                }
            }
        }
        _ => rsx! {},
    };
    let accessory = count.map_or(Accessory::None, |count| {
        Accessory::Badge(u32::try_from(count).unwrap_or(u32::MAX))
    });
    let children = node.children.clone();
    // `data-folder` as well, which a place's row has not.
    let place_tag = tagged("place", node.path.clone());
    let common = Common {
        aria_label: count.map(|count| mail_ui_model::copy::aria::with_unread(&name, count)),
        data: [place_tag.data, tagged("folder", node.path.clone()).data].concat(),
        ..place_tag
    };
    let common = if dim { super::dimmed(common) } else { common };
    rsx! {
        Row {
            leading: RowLeading::Icon(Icon::Folder),
            title: name.clone(),
            edit: editing,
            accessory,
            state: RowState { selection: current, drop, ..RowState::default() },
            outline,
            on_toggle: move |to| disclosure.set(to),
            onclick,
            onmounted: RowMounted::new(move |event: MountedEvent| { let mut at = row_ref; at.set(Some(MountedRef(event.data()))); }),
            onpointerenter: on_enter,
            onpointerleave: on_leave,
            onpointerup: on_up,
            common,
            // What the folder has open (its name field, a refusal) first, one step in, where a
            // new folder inside it goes; then what it holds.
            {below}
            for child in children {
                FolderRow { key: "{child.path}", node: child, account: account.clone(), delimiter, wires }
            }
        }
        {menus}
        {confirm}
    }
}

/// A menu closed: the section closes it too, unless a pick has already moved on to something
/// else (a name field, the delete confirmation), which `still` tells apart.
fn close(mut open: Signal<Open>, still: impl Fn(&Open) -> bool) {
    if still(&open.peek()) {
        open.set(Open::Closed);
    }
}

/// What a pick in a folder's menu does.
fn pick(wires: Wires, key: &str, account: AccountId, path: String, delimiter: Option<char>) {
    let mut open = wires.open;
    let spot = Spot {
        account: account.clone(),
        path: path.clone(),
    };
    match key {
        "new" => {
            open.set(Open::Naming {
                account,
                parent: Some(path),
                text: String::new(),
            });
        }
        "rename" => {
            let text = super::folder_act::leaf(&path, delimiter).to_owned();
            // The field in the name's place takes the keyboard as it mounts, its text selected.
            open.set(Open::Renaming { spot, text });
        }
        "move" => {
            let Some(delimiter) = delimiter else { return };
            spawn(async move {
                let client = mail_ui_kit::live::client();
                match client.folder().destinations(account.clone()).await {
                    Ok(folders) => {
                        let paths: Vec<String> =
                            folders.into_iter().map(|folder| folder.path).collect();
                        let homes = super::folder_act::new_homes(&paths, &path, delimiter);
                        open.set(Open::Moving { spot, homes });
                    }
                    Err(why) => log::warn!("the folders could not be read: {why}"),
                }
            });
        }
        "follow" | "unfollow" => {
            let subscription = if key == "follow" {
                Subscription::Subscribed
            } else {
                Subscription::Unsubscribed
            };
            let work = FolderWork::Subscribe {
                path: path.clone(),
                subscription,
            };
            run(wires, account, Some(path), work, delimiter);
        }
        "delete" => {
            let work = FolderWork::Delete {
                path: path.clone(),
                non_empty: NonEmpty::Refuse,
            };
            spawn(async move {
                let client = mail_ui_kit::live::client();
                match act(&client, wires.shell, account.clone(), work, delimiter).await {
                    Ok(()) => open.set(Open::Closed),
                    Err(Refusal::Folder(FolderError::NotEmpty { messages, .. })) => {
                        open.set(Open::Confirm { spot, messages });
                    }
                    Err(refusal) => refuse(wires, account, Some(path), &refusal),
                }
            });
        }
        _ => {}
    }
}

/// Make `work`, closing whatever was open, or say why not under `path`'s row.
pub(super) fn run(
    wires: Wires,
    account: AccountId,
    path: Option<String>,
    work: FolderWork,
    delimiter: Option<char>,
) {
    spawn(async move {
        let client = mail_ui_kit::live::client();
        match act(&client, wires.shell, account.clone(), work, delimiter).await {
            Ok(()) => {
                let (mut open, mut note) = (wires.open, wires.note);
                open.set(Open::Closed);
                note.set(None);
            }
            Err(refusal) => refuse(wires, account, path, &refusal),
        }
    });
}

fn refuse(wires: Wires, account: AccountId, path: Option<String>, refusal: &Refusal) {
    let mut note = wires.note;
    note.set(Some(Note {
        account,
        path,
        text: refused(refusal),
    }));
}
