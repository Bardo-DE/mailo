//! `PickList`: a popover with a search field over a list of rows, for choosing one thing or
//! toggling several out of a list too long to scan (a label to add, a folder to move to).
//!
//! The caller owns the query and the rows: it narrows `groups` by what `oninput` says, and a
//! "Create" row is one more row it adds when nothing matches. Up and Down move the cursor, Return
//! picks its row, Escape clears a typed query and, on an empty field, closes the popover, as does
//! a press outside. A row's `keep_open` says whether its pick leaves the list up: a row that
//! toggles a label keeps it open and the caller redraws the row with its new check, a row that
//! moves the thread closes it.

stylance::import_style!(css, "pick_list.css");

// The UI kit's own parts, as they sit in this one.
const _: &[&str] = &[
    css::ds_input,
    css::ds_input_placeholder,
    css::ds_text_field,
    css::ds_text_field_frame,
];

use std::cell::RefCell;
use std::rc::Rc;

use dioxus::prelude::*;
use ui_components::base::geometry::placement::{Align, Placement, Side};
use ui_components::base::geometry::units::Px;
use ui_components::base::vocab::{Availability, RowState};
use ui_components::components::fields::text_field_model::FieldKind;
use ui_components::components::lists::row::row::RowMounted;
use ui_components::components::lists::row::size::RowSize;
use ui_components::components::menus::palette::palette_group::{
    GroupEntries, PaletteGroups, PaletteRow,
};
use ui_components::focus::request::use_focus_request;
use ui_components::host::caret::InitialCaret;
use ui_components::host::measure::{Anchor, MountedRef};
use ui_components::host::reveal::{Scrolled, reveal};
use ui_components::prelude::{FieldFocus, Popover, Row, SectionHeader, TextField};

/// The row the keys rest on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Cursor {
    row: usize,
    by: MovedBy,
}

/// What moved the cursor: only a move of the keys scrolls the list to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum MovedBy {
    #[default]
    Keys,
    Pointer,
}

/// The next row that can be picked from `from`, down or up; `None` past the ends.
fn next(live: &[bool], from: usize, down: bool) -> Option<usize> {
    let pickable = |row: &usize| live.get(*row) == Some(&true);
    match down {
        true => (from + 1..live.len()).find(pickable),
        false => (0..from.min(live.len())).rev().find(pickable),
    }
}

/// The elements a reveal needs. Shared, not owned by the component: a row may mount after the
/// list has closed.
#[derive(Default)]
struct Elements {
    list: Option<MountedRef>,
    rows: Vec<Option<MountedRef>>,
}

/// A filterable list in a popover under `anchor`.
///
/// `label` names the popover and its field; `placeholder` is the field's hint and `empty` what
/// the list says when `groups` holds no row. `oninput` hears the query as it is typed; `onpick`
/// the value of a picked row; `onclose` Escape on an empty field (with text, Escape calls
/// `oninput("")` and the list stays), a press outside, and a pick whose row closes the list
/// (before `onpick`).
#[component]
pub fn PickList(
    anchor: Anchor,
    #[props(into)] label: String,
    #[props(into)] placeholder: String,
    query: String,
    groups: PaletteGroups<String>,
    #[props(into)] empty: String,
    oninput: EventHandler<String>,
    onpick: EventHandler<String>,
    onclose: EventHandler<()>,
) -> Element {
    // A list opened on a query puts the caret after it.
    let focus = use_focus_request().with_caret(InitialCaret::End);
    let elements = use_hook(|| Rc::new(RefCell::new(Elements::default())));
    // Where the pointer was last: a row that comes under a still pointer is not pointed at, so
    // the first place heard of only starts the trail.
    let mut trail = use_hook(|| CopyValue::new(None));
    let mut cursor = use_signal(Cursor::default);
    let shown = Rc::clone(&elements);
    use_effect(move || {
        let Cursor { row, by } = cursor();
        let (list, row) = {
            let elements = shown.borrow();
            (
                elements.list.clone(),
                elements.rows.get(row).cloned().flatten(),
            )
        };
        if let (MovedBy::Keys, Some(list), Some(row)) = (by, list, row) {
            spawn(async move {
                // A host that cannot scroll, or stays busy, leaves the list where it is.
                match reveal(&list.0, &row.0).await {
                    Scrolled::Done | Scrolled::Busy | Scrolled::Unknown => {}
                }
            });
        }
    });

    let titled: Vec<(String, Vec<PaletteRow<String>>)> = groups
        .0
        .into_iter()
        .filter_map(|group| match group.entries {
            GroupEntries::List(rows) if !rows.is_empty() => Some((group.title, rows)),
            GroupEntries::List(_) | GroupEntries::Grid(_) => None,
        })
        .collect();
    let all: Vec<PaletteRow<String>> = titled.iter().flat_map(|(_, rows)| rows.clone()).collect();
    let live: Vec<bool> = all
        .iter()
        .map(|row| row.availability == Availability::Enabled)
        .collect();
    let current = cursor().row.min(all.len().saturating_sub(1));
    let pick = {
        let all = all.clone();
        use_callback(move |row: usize| {
            let Some(row) = all.get(row) else { return };
            if row.availability != Availability::Enabled {
                return;
            }
            if !row.keep_open {
                onclose.call(());
            }
            onpick.call(row.value.clone());
        })
    };
    let typed = !query.is_empty();
    let onkey = move |event: KeyboardEvent| {
        let down = match event.key() {
            Key::Named(NamedKey::ArrowDown) => true,
            Key::Named(NamedKey::ArrowUp) => false,
            Key::Named(NamedKey::Enter) => return pick.call(current),
            // Stopped here, the popover's own Escape never sees it.
            Key::Named(NamedKey::Escape) if typed => {
                event.stop_propagation();
                event.prevent_default();
                cursor.set(Cursor::default());
                return oninput.call(String::new());
            }
            _ => return,
        };
        if let Some(row) = next(&live, current, down) {
            event.prevent_default();
            cursor.set(Cursor {
                row,
                by: MovedBy::Keys,
            });
        }
    };
    let firsts = titled.iter().scan(0, |first, (_, rows)| {
        let own = *first;
        *first += rows.len();
        Some(own)
    });
    let drawn = firsts
        .zip(&titled)
        .map(|(first, (title, rows))| {
            let rows = rows.iter().enumerate().map(|(at, row)| {
                let at = first + at;
                let elements = Rc::clone(&elements);
                rsx! {
                    Row {
                        key: "{at}",
                        leading: row.leading.clone(),
                        title: row.title.clone(),
                        detail: row.detail.clone(),
                        accessory: row.accessory.clone(),
                        chord: row.chord.clone(),
                        action: row.action.clone(),
                        shape: row.shape.clone(),
                        size: RowSize::Compact,
                        state: RowState {
                            selection: at == current,
                            availability: row.availability,
                            ..RowState::default()
                        },
                        onclick: move |_| pick.call(at),
                        onpointermove: move |event: PointerEvent| {
                            let to = event.client_coordinates();
                            let moved = trail.peek().is_some_and(|last| last != to);
                            trail.set(Some(to));
                            if moved && at != current {
                                cursor.set(Cursor { row: at, by: MovedBy::Pointer });
                            }
                        },
                        onmounted: RowMounted::new(move |event: MountedEvent| {
                            let mut elements = elements.borrow_mut();
                            if elements.rows.len() <= at {
                                elements.rows.resize(at + 1, None);
                            }
                            elements.rows[at] = Some(MountedRef(event.data()));
                        }),
                    }
                }
            });
            rsx! {
                Fragment { key: "{first}",
                    if !title.is_empty() {
                        SectionHeader { title: title.clone() }
                    }
                    {rows}
                }
            }
        })
        .collect::<Vec<_>>();
    rsx! {
        Popover {
            anchor,
            placement: Placement::new(Side::Bottom, Align::Start),
            gap: Px(4.0),
            onclose,
            div { class: css::ds_pick_list, role: "dialog", "aria-label": "{label}",
                TextField {
                    label: label.clone(),
                    value: query,
                    placeholder,
                    kind: FieldKind::Search,
                    bezeled: false,
                    focus: FieldFocus::Controlled(focus),
                    oninput: move |text| {
                        cursor.set(Cursor::default());
                        oninput.call(text);
                    },
                    onkey,
                }
                div {
                    class: css::ds_pick_list_rows,
                    role: "listbox",
                    onmousedown: move |event| event.prevent_default(),
                    onmounted: move |event| elements.borrow_mut().list = Some(MountedRef(event.data())),
                    if all.is_empty() {
                        div { class: css::ds_pick_list_empty, "{empty}" }
                    }
                    {drawn.into_iter()}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::next;

    #[test]
    fn the_keys_pass_over_rows_that_cannot_be_picked_and_stop_at_the_ends() {
        let live = [false, true, false, true];
        let cases = [
            (0, true, Some(1)),
            (1, true, Some(3)),
            (3, true, None),
            (3, false, Some(1)),
            (1, false, None),
        ];
        for (from, down, want) in cases {
            assert_eq!(next(&live, from, down), want, "{from} {down}");
        }
        assert_eq!(next(&[], 0, true), None);
        assert_eq!(next(&[], 0, false), None);
    }
}
