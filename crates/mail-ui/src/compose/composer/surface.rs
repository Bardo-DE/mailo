//! The message body: the UI kit's `EditSurface` as `.c-body` itself, holding the paragraphs
//! `render.rs` draws, with the page's own caret and selection over them.
//!
//! The surface owns the focus and the IME and hands over input; it never edits text and never
//! draws a caret. Each input goes, in order:
//!
//! 1. through `body::key_taken`: an open menu's arrows,
//!    Enter and Escape, and the editor's actions (bold, italic, underline, undo, redo…);
//! 2. through [`adapt::asked`], to an editor event, a caret move or a clipboard gesture;
//! 3. an editor event into `wire::hear`: the IME rule, the
//!    page's own selection as the range, the `/` and `@` menus following.
//!
//! The caret and the selection are the page's (`Page::session.caret`, `Page::selection`), and
//! are drawn in the frame that draws the text they follow: the UI kit's `use_caret_rect` and
//! `use_selection_rects` have the window publish their boxes between layout and paint. The boxes
//! are the surface's; the marks layers are placed from `.c-edit`'s corner (where the floats are
//! placed too), which `.c-body`'s gutter puts left of the surface's, so each box is moved by the
//! surface's place in that corner ([`Place`], read once the layout settles). The selection, the
//! caret and the IME's preedit are in a layer after the surface, over its text: the selection's
//! fill is translucent, and under the text a code block's ground would hide it. The caret is drawn at its
//! rect as given, `--caret-w` wide. The caret's rect in the window is also where the IME's
//! candidate window goes and where the `/` and `@` menus float (`Marks::at`).
//!
//! Spelling is the UI kit's: the surface checks, marks and offers suggestions itself (`spell.rs` says
//! with which checker). The page hands it the setting, its caret, so the word being typed waits
//! until the caret leaves it, and takes a picked suggestion back as one editor edit.

use crate::compose::css;
use std::cell::Cell;
use std::rc::Rc;
use ui_components::prelude::*;

use dioxus::prelude::*;
use keymap::StandardAction;
use ui_components::edit::caret::use_caret_rect;
use ui_components::edit::handle::{EditHandle, Page as Paging, use_edit_handle};
use ui_components::edit::input::{Composition, EditInput};
use ui_components::edit::pointer::{EditFocus, EditPointer};
use ui_components::edit::selection::use_selection_rects;
use ui_components::host::found::Found;
use ui_components::host::measure::Measured;
use ui_components::host::position::{TextPosition, TextRange};
use ui_components::host::reveal::reveal;
use ui_components::root::common::Common;
use ui_components::root::pass_through::ExtraClass;
use ui_components::spell::marks::SpellReplace;

use super::adapt::{self, Asked, Reach, Step};
use super::body::{key_taken, now_ms};
use super::desk::Desk;
use super::float::{self, suggest_mention};
use super::page::{Page, PageKind};
use super::render;
use super::wire::{self, Heard};
use mail_logic::editor::{Caret, Doc, InputEvent, Pos, Range};
use mail_ui_kit::actions;
use mail_ui_kit::host::Host;
use mail_ui_kit::view::Shell;

/// Frames a read of the surface's place waits for the document to be laid out and free.
const TRIES: usize = 24;

/// About the format bar's width on one row: in a box narrower than this it takes the whole width,
/// and wraps.
const BAR: f32 = 480.0;

/// Gap between the caret and a float below it, and between a selection and the bubble above it.
const GAP: f32 = 6.0;

/// The caret and the selection as the surface last measured them.
#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct Marks {
    /// The caret in the window's coordinates: where the IME's candidates and the menus go.
    pub at: Option<Rect>,
    /// The caret from the marks' corner.
    pub caret: Option<Rect>,
    /// The selection's boxes from the marks' corner, one per line and one per object.
    pub selection: Vec<Rect>,
    /// From the marks' corner to the surface's right edge: what a bubble over a selection on
    /// the right half is placed from.
    pub width: f32,
}

impl Marks {
    /// A float's place under the caret, as `.c-float`'s inline style.
    pub(super) fn below_caret(&self) -> Option<String> {
        let caret = self.caret?;
        Some(format!(
            "left:{:.1}px;top:{:.1}px",
            caret.origin.x.0,
            caret.origin.y.0 + caret.size.height.0 + GAP
        ))
    }

    /// The bubble's place, above the selection's first line, as its inline style: from its
    /// start, or, for a selection that starts on the right half (right-aligned text), from its
    /// end, so the bar stays in the box. Its `bottom` is a share of the box's height less the
    /// selection's place in it, so the layout keeps it there however tall the box is.
    pub(super) fn above_selection(&self) -> Option<String> {
        let first = self.selection.first()?;
        let from_top = first.origin.y.0 - GAP;
        let bottom = format!("calc(100% - {from_top:.1}px)");
        if self.width > 0.0 && self.width < BAR {
            return Some(format!("left:0;top:auto;bottom:{bottom}"));
        }
        if self.width > 0.0 && first.origin.x.0 > self.width / 2.0 {
            let right = (self.width - first.origin.x.0 - first.size.width.0).max(0.0);
            return Some(format!(
                "left:auto;right:{right:.1}px;top:auto;bottom:{bottom}"
            ));
        }
        Some(format!(
            "left:{:.1}px;top:auto;bottom:{bottom}",
            first.origin.x.0
        ))
    }
}

/// Where the surface sits in the box its marks are placed from (`.c-edit`), read from the last
/// layout. The caret and the selection move with every key, and come from the frame phase; this
/// moves only when the page does, so a read a frame late is in time.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Place {
    /// The surface's corner in the window.
    surface: Point,
    /// The surface's corner from the marks' corner.
    offset: Point,
    /// From the marks' corner to the surface's right edge, which is the box's.
    width: f32,
}

impl Place {
    /// `rect`, given from the surface's corner, from the marks' corner.
    fn inside(&self, rect: Rect) -> Rect {
        Rect {
            origin: Point {
                x: Px(rect.origin.x.0 + self.offset.x.0),
                y: Px(rect.origin.y.0 + self.offset.y.0),
            },
            size: rect.size,
        }
    }

    /// `rect`, given from the surface's corner, in the window.
    fn in_window(&self, rect: Rect) -> Rect {
        Rect {
            origin: Point {
                x: Px(rect.origin.x.0 + self.surface.x.0),
                y: Px(rect.origin.y.0 + self.surface.y.0),
            },
            size: rect.size,
        }
    }
}

/// A box's inline style inside the marks layer.
fn boxed(rect: &Rect) -> String {
    format!(
        "left:{:.2}px;top:{:.2}px;width:{:.2}px;height:{:.2}px",
        rect.origin.x.0, rect.origin.y.0, rect.size.width.0, rect.size.height.0
    )
}

#[component]
pub(super) fn Surface(
    page: Signal<Page>,
    shell: Signal<Shell>,
    on_attach: EventHandler<()>,
    class: &'static str,
    marks: Signal<Marks>,
    focus: Signal<EditFocus>,
    /// What an input method is composing over the text, shown before it is in the document.
    preedit: Signal<Option<String>>,
) -> Element {
    let handle = use_edit_handle();
    let window_keys = use_keys();
    // A reply, or an addressed message, opens with the keyboard in its body
    // (`super::opening`). Once, after the surface has mounted: the page is peeked, not read.
    use_effect(move || {
        if super::opening(&page.peek()) == super::Opening::Body {
            handle.focus();
        }
    });
    // Set while the surface hands over a key the menus or a chord took, so the key goes no
    // further (Escape closes the menu, it does not also park the draft).
    let taken = use_hook(|| Rc::new(Cell::new(false)));
    // Set while the surface hands over a paste, so the paste chord that brought one does not
    // also read a picture off the clipboard.
    let pasted = use_hook(|| Rc::new(Cell::new(false)));
    // The selection's layer: its corner is the one every mark and float is placed from.
    let mut corner = use_signal(|| None::<Rc<MountedData>>);
    // The caret and the selection, from the surface's corner, as the frame being drawn lays the
    // text out.
    let wants = wanted(&page.read());
    let caret_box = use_caret_rect(handle, Some(wants.caret));
    let selection_boxes = use_selection_rects(handle, wants.range);
    // The surface's place, read again whenever the marks move: the text may have grown it.
    let place = use_signal(|| None::<Place>);
    use_effect(move || {
        drop(caret_box.read());
        drop(selection_boxes.read());
        spawn(settle(handle, corner, place));
    });
    // What the view follows: the caret's own place, drawn or not.
    let mut at_caret_mark = use_signal(|| None::<Rc<MountedData>>);
    let follow = Follow {
        mark: at_caret_mark,
        asked: use_hook(|| CopyValue::new(0)),
    };
    // The floats and the bubble follow the marks, a frame behind is soon enough for them.
    use_effect(move || {
        let measured = marks_of(place(), caret_box(), &selection_boxes.read());
        if *marks.peek() != measured {
            marks.set(measured);
        }
    });

    // Spelling: the UI kit checks and marks; the word at the caret stays unmarked while it is typed.
    let spell = super::spell::spell_of(
        try_use_context::<Desk>()
            .map(|desk| (desk.spelling)())
            .unwrap_or_default(),
    );
    let at_caret = {
        let read = page.read();
        adapt::text_position(&read.session.doc, read.session.caret.pos)
    };
    let shown = marks_of(place(), caret_box(), &selection_boxes.read());
    let showing = preedit.read().clone();
    let caret = shown
        .caret
        .filter(|_| focus() == EditFocus::In && shown.selection.is_empty() && showing.is_none());
    let keys = Rc::clone(&taken);
    let handed = Rc::clone(&pasted);
    rsx! {
        div {
            class: css::c_surface,
            onkeydown: move |event: KeyboardEvent| {
                if keys.replace(false) {
                    event.prevent_default();
                    event.stop_propagation();
                } else if !handed.replace(false)
                    && actions::heard_key(window_keys, &event.key(), event.modifiers(), true)
                        == Some(actions::Heard::Standard(StandardAction::Paste))
                {
                    // The paste chord, and the surface had nothing to paste: the clipboard holds
                    // no text, and may hold a picture (`mail_ui_kit::pasted_image`).
                    mail_ui_kit::pasted_image::read(move |png| {
                        spawn(super::attach::paste_image(page, png));
                    });
                }
            },
            EditSurface {
                common: Common {
                    aria_label: Some("Message".to_owned()),
                    extra_class: ExtraClass::parse(class).ok(),
                    ..Common::default()
                },
                handle,
                ime_area: shown.at,
                on_input: move |input: EditInput| {
                    if matches!(input, EditInput::Paste(_)) {
                        pasted.set(true);
                    }
                    let typing = Typing {
                        page,
                        shell,
                        keys: window_keys,
                        on_attach,
                        follow,
                    };
                    heard(typing, handle, preedit, &taken, input);
                },
                on_pointer: move |pointer: EditPointer| pointed(page, &pointer),
                on_focus: move |now: EditFocus| {
                    let mut focus = focus;
                    focus.set(now);
                },
                spell,
                caret: Some(at_caret),
                on_replace: move |replace: SpellReplace| replaced(page, replace),
                {render::body(page)}
            }
            // Over the text: the selection, the caret, and what the IME is composing, at the
            // caret. Under it, a code block's or a picture's own ground would hide the selection.
            div { class: css::c_marks, aria_hidden: "true",
                onmounted: move |event| corner.set(Some(event.data())),
                for (index, rect) in shown.selection.iter().enumerate() {
                    div { key: "{index}", class: css::c_sel, style: boxed(rect) }
                }
                div {
                    class: css::c_at,
                    style: shown.caret.as_ref().map(boxed).unwrap_or_default(),
                    onmounted: move |event| at_caret_mark.set(Some(event.data())),
                }
                if let Some(rect) = caret {
                    // At its rect as given: `--caret-w` wide, whole device pixels.
                    div { class: css::c_caret, style: boxed(&rect) }
                }
                if let (Some(text), Some(rect)) = (showing, shown.caret) {
                    span {
                        class: css::c_preedit,
                        style: "left:{rect.origin.x.0:.2}px;top:{rect.origin.y.0:.2}px;line-height:{rect.size.height.0:.2}px",
                        "{text}"
                    }
                }
            }
        }
    }
}

/// What scrolls the body: a message's own column, or the reader a reply is written under.
fn scroller_of(page: &Page) -> &'static str {
    if page.kind == PageKind::Reply {
        ".reader-body"
    } else {
        ".cpage .c-scroll"
    }
}

/// An inline reply's foot: typing grows the reply, and Send is kept in view under it.
fn foot_of(page: &Page) -> Option<&'static str> {
    (page.kind == PageKind::Reply).then_some(".inline-reply .c-foot")
}

/// Whether the line at `caret` and everything down to `foot`'s end fit in `view` at once: a
/// quoted original under the line is in the way only while the two are a view apart.
fn in_one_view(view: &MountedData, caret: &MountedData, foot: &MountedData) -> bool {
    let host = use_document_host();
    let at = |element: &MountedData| match host.geometry().measure(element) {
        Measured::At(rect) => Some(rect),
        Measured::Busy | Measured::Unknown => None,
    };
    matches!(
        (at(view), at(caret), at(foot)),
        (Some(view), Some(caret), Some(foot))
            if foot.origin.y.0 + foot.size.height.0 - caret.origin.y.0 <= view.size.height.0
    )
}

/// The view coming to the caret, after what a person does at the keyboard: not after what only
/// moves the caret's box, as a resize or Select All does, so a view wheeled away stays there.
#[derive(Clone, Copy)]
struct Follow {
    mark: Signal<Option<Rc<MountedData>>>,
    /// Which asking is the latest: key repeat scrolls once, for the last key.
    asked: CopyValue<u64>,
}

impl Follow {
    /// Scroll to the caret, two frames on: the caret's box comes from the frame that lays the new
    /// text out, the mark is drawn in the next, and laid out in the one after.
    fn ask(self, page: Signal<Page>) {
        let Self { mark, mut asked } = self;
        let turn = asked() + 1;
        asked.set(turn);
        let view = scroller_of(&page.peek());
        let foot = foot_of(&page.peek());
        spawn(async move {
            base_machine::time::clock::sleep(base_machine::time::FRAME_TICK * 2).await;
            let Some(item) = mark.peek().clone().filter(|_| asked() == turn) else {
                return;
            };
            let host = use_document_host();
            if let Found::Element(view) = host.geometry().find(view) {
                // The foot first, then the caret, which stays in view whatever the foot needs.
                if let Some(foot) = foot
                    && let Found::Element(foot) = host.geometry().find(foot)
                    && in_one_view(&view, &item, &foot)
                {
                    reveal(&view, &foot).await;
                }
                reveal(&view, &item).await;
            }
        });
    }
}

/// Read the surface's place once the layout is settled: `None` while the document is busy or not
/// laid out, so the read waits a frame and tries again.
async fn settle(
    handle: EditHandle,
    corner: Signal<Option<Rc<MountedData>>>,
    mut place: Signal<Option<Place>>,
) {
    for _ in 0..TRIES {
        base_machine::time::clock::sleep(base_machine::time::FRAME_TICK).await;
        let Some(read) = corner
            .try_peek()
            .ok()
            .and_then(|corner| corner.as_deref().and_then(|layer| place_of(handle, layer)))
        else {
            continue;
        };
        if *place.peek() != Some(read) {
            place.set(Some(read));
        }
        return;
    }
}

/// Where the page wants its marks: the caret, and the selection when there is one.
struct Wanted {
    caret: TextPosition,
    range: Option<TextRange>,
}

fn wanted(page: &Page) -> Wanted {
    let doc = &page.session.doc;
    Wanted {
        caret: adapt::text_position(doc, page.session.caret.pos),
        range: page.selection.map(|range| TextRange {
            anchor: adapt::text_position(doc, range.start),
            focus: adapt::text_position(doc, range.end),
        }),
    }
}

/// The surface's place from `layer`'s corner: the corner of the box the marks and the floats
/// are placed in. `.c-body` hangs its gutter outside that box (its negative margin), so the
/// surface's own corner is not it.
fn place_of(handle: EditHandle, layer: &MountedData) -> Option<Place> {
    let host = use_document_host();
    let origin = match host.geometry().measure(layer) {
        Measured::At(rect) => rect.origin,
        Measured::Busy | Measured::Unknown => return None,
    };
    let bounds = handle.bounds().found()?;
    Some(Place {
        surface: bounds.origin,
        offset: Point {
            x: Px(bounds.origin.x.0 - origin.x.0),
            y: Px(bounds.origin.y.0 - origin.y.0),
        },
        width: bounds.origin.x.0 + bounds.size.width.0 - origin.x.0,
    })
}

/// The marks, from the boxes the frame phase gave and the surface's place: none until both are in.
fn marks_of(place: Option<Place>, caret: Option<Rect>, selection: &[Rect]) -> Marks {
    let Some(place) = place else {
        return Marks::default();
    };
    Marks {
        at: caret.map(|rect| place.in_window(rect)),
        caret: caret.map(|rect| place.inside(rect)),
        selection: selection.iter().map(|rect| place.inside(*rect)).collect(),
        width: place.width,
    }
}

/// What an input at the surface acts on: the page, the shell around it, the window's keys, and
/// what the Attach key does.
#[derive(Clone, Copy)]
struct Typing {
    page: Signal<Page>,
    shell: Signal<Shell>,
    keys: Keys,
    on_attach: EventHandler<()>,
    follow: Follow,
}

/// One input from the surface.
fn heard(
    typing: Typing,
    handle: EditHandle,
    mut preedit: Signal<Option<String>>,
    taken: &Cell<bool>,
    input: EditInput,
) {
    let Typing {
        page,
        shell,
        keys,
        on_attach,
        follow,
    } = typing;
    // What a key asks of the window, in a text field: the actions the editor answers, and
    // select all, which the keymap names and the editor core has no key for.
    let mut said = None;
    if let EditInput::Key(key) = &input {
        said = actions::heard_key(keys, &key.key, key.modifiers, true);
        let shifted = key.modifiers.contains(Modifiers::SHIFT);
        if key_taken(page, shell, on_attach, &key.key.to_string(), shifted, said) {
            taken.set(true);
            follow.ask(page);
            return;
        }
    }
    match &input {
        EditInput::Composition(Composition::Update { text, .. }) => {
            preedit.set(Some(text.clone()).filter(|text| !text.is_empty()));
        }
        EditInput::Composition(_) => preedit.set(None),
        _ => {}
    }
    let select_all = said == Some(actions::Heard::Standard(StandardAction::SelectAll));
    let asked = if select_all {
        Asked::SelectAll
    } else {
        adapt::asked(&input, keys.platform())
    };
    match asked {
        Asked::Edit(event) => {
            edit(page, event);
            follow.ask(page);
        }
        Asked::Move(step, reach) => {
            move_caret(page, handle, step, reach);
            follow.ask(page);
        }
        Asked::SelectAll => {
            let (start, end) = {
                let read = page.peek();
                let doc = &read.session.doc;
                (
                    adapt::step(doc, Pos::new(0, 0), Step::DocStart),
                    adapt::step(doc, Pos::new(0, 0), Step::DocEnd),
                )
            };
            select(page, start, end);
        }
        Asked::Copy => {
            copy(page);
        }
        Asked::Cut => {
            if copy(page) {
                edit(
                    page,
                    InputEvent::new("deleteByCut", None, Vec::new(), false),
                );
            }
        }
        Asked::Nothing => {}
    }
}

/// An editor event, handed to the page: on the page's own selection,
/// through the IME rule, and the `@` menu asking the contact book what follows it.
fn edit(mut page: Signal<Page>, event: InputEvent) {
    let client = mail_ui_kit::live::try_client();
    let mut write = page.write();
    let caret = write.session.caret.pos;
    let selection = write.selection.unwrap_or(Range {
        start: caret,
        end: caret,
    });
    let seq = write.wire.seq.wrapping_add(1);
    wire::hear(
        &mut write,
        Heard::Input {
            seq,
            event,
            selection: Some(selection),
        },
        now_ms(),
    );
    drop(write);
    if let Some(client) = client {
        spawn(async move { suggest_mention(page, &client).await });
    }
}

/// A suggestion picked from the spelling menu: the misspelt word, as the UI kit's byte range, replaced
/// by one `insertReplacementText` over the same graphemes, so it is one step for Ctrl Z.
fn replaced(page: Signal<Page>, replace: SpellReplace) {
    let range = {
        let read = page.peek();
        let doc = &read.session.doc;
        match (
            adapt::pos_of(doc, &replace.range.anchor),
            adapt::pos_of(doc, &replace.range.focus),
        ) {
            (Some(start), Some(end)) => Range { start, end }.ordered(),
            _ => return,
        }
    };
    edit(
        page,
        InputEvent::new(
            "insertReplacementText",
            Some(replace.text),
            vec![range],
            false,
        ),
    );
}

/// Where a selection that ends at the caret started: its other end, or the caret itself.
fn anchor_of(page: &Page) -> Pos {
    let caret = page.session.caret.pos;
    match page.selection {
        Some(range) if range.start == caret => range.end,
        Some(range) => range.start,
        None => caret,
    }
}

/// Select from `anchor` to `focus`, the caret at `focus`, with the direction kept. Nothing moves while the IME composes.
fn select(mut page: Signal<Page>, anchor: Pos, focus: Pos) {
    let range = Range {
        start: anchor,
        end: focus,
    };
    let selection = (!range.is_collapsed()).then(|| range.ordered());
    {
        let read = page.peek();
        if read.wire.composing.is_some()
            || (read.selection == selection && read.session.caret.pos == focus)
        {
            return;
        }
    }
    let mut write = page.write();
    write.selection = selection;
    if write.session.caret.pos != focus {
        write.session.caret = Caret::at(focus.node, focus.offset);
    }
    float::after_move(&mut write);
}

/// An arrow, Home or End.
fn move_caret(page: Signal<Page>, handle: EditHandle, step: Step, reach: Reach) {
    let (to, anchor) = {
        let read = page.peek();
        let doc = &read.session.doc;
        let caret = read.session.caret.pos;
        let step = adapt::facing(doc, caret.node, step);
        let to = match (step, read.selection, reach) {
            // A selection collapses to the end the arrow points at, as a browser's does.
            (Step::Left, Some(range), Reach::Collapse) => range.start,
            (Step::Right, Some(range), Reach::Collapse) => range.end,
            (Step::Up | Step::Down | Step::LineStart | Step::LineEnd, _, _) => {
                line_step(handle, doc, caret, step)
            }
            (Step::PageUp, _, _) => page_step(handle, doc, caret, Paging::Up),
            (Step::PageDown, _, _) => page_step(handle, doc, caret, Paging::Down),
            _ => adapt::step(doc, caret, step),
        };
        let anchor = match reach {
            Reach::Extend => anchor_of(&read),
            Reach::Collapse => to,
        };
        (to, anchor)
    };
    select(page, anchor, to);
}

/// A screenful up or down at the caret's x.
fn page_step(handle: EditHandle, doc: &Doc, from: Pos, way: Paging) -> Pos {
    handle
        .page_from(&adapt::text_position(doc, from), way)
        .found()
        .and_then(|at| adapt::pos_of(doc, &at))
        // Geometry that cannot be read leaves the caret where it is, as a line's move does.
        .unwrap_or(from)
}

/// A move over the laid-out lines, through the surface's geometry: the line above or below at
/// the caret's x, or the start or end of the caret's line. Where there is no line above (or
/// below), the document's start (or end); where the geometry cannot be read, the caret stays.
fn line_step(handle: EditHandle, doc: &Doc, from: Pos, step: Step) -> Pos {
    let Some(caret) = handle.caret_rect(&adapt::text_position(doc, from)).found() else {
        return from;
    };
    let x = caret.origin.x.0;
    let middle = caret.origin.y.0 + caret.size.height.0 / 2.0;
    let line = caret.size.height.0.max(1.0);
    let hit = |x: f32, y: f32| {
        handle
            .hit_test(Point { x: Px(x), y: Px(y) })
            .found()
            .and_then(|at| adapt::pos_of(doc, &at))
    };
    let before = |a: Pos, b: Pos| (a.node, a.offset) < (b.node, b.offset);
    match step {
        Step::Up | Step::Down => {
            let up = step == Step::Up;
            // A line and a half, two, three: past a paragraph's margin, or a heading's.
            for lines in [1.0, 1.5, 2.0, 3.0] {
                let y = if up {
                    middle - line * lines
                } else {
                    middle + line * lines
                };
                match hit(x, y) {
                    Some(to) if up && before(to, from) => return to,
                    Some(to) if !up && before(from, to) => return to,
                    _ => {}
                }
            }
            let edge = if up { Step::DocStart } else { Step::DocEnd };
            adapt::step(doc, from, edge)
        }
        Step::LineStart | Step::LineEnd => {
            let Some(bounds) = handle.bounds().found() else {
                return from;
            };
            let x = if step == Step::LineStart {
                bounds.origin.x.0 + 1.0
            } else {
                bounds.origin.x.0 + bounds.size.width.0 - 1.0
            };
            hit(x, middle).unwrap_or(from)
        }
        _ => adapt::step(doc, from, step),
    }
}

/// A press, drag or release over the surface: the caret, a selection from its anchor, a word
/// (double click) or a paragraph (triple). A point over nothing addressable keeps the caret.
fn pointed(page: Signal<Page>, pointer: &EditPointer) {
    let chosen = {
        let read = page.peek();
        adapt::pointer_selection(&read.session.doc, anchor_of(&read), pointer)
    };
    if let Some((anchor, focus)) = chosen {
        select(page, anchor, focus);
    }
}

/// Put the selection's text on the clipboard. `false` when nothing is selected.
fn copy(page: Signal<Page>) -> bool {
    let text = {
        let read = page.peek();
        let Some(range) = read.selection else {
            return false;
        };
        adapt::selected_text(&read.session.doc, range)
    };
    Host::copy(&text);
    true
}
