//! The message body: the UI kit's `EditSurface` (`surface.rs`), the `/`, `@` and `:` menus at the
//! caret, and the selection bubble.
//!
//! Every handler here calls `mail_logic::editor::` through [`super::wire`] and [`super::float`]. The only
//! thing this file decides is which key goes where.

use crate::compose::css;
use dioxus::prelude::*;
use keymap::StandardAction;
use ui_components::base::geometry::placement::{Align, Side};
use ui_components::components::content::label::{Label, LabelRole};
use ui_components::components::controls::button_model::{Bezel, ImagePosition};
use ui_components::components::controls::segmented::Tracking;
use ui_components::components::menus::pop_up_button::PopUpButton;
use ui_components::edit::pointer::EditFocus;
use ui_components::host::measure::{Anchor, MountedRef};
use ui_components::prelude::*;

use super::float::{
    Picked, commit, current_kind, emoji_items, mention_items, pick_mention, pick_slash, pick_turn,
    turn_items,
};
use super::page::{Float, Page};
use super::styling;
use super::templates::{self, TemplateFloat, page_slash_items};
use mail_logic::editor::{InputEvent, Mark, Nest, Node, Op, ParaKind, Presence, Range};
use mail_ui_kit::actions::{Heard, Own};
use mail_ui_kit::common::classed;
use mail_ui_kit::menu::{MenuKey, anchor_at, menu_items, menu_key};
use mail_ui_kit::press::on_primary;
use mail_ui_kit::view::Shell;
use mail_ui_model::copy;

/// Milliseconds on the wall clock, which is what groups typing into undo steps.
pub(crate) fn now_ms() -> u64 {
    u64::try_from(jiff::Timestamp::now().as_millisecond()).unwrap_or(0)
}

/// Today, written out, for `/date`.
fn today_words() -> String {
    jiff::Zoned::now().strftime("%A %-d %B %Y").to_string()
}

/// Whether the body is one empty paragraph of plain text, which is what the hint stands in for.
/// A heading, list item, quote or code block that is empty is already a choice of what to write,
/// and the hint, in body text where a plain paragraph starts, would not fit inside it.
fn hinted(nodes: &[Node]) -> bool {
    matches!(nodes,
        [Node::Para { kind: ParaKind::Paragraph, runs, .. }] if runs.is_empty())
}

#[component]
pub fn Body(page: Signal<Page>, shell: Signal<Shell>, on_attach: EventHandler<()>) -> Element {
    // The body's box, there as long as the body is: what a float hangs from while the surface has
    // no rect for the caret, as after a menu took the keyboard.
    let mut body_box = use_signal(|| None::<MountedRef>);
    // The surface measures the caret and the selection itself.
    let marks = use_signal(super::surface::Marks::default);
    // Whether the surface has the keyboard: the bubble is drawn only then, so a selection left
    // behind in the body puts no bar over the subject or the header lines while one of them is
    // being typed in.
    let focus = use_signal(|| EditFocus::Out);
    // What an input method is composing: the hint gives way to it.
    let preedit = use_signal(|| None::<String>);
    let read = page.read();
    let only_empty = hinted(&read.session.doc.nodes) && preedit.read().is_none();
    let float = read.float.clone();
    // Plain text carries no formatting, so there is none to offer.
    let bar = read.selection.is_some()
        && read.format == mail_ui_model::settings::MessageFormat::Rich
        && (focus() == EditFocus::In
            || matches!(
                read.float,
                Float::Link(_) | Float::Colour | Float::FormatMenu
            ));
    drop(read);
    let editable = rsx! { super::surface::Surface { page, shell, on_attach, class: css::c_body, marks, focus, preedit } };
    // Where the `/` and `@` menus float: the caret's own rect, and the float boxes and the bubble
    // are placed from the surface's measures.
    let (at, below, above) = (
        move || {
            marks
                .read()
                .at
                .map_or_else(|| anchor_at(body_box()), Anchor::Rect)
        },
        marks.read().below_caret(),
        marks.read().above_selection(),
    );
    rsx! {
        div {
            class: css::c_edit,
            onmounted: move |event| body_box.set(Some(MountedRef(event.data()))),
            {editable}
            // The surface draws its own text, so the hint is an element laid over where the
            // first paragraph starts, and lets every press through to the page.
            if only_empty {
                div { class: css::c_hint, {copy::fields::WRITE_OR_SLASH} }
            }
            match float {
                // the UI kit's menus, their cursor the editor's: the caret keeps the keyboard, and
                // the page's keys move `active` and pick with it. A pick is followed by the UI kit's
                // close, which must not undo a float the pick opened (Save as template…).
                // A `/` or `@` that finds nothing draws no menu, and stays open: a Backspace may
                // find something again.
                Float::Slash { active, .. } if !page_slash_items(&page.read()).is_empty() => rsx! {
                    div {
                        class: css::c_float,
                        "data-anchor": "below",
                        style: below.clone(),
                    }
                    Menu::<String> {
                        placement: MenuPlacement::Popup,
                        anchor: at(),
                        items: menu_items("", &page_slash_items(&page.read()), false),
                        onpick: move |key: String| pick(page, on_attach, &key),
                        onclose: move |()| close_float(page),
                        active: MenuCursor::Controlled(Some(active)),
                        on_active: move |to: Option<usize>| {
                            if let Some(to) = to {
                                set_active(page, to);
                            }
                        },
                    }
                },
                Float::Mention { active, .. } if !mention_items(&page.read()).is_empty() => rsx! {
                    div {
                        class: css::c_float,
                        "data-anchor": "below",
                        style: below.clone(),
                    }
                    Menu::<String> {
                        placement: MenuPlacement::Popup,
                        anchor: at(),
                        items: menu_items("Mention, and add to Cc", &mention_items(&page.read()), false),
                        onpick: move |key: String| pick_mention(&mut page.write(), &key),
                        onclose: move |()| close_float(page),
                        active: MenuCursor::Controlled(Some(active)),
                        on_active: move |to: Option<usize>| {
                            if let Some(to) = to {
                                set_active(page, to);
                            }
                        },
                    }
                },
                Float::Emoji { active, .. } => rsx! {
                    div {
                        class: css::c_float,
                        "data-anchor": "below",
                        style: below.clone(),
                    }
                    Menu::<String> {
                        placement: MenuPlacement::Popup,
                        anchor: at(),
                        items: menu_items("Emoji", &emoji_items(&page.read()), false),
                        onpick: move |key: String| super::emoji::pick_typed(page, &key),
                        onclose: move |()| close_float(page),
                        active: MenuCursor::Controlled(Some(active)),
                        on_active: move |to: Option<usize>| {
                            if let Some(to) = to {
                                set_active(page, to);
                            }
                        },
                    }
                },
                // `/` › Emoji…: the picker at the caret. A pick or Esc gives the body its keys back.
                Float::EmojiPicker => rsx! {
                    div {
                        class: css::c_float,
                        "data-anchor": "below",
                        style: below.clone(),
                    }
                    Popover {
                        anchor: at(),
                        placement: Placement::new(Side::Bottom, Align::Start),
                        gap: Px(6.0),
                        onclose: move |()| close_picker(page),
                        super::emoji::Picker { page, on_done: move |()| close_picker(page) }
                    }
                },
                Float::SaveTemplate(_) | Float::Templates { .. } => rsx! {
                    TemplateFloat { page, shell, at: at() }
                },
                _ if bar => rsx! { Bubble { page, place: above } },
                _ => rsx! {},
            }
        }
    }
}

/// The emoji picker closed: the body takes the keyboard back.
fn close_picker(mut page: Signal<Page>) {
    if page.peek().float == Float::EmojiPicker {
        page.write().float = Float::Closed;
    }
    mail_ui_kit::host::Host::focus_next_frame(".c-body");
}

fn pick(mut page: Signal<Page>, on_attach: EventHandler<()>, key: &str) {
    if templates::pick(&mut page.write(), key) {
        // The name field, or the picker's search field, takes the keys once it is there.
        match page.peek().float {
            Float::SaveTemplate(_) => mail_ui_kit::host::Host::focus_after_task(".tpl-name input"),
            Float::EmojiPicker => mail_ui_kit::host::Host::focus_after_task(".em-picker input"),
            _ => {}
        }
        return;
    }
    let picked = pick_slash(&mut page.write(), key, &today_words());
    match picked {
        Picked::Attach => on_attach.call(()),
        Picked::Image => super::attach::choose_image(page),
        Picked::Done => {}
    }
}

/// Whether `key` is the menus' or an action's, and if it is, do it: an open menu's arrows, Enter
/// and Escape, Tab and Shift-Tab in a list item, then the editor's actions: bold, italic,
/// underline, undo and redo (the standard ones, on the platform's own chords), strikethrough,
/// code, link, indentation, quote level, alignment and size. `heard` is what the press asked of
/// the window in a text field (`actions::heard_key`); `shifted` is whether Shift is held. The
/// surface (`surface.rs`) asks this first; a taken key goes no further.
pub(super) fn key_taken(
    mut page: Signal<Page>,
    shell: Signal<Shell>,
    on_attach: EventHandler<()>,
    key: &str,
    shifted: bool,
    heard: Option<Heard>,
) -> bool {
    let float = page.read().float.clone();
    if templates::key(page, shell, key) {
        return true;
    }
    if let Float::Slash { active, .. }
    | Float::Mention { active, .. }
    | Float::Emoji { active, .. } = float
    {
        let items = match float {
            Float::Slash { .. } => page_slash_items(&page.read()),
            Float::Emoji { .. } => emoji_items(&page.read()),
            _ => mention_items(&page.read()),
        };
        let taken = match menu_key(key) {
            // A menu with no rows is not drawn: the keys are the line's.
            Some(MenuKey::Down | MenuKey::Up) if items.is_empty() => false,
            Some(MenuKey::Down) => {
                set_active(page, (active + 1) % items.len().max(1));
                true
            }
            Some(MenuKey::Up) => {
                set_active(page, (active + items.len().max(1) - 1) % items.len().max(1));
                true
            }
            Some(MenuKey::Enter) => {
                let picked = items.get(active);
                match (picked, &float) {
                    (Some(item), Float::Slash { .. }) => pick(page, on_attach, &item.key),
                    (Some(item), Float::Emoji { .. }) => {
                        super::emoji::pick_typed(page, &item.key);
                    }
                    (Some(item), _) => pick_mention(&mut page.write(), &item.key),
                    // Nothing to pick: the menu goes, and Enter is the line's.
                    (None, _) => page.write().float = Float::Closed,
                }
                picked.is_some()
            }
            Some(MenuKey::Escape) => {
                page.write().float = Float::Closed;
                !items.is_empty()
            }
            _ => false,
        };
        if taken {
            return true;
        }
    }
    // Over a selection, Escape takes the selection and its bubble; the next one parks the draft.
    let quiet = page.read().float == Float::Closed;
    if key == "Escape" && quiet && page.read().selection.is_some() {
        page.write().selection = None;
        return true;
    }
    if key == "Tab" && heard.is_none() {
        let nest = if shifted { Nest::Out } else { Nest::In };
        return styling::tab_key(page, nest);
    }
    match heard {
        Some(Heard::Standard(StandardAction::Bold)) => format(page, "formatBold"),
        Some(Heard::Standard(StandardAction::Italic)) => format(page, "formatItalic"),
        Some(Heard::Standard(StandardAction::Underline)) => format(page, "formatUnderline"),
        Some(Heard::Own(Own::Strikethrough)) => format(page, "formatStrikeThrough"),
        Some(Heard::Own(Own::Code)) => code(page),
        // ⌘K is the search bar in the window; in the body it is Link, over a selection.
        Some(Heard::Own(Own::Search)) => {
            let has = page.read().selection.is_some();
            if has {
                open_link(page);
            }
            has
        }
        Some(Heard::Standard(StandardAction::Undo)) => format(page, "historyUndo"),
        Some(Heard::Standard(StandardAction::Redo)) => format(page, "historyRedo"),
        Some(Heard::Own(Own::Indent)) => styling::indentation(page, Nest::In),
        Some(Heard::Own(Own::Outdent)) => styling::indentation(page, Nest::Out),
        Some(Heard::Own(Own::QuoteMore)) => styling::quote_level(page, Nest::In),
        Some(Heard::Own(Own::QuoteLess)) => styling::quote_level(page, Nest::Out),
        Some(Heard::Own(Own::AlignLeft)) => styling::align(page, mail_logic::reader::Align::Left),
        Some(Heard::Own(Own::AlignCenter)) => {
            styling::align(page, mail_logic::reader::Align::Center)
        }
        Some(Heard::Own(Own::AlignRight)) => styling::align(page, mail_logic::reader::Align::Right),
        // ⌘+ and ⌘− are the window's zoom, which its shell answers before the page hears them;
        // where they do reach the body they size the text, as in Apple Mail.
        Some(Heard::Own(Own::TextBigger) | Heard::Standard(StandardAction::Bigger)) => {
            styling::step(page, Nest::In)
        }
        Some(Heard::Own(Own::TextSmaller) | Heard::Standard(StandardAction::Smaller)) => {
            styling::step(page, Nest::Out)
        }
        _ => false,
    }
}

/// the UI kit's menu closed (Esc, a press outside, or after a pick): the `/`, `@` or `:` menu goes,
/// and whatever a pick opened in its place stays.
fn close_float(mut page: Signal<Page>) {
    if matches!(
        page.peek().float,
        Float::Slash { .. } | Float::Mention { .. } | Float::Emoji { .. }
    ) {
        page.write().float = Float::Closed;
    }
}

fn set_active(mut page: Signal<Page>, to: usize) {
    if let Float::Slash { active, .. }
    | Float::Mention { active, .. }
    | Float::Emoji { active, .. } = &mut page.write().float
    {
        *active = to;
    }
}

/// Bold, italic, underline, strike, undo and redo go through the editor as the input events a
/// browser would have sent, so they are recorded and undone exactly like typed ones.
pub fn format(mut page: Signal<Page>, input_type: &str) -> bool {
    let mut write = page.write();
    let ranges: Vec<Range> = write.selection.into_iter().collect();
    let event = InputEvent::new(input_type, None, ranges, false);
    let before = write.session.doc.clone();
    if write.session.handle(&event, now_ms()).is_ok() && write.session.doc != before {
        write.touch();
    }
    true
}

/// Inline code over the selection, or off when it is all code already.
pub fn code(mut page: Signal<Page>) -> bool {
    let Some(range) = page.read().selection else {
        return false;
    };
    let on = if covered(&page.read(), range, Mark::Code) {
        Presence::Off
    } else {
        Presence::On
    };
    let caret = page.read().session.caret;
    let mut write = page.write();
    commit(
        &mut write,
        vec![Op::SetMark {
            range,
            mark: Mark::Code,
            on,
        }],
        caret,
    );
    write.selection = Some(range);
    true
}

/// Whether every paragraph `range` touches carries `mark` wherever it touches. Read-only.
pub fn covered(page: &Page, range: Range, mark: Mark) -> bool {
    let range = range.ordered();
    page.session
        .doc
        .nodes
        .iter()
        .enumerate()
        .take(range.end.node + 1)
        .skip(range.start.node)
        .all(|(index, node)| {
            let Node::Para { runs, .. } = node else {
                return true;
            };
            let from = if index == range.start.node {
                range.start.offset
            } else {
                0
            };
            let to = if index == range.end.node {
                range.end.offset
            } else {
                usize::MAX
            };
            let mut seen = 0usize;
            runs.iter().all(|run| {
                let len = mail_logic::editor::grapheme_len(&run.text);
                let overlaps = seen < to && seen + len > from;
                seen += len;
                !overlaps || run.marks.has(mark)
            })
        })
}

/// The format bar over a selection: Turn into (a pop-up button), the four marks (a the UI kit
/// segmented control that holds any number down), inline code and a link.
#[component]
fn Bubble(page: Signal<Page>, place: Option<String>) -> Element {
    // Why the typed link was not taken, said under the field until it is typed in again.
    let mut wrong = use_signal(|| None::<String>);
    let read = page.read();
    let Some(range) = read.selection else {
        return rsx! {};
    };
    let float = read.float.clone();
    let kind = current_kind(&read);
    let held: Vec<Mark> = [
        Mark::Bold,
        Mark::Italic,
        Mark::Underline,
        Mark::Strike,
        Mark::Code,
    ]
    .into_iter()
    .filter(|mark| covered(&read, range, *mark))
    .collect();
    drop(read);
    // Named alone: the button's face is the kind's name, and a mark before it would widen the bar.
    let turn: Vec<_> = turn_items(kind)
        .into_iter()
        .map(|item| mail_ui_kit::menu::MenuItem {
            tile: mail_ui_kit::menu::Tile::None,
            ..item
        })
        .collect();
    let now = turn
        .iter()
        .find(|item| matches!(item.right, mail_ui_kit::menu::Right::Check(true)))
        .map(|item| item.key.clone());
    let marks = vec![
        // Named, since a segment that is a picture alone says nothing else. gap(the UI kit): a named
        // image-only segment takes no tip yet.
        Choice::new(Mark::Bold, "")
            .with_icon(Icon::Bold)
            .with_name("Bold"),
        Choice::new(Mark::Italic, "")
            .with_icon(Icon::Italic)
            .with_name("Italic"),
        Choice::new(Mark::Underline, "")
            .with_icon(Icon::Underline)
            .with_name("Underline"),
        Choice::new(Mark::Strike, "")
            .with_icon(Icon::Strike)
            .with_name("Strikethrough"),
        Choice::new(Mark::Code, "")
            .with_icon(Icon::Code)
            .with_name("Code"),
    ];
    rsx! {
        div {
            class: css::bubble,
            "data-anchor": "above",
            style: place,
            onmousedown: move |event| event.prevent_default(),
            match float {
                Float::Link(typed) => rsx! {
                    div {
                        "data-bubble": "link",
                        // The bar keeps the keyboard where it is; this field takes a press for
                        // its caret.
                        onmousedown: move |event| event.stop_propagation(),
                        onkeydown: move |event: KeyboardEvent| {
                            let key = event.key().to_string();
                            if key == "Enter" {
                                event.prevent_default();
                                wrong.set(link(page));
                            } else if key == "Escape" {
                                // The field's: it does not go on to park the draft.
                                event.prevent_default();
                                event.stop_propagation();
                                wrong.set(None);
                                page.write().float = Float::Closed;
                                mail_ui_kit::host::Host::focus_next_frame(".c-body");
                            }
                        },
                        TextField {
                            label: copy::fields::PASTE_A_LINK.to_owned(),
                            bezeled: false,
                            placeholder: copy::fields::PASTE_A_LINK.to_owned(),
                            value: typed,
                            common: classed(css::link_field),
                            oninput: move |value: String| {
                                wrong.set(None);
                                page.write().float = Float::Link(value);
                            },
                        }
                        if let Some(why) = wrong() {
                            Label { text: why, role: LabelRole::Secondary }
                        }
                    }
                },
                Float::Colour => rsx! { styling::Swatches { page } },
                // The bar acts on a press and leaves the keyboard in the body, as a Mac format
                // bar does: Bold, then Ctrl-I, italicises the same words.
                _ => rsx! { FocusOnPressScope { refuses: true,
                    PopUpButton::<String> {
                        items: menu_items("", &turn, false),
                        value: now,
                        title: "Text".to_owned(),
                        on_open_change: move |to: bool| styling::menu_shown(page, to),
                        onpick: move |key: String| pick_turn(&mut page.write(), &key),
                    }
                    SegmentedControl::<Mark> {
                        label: "Text style".to_owned(),
                        choices: marks,
                        tracking: Tracking::SelectAny(held),
                        onchange: move |mark: Mark| match mark {
                            Mark::Code => {
                                code(page);
                            }
                            Mark::Bold | Mark::Italic | Mark::Underline | Mark::Strike => {
                                format(page, mark_command(mark));
                            }
                        },
                    }
                    Button {
                        bezel: Bezel::Toolbar,
                        label: "Link",
                        title: "Link".to_owned(),
                        title_shortcut: mail_ui_kit::actions::tip_own(Own::Search),
                        icon: Icon::Link,
                        image: ImagePosition::Only,
                        onclick: on_primary(move || open_link(page)),
                    }
                    styling::Controls { page }
                } },
            }
        }
    }
}

/// The bubble's link field opens holding the link the selection has, and takes the keyboard, so
/// what is typed goes to it and not over the selection.
fn open_link(mut page: Signal<Page>) {
    let now = linked(&page.read()).map_or_else(String::new, |url| url.as_str().to_owned());
    page.write().float = Float::Link(now);
    mail_ui_kit::host::Host::focus_next_frame("[*|data-bubble=link] input");
}

/// The first link on the selected text.
fn linked(page: &Page) -> Option<mail_logic::reader::SafeUrl> {
    let range = page.selection?.ordered();
    page.session
        .doc
        .nodes
        .iter()
        .enumerate()
        .take(range.end.node + 1)
        .skip(range.start.node)
        .find_map(|(index, node)| {
            let Node::Para { runs, .. } = node else {
                return None;
            };
            let from = if index == range.start.node {
                range.start.offset
            } else {
                0
            };
            let to = if index == range.end.node {
                range.end.offset
            } else {
                usize::MAX
            };
            let mut seen = 0usize;
            runs.iter().find_map(|run| {
                let len = mail_logic::editor::grapheme_len(&run.text);
                let overlaps = seen < to && seen + len > from;
                seen += len;
                overlaps.then(|| run.marks.link.clone()).flatten()
            })
        })
}

/// The editor command a mark's segment runs.
fn mark_command(mark: Mark) -> &'static str {
    match mark {
        Mark::Bold => "formatBold",
        Mark::Italic => "formatItalic",
        Mark::Underline => "formatUnderline",
        Mark::Strike => "formatStrikeThrough",
        Mark::Code => "formatCode",
    }
}

/// The typed link over the selection, or with nothing typed the selection's link taken off. Only
/// `http`, `https` and `mailto` are links; why a text is not one is returned.
fn link(mut page: Signal<Page>) -> Option<String> {
    let (range, typed) = {
        let read = page.read();
        match (&read.selection, &read.float) {
            (Some(range), Float::Link(typed)) => (*range, typed.trim().to_owned()),
            _ => return None,
        }
    };
    let url = if typed.is_empty() {
        None
    } else {
        match typed.parse::<mail_logic::reader::SafeUrl>() {
            Ok(url) => Some(url),
            Err(_) => return Some(copy::errors::not_a_link(&typed)),
        }
    };
    let caret = page.read().session.caret;
    let mut write = page.write();
    commit(&mut write, vec![Op::SetLink { range, url }], caret);
    write.float = Float::Closed;
    // The field goes with the float: the body takes the keyboard back, and the bar with it.
    mail_ui_kit::host::Host::focus_next_frame(".c-body");
    None
}
