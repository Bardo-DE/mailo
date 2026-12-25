//! One place for every list of choices: the UI kit's `Menu`, `CommandPalette` and `PickList`.
//!
//! mailo describes its rows as [`MenuItem`]s (a tile, a name, one line of help, and a shortcut, a
//! hint, a check or a remove on the right) and hands them to the UI kit as one of two things:
//!
//! - [`Floating`]: an `NSMenu`, a short list of commands hung from the control that opened it.
//!   The Mac's menu has no help line and no filter, so a row's help is not drawn here; its
//!   [`Right::Hint`] is, at the trailing end. A menu of toggles (`toggles`) stays open on a pick.
//! - [`palette_groups`]: the rows of the UI kit's `PickList` (a popover under its control, a field
//!   narrowing the rows, a row that toggles keeps it open) and of the command palette. A list a
//!   person narrows by typing (Move to, Import into, Labels) is a `PickList` whose caller holds
//!   the query and narrows the items with [`narrowed`].

mod state;

use dioxus::prelude::*;
use mail_core::client::search::match_list;
pub use state::{MenuItem, MenuKey, Piece, Right, Run, Tile, Tone, menu_key, pieces};
use ui_components::components::content::avatar::{AvatarFace, AvatarShape, AvatarSize, AvatarTone};
use ui_components::components::content::text_runs::{RunTone, TextRun};
use ui_components::components::menus::item::item::MenuImage;
use ui_components::components::menus::palette::palette_group::{
    PaletteGroup, PaletteGroups, PaletteRow,
};
use ui_components::host::measure::{Anchor, MountedRef};
use ui_components::prelude::*;

/// A list of commands drawn by the UI kit's `Menu`: floating over the window, anchored to the element
/// that opened it, holding the keyboard while it is open. `anchor` is `None` only before that
/// element has mounted, as in a document with no renderer, where the menu sits at the corner.
///
/// `flow: Flow::Inline` draws the rows where the caller renders them (the sender card's
/// actions). A row's `help` is not drawn: the Mac's menu has no second line (design/27 5.1).
#[component]
pub fn Floating(
    #[props(default)] placement: MenuPlacement,
    anchor: Option<MountedRef>,
    /// The opener's rect once measured, which wins over `anchor`.
    #[props(default)]
    placed: Option<Rect>,
    title: String,
    items: Vec<MenuItem>,
    /// A line under the rows that is not a choice: why there is nothing to choose.
    #[props(default)]
    note: Option<String>,
    /// Floating over the window, or drawn in the caller's flow.
    #[props(default)]
    flow: Flow,
    /// A menu of toggles: a pick on a checked or unchecked item yields the key and the menu
    /// stays up, so several can be toggled before it is dismissed.
    #[props(default)]
    toggles: bool,
    /// The kit's common attributes for the menu's own element.
    #[props(default)]
    common: ui_components::root::common::Common,
    on_pick: EventHandler<String>,
    on_close: EventHandler<()>,
) -> Element {
    let anchor = anchor_for(anchor, placed);
    let mut choices = menu_items(&title, &items, toggles);
    if let Some(note) = note {
        choices.push(
            ui_components::components::menus::item::item::MenuItem::Info {
                title: note,
                detail: None,
            },
        );
    }
    rsx! {
        Menu::<String> {
            placement,
            anchor,
            items: choices,
            flow,
            onpick: on_pick,
            onclose: on_close,
            common,
        }
    }
}

/// mailo's items as a menu's: the title and each new group become headers, a key is the value a
/// pick hands back, a check is the item's state mark (and then no image) and its tile is
/// its image.
pub fn menu_items(
    title: &str,
    items: &[MenuItem],
    toggles: bool,
) -> Vec<ui_components::components::menus::item::item::MenuItem<String>> {
    use ui_components::components::menus::item::item::MenuItem as Line;
    let mut out = Vec::new();
    if !title.is_empty() {
        out.push(Line::Header(title.to_owned()));
    }
    let mut last: Option<&str> = None;
    for item in items {
        if let Some(group) = item.group.as_deref()
            && last != Some(group)
        {
            out.push(Line::Header(group.to_owned()));
            last = Some(group);
        }
        let mut line = Line::new(item.key.clone(), plain(item));
        // The row's second line. A trailing hint, when the item has one, replaces it: the UI kit's
        // menu has one faint word at the end, and that word is the hint.
        if let Some(help) = &item.help {
            line = line.with_hint(help.clone());
        }
        // A choice among several is marked by its check and carries no picture: a menu of
        // states draws one mark per row, not a mark and an icon.
        line = match (&item.right, &item.tile) {
            (Right::Check(on), _) => {
                let check = if *on { Check::On } else { Check::Off };
                let line = line.with_check(check);
                if toggles {
                    line.with_keep_open(true)
                } else {
                    line
                }
            }
            (Right::Hint(hint), tile) => picture(line, tile).with_hint(hint.clone()),
            (Right::Shortcut(_) | Right::Remove(_) | Right::None, tile) => picture(line, tile),
        };
        out.push(line);
    }
    out
}

/// `line` with its item's tile before it, when the tile is one a menu draws. A character stands
/// where an icon would, so the rows' names line up and a screen reader does not read it.
fn picture(
    line: ui_components::components::menus::item::item::MenuItem<String>,
    tile: &Tile,
) -> ui_components::components::menus::item::item::MenuItem<String> {
    match tile {
        Tile::Icon(icon) => line.with_image(MenuImage::Icon(*icon)),
        Tile::Glyph(glyph) => line.with_image(MenuImage::Mark(glyph.to_string())),
        Tile::Text(text) => line.with_image(MenuImage::Mark((*text).to_owned())),
        Tile::None | Tile::Avatar { .. } => line,
    }
}

/// What an item is called, with its runs joined.
fn plain(item: &MenuItem) -> String {
    if item.title.is_empty() {
        item.name.clone()
    } else {
        item.title.iter().map(|run| run.text.as_str()).collect()
    }
}

/// Where a menu or pick list goes: against `placed`, the opener's rect once measured, else the
/// element `anchor`.
pub fn anchor_for(anchor: Option<MountedRef>, placed: Option<Rect>) -> Anchor {
    match placed {
        Some(rect) => Anchor::Rect(rect),
        None => anchor_at(anchor),
    }
}

/// Where a floating menu goes: against the element `at`, or the window's corner before that
/// element has mounted (a document with no renderer).
pub fn anchor_at(at: Option<MountedRef>) -> Anchor {
    at.map_or(Anchor::Point(Point::default()), Anchor::Mounted)
}

/// mailo's items as palette groups: one group per run of items that share a title, in the order
/// the items come; an item with no group joins the one before it, or an untitled first group.
/// A [`Right::Remove`] is the row's trailing x, which hands the item's key to `on_remove` and
/// picks nothing.
pub fn palette_groups(
    items: &[MenuItem],
    avatar: AvatarSize,
    on_remove: Option<EventHandler<String>>,
) -> PaletteGroups<String> {
    let mut groups: Vec<PaletteGroup<String>> = Vec::new();
    for item in items {
        let row = palette_row(item, avatar, on_remove);
        let title = item.group.as_deref();
        match (title, groups.last_mut()) {
            (Some(group), Some(last)) if last.title == group => push(last, row),
            (None, Some(last)) => push(last, row),
            (group, _) => groups.push(PaletteGroup::list(group.unwrap_or_default(), vec![row])),
        }
    }
    PaletteGroups(groups)
}

fn push(group: &mut PaletteGroup<String>, row: PaletteRow<String>) {
    if let ui_components::components::menus::palette::palette_group::GroupEntries::List(rows) =
        &mut group.entries
    {
        rows.push(row);
    }
}

fn palette_row(
    item: &MenuItem,
    avatar: AvatarSize,
    on_remove: Option<EventHandler<String>>,
) -> PaletteRow<String> {
    let title = if item.title.is_empty() {
        line_of(&[Run {
            text: item.name.clone(),
            marks: item.marks.clone(),
            tone: Tone::Plain,
        }])
    } else {
        line_of(&item.title)
    };
    let detail = if item.detail.is_empty() {
        item.help.clone().map(TextLine::from)
    } else {
        Some(line_of(&item.detail))
    };
    let accessory = match &item.right {
        Right::Shortcut(text) | Right::Hint(text) => Accessory::Text(text.clone()),
        Right::Check(true) => Accessory::Check(Check::On),
        Right::Check(false) | Right::Remove(_) | Right::None => Accessory::None,
    };
    let action = match (&item.right, on_remove) {
        (Right::Remove(label), Some(remove)) => {
            let key = item.key.clone();
            Some(RowAction::new(
                Icon::X,
                label.clone(),
                EventHandler::new(move |_| remove.call(key.clone())),
            ))
        }
        _ => None,
    };
    // A row that toggles a set member keeps the list open, and the caller redraws its check.
    let keep_open = matches!(item.right, Right::Check(_));
    PaletteRow {
        detail,
        leading: leading(&item.tile, avatar),
        accessory,
        action,
        keep_open,
        ..PaletteRow::new(item.key.clone(), title)
    }
}

/// Runs as the UI kit's line: plain when nothing in them is marked or toned.
fn line_of(parts: &[Run]) -> TextLine {
    let plain = parts
        .iter()
        .all(|run| run.marks.is_empty() && run.tone == Tone::Plain);
    if plain {
        return TextLine::Plain(parts.iter().map(|run| run.text.as_str()).collect());
    }
    let mut runs = Vec::new();
    for run in parts {
        let tone = match run.tone {
            Tone::Plain => RunTone::Plain,
            Tone::Faint => RunTone::Faint,
        };
        for piece in pieces(&run.text, &run.marks) {
            runs.push(match piece {
                Piece::Plain(text) => TextRun::new(text, tone),
                Piece::Mark(text) => TextRun::new(text, RunTone::Mark),
            });
        }
    }
    TextLine::Runs(runs)
}

fn leading(tile: &Tile, size: AvatarSize) -> RowLeading {
    match tile {
        Tile::None => RowLeading::None,
        Tile::Icon(icon) => RowLeading::Icon(*icon),
        Tile::Avatar { letter, color } => RowLeading::Avatar(AvatarFace {
            initial: *letter,
            size,
            tone: AvatarTone::Account(crate::common::hex_colour(color)),
            shape: AvatarShape::Round,
        }),
        Tile::Glyph(ch) => RowLeading::Text(ch.to_string()),
        Tile::Text(text) => RowLeading::Text((*text).to_owned()),
    }
}

/// The items a query keeps, best match first with the matched characters marked; every item, in
/// order, while the query is empty.
pub fn narrowed(items: &[MenuItem], query: &str) -> Vec<MenuItem> {
    if query.trim().is_empty() {
        return items.to_vec();
    }
    let names: Vec<&str> = items.iter().map(|item| item.name.as_str()).collect();
    match_list(query, &names)
        .into_iter()
        .filter_map(|hit| {
            items.get(hit.index).map(|item| MenuItem {
                marks: hit.indices,
                ..item.clone()
            })
        })
        .collect()
}

#[cfg(test)]
mod tests;

/// A point in the window as the rect a context menu is placed against.
pub fn point_rect(at: dioxus::html::geometry::ClientPoint) -> Rect {
    Rect {
        origin: Point {
            x: Px(at.x as f32),
            y: Px(at.y as f32),
        },
        size: Size {
            width: Px(0.0),
            height: Px(0.0),
        },
    }
}
