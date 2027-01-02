//! The saved-view sheet: make a view, change one, or forget it.
//!
//! Opened by "Save as View…" in a search's Filter menu, by "Edit View" while a view is shown, and by
//! "New view…" in the search bar. Drawn as the other sheets are, in the UI kit's `Sheet` with a form's
//! rows: a view is a search that stays, and the field that keeps a rule's search is the one
//! people already know. What it writes is [`mail_ui_kit::saved`]'s to decide; this only draws the draft and hands it
//! to the client.

use crate::list::sort::{SORT_KEYS, sorts_by};
use dioxus::prelude::*;
use mail_domain::{Property, SortDir, View};
use mail_logic::search::Order;
use mail_ui_kit::common::{Seg, in_card, refusal};
use mail_ui_kit::menu::{Floating, MenuItem, Right, Tile};
use mail_ui_kit::motion::Restore;
use mail_ui_kit::press::{SheetClose, on_primary};
use mail_ui_kit::saved::{self, ViewDraft, group_choices, group_name};
use mail_ui_kit::style as shared;
use mail_ui_kit::view::{Shell, saved_of};
use mail_ui_model::copy;
use ui_components::components::content::label::{Label, LabelStyle};
use ui_components::components::controls::button_model::Answers;
use ui_components::components::fields::field_row::{FieldGroup, FieldRow, RowLayout};
use ui_components::components::overlays::sheet_attach::Attach;
use ui_components::focus::request::use_focus_request;
use ui_components::host::measure::MountedRef;
use ui_components::prelude::*;
use ui_components::root::common::Common;

/// Open the sheet on a new view of what `search` finds, in the order it is listed.
pub fn open_new(mut shell: Signal<Shell>, search: &str) {
    let mut draft = ViewDraft::from_search(search);
    // A view is in the order of something its conversations have, which a best match is not.
    if let Order::By(sort) = shell.peek().found_in {
        draft.property = sort.property;
        draft.dir = sort.dir;
    }
    shell.write().view_editor = Some(draft);
}

/// Open the sheet on `view`.
pub fn open_edit(mut shell: Signal<Shell>, view: &View) {
    let draft = ViewDraft::of(view, &shell.peek().known(), &jiff::tz::TimeZone::system());
    shell.write().view_editor = Some(draft);
}

/// Close the sheet. Nothing typed is kept.
pub fn close(mut shell: Signal<Shell>) {
    shell.write().view_editor = None;
}

/// Change the open draft, if the sheet is still open.
fn edit(mut shell: Signal<Shell>, change: impl FnOnce(&mut ViewDraft)) {
    if let Some(draft) = shell.write().view_editor.as_mut() {
        change(draft);
    }
}

/// Keep the draft as a view and show it, or say why not.
fn save(mut shell: Signal<Shell>, mut pages: Signal<u32>) {
    let Some(draft) = shell.peek().view_editor.clone() else {
        return;
    };
    // Written off the thread that draws; the sheet closes and the list shows it once it is kept,
    // or the sheet says why not.
    // Built before the match: the borrow of the shell ends here, since an answer that is already
    // known writes the shell at once.
    let built = draft.build(&shell.peek().known(), &jiff::tz::TimeZone::system());
    match built {
        Ok(view) => {
            let kept = view.clone();
            mail_ui_kit::motion::keep(mail_core::client::act::Keep::View(view), move |result| {
                match result {
                    Ok(_) => {
                        saved::show_kept(&mut shell.write(), &kept);
                        pages.set(1);
                        mail_ui_kit::host::Host::focus_app();
                    }
                    Err(why) => edit(shell, |draft| draft.refused = Some(why)),
                }
            });
        }
        Err(why) => edit(shell, |draft| draft.refused = Some(why)),
    }
}

/// Forget the view the draft edits, and offer it back.
fn delete(mut shell: Signal<Shell>, mut pages: Signal<u32>) {
    let Some(id) = shell.peek().view_editor.as_ref().and_then(|draft| draft.id) else {
        return;
    };
    // The view as it is kept, which Undo puts back: not what the sheet's fields hold.
    let Some(view) = shell
        .peek()
        .places
        .iter()
        .filter_map(saved_of)
        .find(|view| view.id == id)
        .cloned()
    else {
        return;
    };
    // Looked up here: the sheet is gone by the time the write is done.
    let motion = mail_ui_kit::motion::motion();
    mail_ui_kit::motion::keep(
        mail_core::client::act::Keep::ForgetView(id),
        move |result| match result {
            Ok(_) => {
                saved::show_forgotten(&mut shell.write(), id);
                pages.set(1);
                mail_ui_kit::host::Host::focus_app();
                let said = copy::toasts::view_deleted(&view.name);
                if let Err(said) =
                    mail_ui_kit::motion::offer_restore(motion, said, Restore::View(view))
                {
                    log::warn!("{said}: no window to offer it back in");
                }
            }
            Err(why) => edit(shell, |draft| draft.refused = Some(why)),
        },
    );
}

fn group_items(draft: &ViewDraft, labels: &[(String, mail_domain::LabelId)]) -> Vec<MenuItem> {
    group_choices(labels)
        .into_iter()
        .map(|(key, name, group)| MenuItem {
            tile: if group.is_none() {
                Tile::Glyph('–')
            } else {
                Tile::Icon(Icon::Group)
            },
            right: Right::Check(draft.group == group),
            ..MenuItem::plain(key, name)
        })
        .collect()
}

/// Sort by's rows: each key a place can be sorted by, the draft's checked.
fn sort_items(draft: &ViewDraft) -> Vec<MenuItem> {
    SORT_KEYS
        .into_iter()
        .map(|key| MenuItem {
            right: Right::Check(sorts_by(key, draft.property)),
            ..MenuItem::plain(sort_word(key), copy::menus::sort_key(key))
        })
        .collect()
}

/// A sort key's stable key in a menu.
fn sort_word(property: Property) -> String {
    format!("{property:?}").to_lowercase()
}

/// The sheet. Mounted while `shell.view_editor` is `Some`.
#[component]
pub fn ViewSheet(shell: Signal<Shell>, pages: Signal<u32>) -> Element {
    let mut grouping = use_signal(|| false);
    let mut group_at = use_signal(|| None::<MountedRef>);
    let mut sorting = use_signal(|| false);
    let mut sort_at = use_signal(|| None::<MountedRef>);
    let name_focus = use_focus_request().with_select_all();
    let Some(draft) = shell.read().view_editor.clone() else {
        return rsx! {};
    };
    let labels = shell.read().labels.clone();
    let editing = draft.id.is_some();
    let title = if editing { "Edit View" } else { "New View" };
    let group_label = group_name(draft.group.as_ref(), &labels);
    let items = group_items(&draft, &labels);
    let sort_label = copy::menus::sort_key(draft.property);
    let sorts = sort_items(&draft);
    // The way the key first runs, first: Newest First before Oldest First, A to Z before Z to A.
    let natural = draft.property.natural();
    let ways = match natural {
        SortDir::Desc => [SortDir::Desc, SortDir::Asc],
        SortDir::Asc => [SortDir::Asc, SortDir::Desc],
    };
    let [up, down] = copy::menus::sort_dirs(draft.property);
    let way_options: Vec<(String, bool)> = ways
        .iter()
        .map(|way| {
            let name = if *way == SortDir::Asc { up } else { down };
            (name.to_owned(), draft.dir == *way)
        })
        .collect();
    let name_refused = refusal(
        draft
            .refused
            .as_deref()
            .filter(|_| draft.name.trim().is_empty()),
    );
    let query_refused = refusal(
        draft
            .refused
            .as_deref()
            .filter(|_| !draft.name.trim().is_empty()),
    );
    let query_example = if draft.kept.is_some() {
        copy::fields::SAVED_VIEW_QUERY_KEPT
    } else {
        copy::fields::SAVED_VIEW_QUERY_EXAMPLE
    };
    rsx! {
        Sheet {
            label: "Saved view",
            attach: Attach::Window,
            common: in_card(),
            onclose: move |()| close(shell),
            // Return anywhere no control took it is Save, the default button.
            on_return: move |()| save(shell, pages),
            div { class: shared::sheet_form,
                Label { text: title, style: LabelStyle::Title }
                FieldGroup {
                    FieldRow { label: copy::fields::NAME, layout: RowLayout::Form,
                        TextField {
                            label: copy::fields::NAME.to_owned(),
                            value: draft.name.clone(),
                            placeholder: copy::fields::SAVED_VIEW_NAME_EXAMPLE.to_owned(),
                            validity: name_refused,
                            // The name offered is replaced by the first letter typed.
                            focus: FieldFocus::Controlled(name_focus),
                            oninput: move |value: String| edit(shell, |draft| draft.name = value),
                        }
                    }
                    FieldRow { label: "Lists", layout: RowLayout::Form,
                        TextField {
                            label: "Lists".to_owned(),
                            value: draft.query.clone(),
                            placeholder: query_example.to_owned(),
                            validity: query_refused,
                            oninput: move |value: String| edit(shell, |draft| draft.query = value),
                        }
                    }
                    FieldRow { label: "Group by", layout: RowLayout::Form,
                        div {
                            Button {
                                label: group_label.clone(),
                                icon: Icon::Group,
                                shown: Some(grouping()),
                                common: Common {
                                    aria_label: Some(format!("Group by: {group_label}")),
                                    data: mail_ui_kit::common::tagged("view", "group").data,
                                    mounted: Some(EventHandler::new(move |event: MountedEvent| {
                                        group_at.set(Some(MountedRef(event.data())));
                                    })),
                                    ..Common::default()
                                },
                                onclick: on_primary(move || grouping.set(!grouping())),
                            }
                            if grouping() {
                                Floating {
                                    anchor: group_at(),
                                    title: "Group by".to_owned(),
                                    items,
                                    on_pick: move |key: String| {
                                        let labels = shell.peek().labels.clone();
                                        if let Some((_, _, group)) = group_choices(&labels)
                                            .into_iter()
                                            .find(|(word, _, _)| *word == key)
                                        {
                                            edit(shell, |draft| draft.group = group);
                                        }
                                        grouping.set(false);
                                    },
                                    on_close: move |_| grouping.set(false),
                                }
                            }
                        }
                    }
                    FieldRow { label: copy::fields::SORT_BY, layout: RowLayout::Form,
                        div {
                            Button {
                                label: sort_label.to_owned(),
                                shown: Some(sorting()),
                                common: Common {
                                    aria_label: Some(format!("{}: {sort_label}", copy::fields::SORT_BY)),
                                    data: mail_ui_kit::common::tagged("view", "sort").data,
                                    mounted: Some(EventHandler::new(move |event: MountedEvent| {
                                        sort_at.set(Some(MountedRef(event.data())));
                                    })),
                                    ..Common::default()
                                },
                                onclick: on_primary(move || sorting.set(!sorting())),
                            }
                            if sorting() {
                                Floating {
                                    anchor: sort_at(),
                                    title: copy::fields::SORT_BY.to_owned(),
                                    items: sorts,
                                    on_pick: move |key: String| {
                                        if let Some(property) =
                                            SORT_KEYS.into_iter().find(|p| sort_word(*p) == key)
                                        {
                                            edit(shell, |draft| {
                                                draft.property = property;
                                                draft.dir = property.natural();
                                            });
                                        }
                                        sorting.set(false);
                                    },
                                    on_close: move |_| sorting.set(false),
                                }
                            }
                        }
                    }
                    FieldRow { label: "Order", layout: RowLayout::Form,
                        Seg {
                            label: "Order".to_owned(),
                            options: way_options,
                            on_pick: move |index: usize| {
                                if let Some(way) = ways.get(index).copied() {
                                    edit(shell, |draft| draft.dir = way);
                                }
                            },
                        }
                    }
                }
                div { class: shared::sheet_actions,
                    if editing {
                        Button {
                            label: copy::controls::DELETE_VIEW.to_owned(),
                            icon: Icon::Trash,
                            common: Common {
                                aria_label: Some(copy::aria::DELETE_VIEW.to_owned()),
                                data: mail_ui_kit::common::tagged("view", "delete").data,
                                ..Common::default()
                            },
                            onclick: on_primary(move || delete(shell, pages)),
                        }
                    }
                    SheetClose { label: copy::controls::CANCEL, on_close: move |()| close(shell) }
                    Button {
                        answers: Answers::Return,
                        label: copy::controls::SAVE.to_owned(),
                        common: Common {
                            aria_label: Some(format!("Save {}", title.to_lowercase())),
                            data: mail_ui_kit::common::tagged("view", "save").data,
                            ..Common::default()
                        },
                        onclick: on_primary(move || save(shell, pages)),
                    }
                }
            }
        }
    }
}
