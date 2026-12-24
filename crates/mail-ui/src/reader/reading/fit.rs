//! How a message's page is fitted to its frame: no wider than the frame, and, for an earlier
//! message, as tall as what it holds, as Mail draws every message of a conversation in full: the
//! page scrolls, never a box inside it.
//!
//! A page a sender laid out wider than the pane is drawn smaller to fit it, as Mail does,
//! rather than cut at its right edge. It is drawn at the reader's text size (`reading.text_zoom`,
//! ⌘+ and ⌘−) by the same zoom, so a larger size makes a page larger only until it fills its
//! frame.
//!
//! A fit is one step on the frame's document as it stands, reached through the frame's node on
//! Blitz (`NodeHandle`): the page is laid out at the text size, whatever it was drawn at, so
//! what it needs is measured free of the last fit, then laid out at what follows from that
//! ([`fit`]). So it can be made again at any time, and is whenever something that bears on it
//! changes (`blocks::Sandbox`): the frame's width, the text size, a quote opened, a picture
//! arriving.
//!
//! The zoom is set on the document already in the frame, which restyles it, rather than written
//! into a new one, which Blitz would parse, lay out and load the pictures of again. What a page
//! was fitted to is kept for the next time it opens ([`remembered`]), so it opens at that.

use blitz_dom::{BaseDocument, LocalName, Namespace, QualName};
use dioxus_native_dom::NodeHandle;

use super::subdoc;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};

/// The content height of `doc`, in the frame's CSS pixels, as it is laid out.
fn content_height(doc: &BaseDocument) -> Option<f32> {
    let root = doc.root_element();
    // The content's extent leaves out the body's own margins; the root's box holds them. Short of
    // either, the frame keeps a few pixels of range of its own, and a wheel burst that starts over
    // it stays with it instead of moving the reader.
    let layout = root.final_layout();
    let height = layout
        .scrollable_overflow_rect
        .bottom()
        .max(layout.size.height);
    (height > 0.0).then_some(height.ceil())
}

/// How many pages' fits are kept: a few bytes each, the one least lately opened let go first.
const KEPT: usize = 500;

/// A page (its document's fingerprint) at a text size (in thousandths).
type Fit = (u64, u32);

/// The fits pages were last drawn at, the one least lately used first.
#[derive(Default)]
struct Fitted {
    kept: HashMap<Fit, Drawn>,
    order: VecDeque<Fit>,
}

impl Fitted {
    fn get(&mut self, fit: Fit) -> Option<Drawn> {
        let kept = self.kept.get(&fit).copied()?;
        self.used(fit);
        Some(kept)
    }

    fn keep(&mut self, fit: Fit, kept: Drawn) {
        if self.kept.insert(fit, kept).is_some() {
            self.used(fit);
        } else {
            self.order.push_back(fit);
        }
        while self.order.len() > KEPT {
            if let Some(oldest) = self.order.pop_front() {
                self.kept.remove(&oldest);
            }
        }
    }

    /// Move `fit` to the back, the last to be let go.
    fn used(&mut self, fit: Fit) {
        if let Some(at) = self.order.iter().position(|was| *was == fit) {
            self.order.remove(at);
            self.order.push_back(fit);
        }
    }
}

thread_local! {
    static FITTED: RefCell<Fitted> = RefCell::default();
}

fn fit_of(page: u64, text: f32) -> Fit {
    // A text size is a step of a few, never negative.
    (page, (text * 1000.0).round() as u32)
}

/// How `page` was last drawn at the text size `text`, if it has been fitted since mailo opened.
pub(super) fn remembered(page: u64, text: f32) -> Option<Drawn> {
    FITTED.with(|fitted| fitted.borrow_mut().get(fit_of(page, text)))
}

pub(super) fn remember(page: u64, text: f32, drawn: Drawn) {
    FITTED.with(|fitted| fitted.borrow_mut().keep(fit_of(page, text), drawn));
}

/// How a page opens at the text size `text`: as it was kept, or at the text size.
pub(super) fn opening(kept: Option<Drawn>, text: f32) -> Drawn {
    kept.unwrap_or(Drawn {
        zoom: text,
        relaxed: false,
    })
}

/// The least a message is shrunk to: past this its words are too small to read, and the
/// frame scrolls sideways over what is left instead.
const LEAST: f32 = 0.4;

/// How a frame's document is drawn: at `zoom`, with its lone table cells let go of their `width`
/// when `relaxed` ([`RELAXED`]).
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Drawn {
    pub zoom: f32,
    pub relaxed: bool,
}

/// What a browser does with a cell that is alone in its row and wider than the room its table
/// has: its `width` is a wish, so the table is as wide as the room, not as the wish. Blitz holds
/// the column to it, and a `<td width="960">` round a 480 px message pushes the message off
/// centre and past the frame's edge. In every frame's document ([`zoomed`]), and in force only
/// while its root carries [`LET_GO`], which a fit puts there when such widths are what makes the
/// page wider than its frame ([`decide`]), so a table a sender sized to a wide pane with a cell
/// is not narrowed to what that cell holds. It weighs what `td:only-child` alone does.
const RELAXED: &str = ":where(:root[data-mailo-relaxed='']) :is(td,th):only-child{width:auto}";

/// The attribute of the root element under which [`RELAXED`] holds.
const LET_GO: &str = "data-mailo-relaxed";

/// What a fit came to.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Measured {
    pub drawn: Drawn,
    /// How tall the page is, for a frame that is as tall as what it holds.
    pub height: Option<f32>,
}

/// Fit the page in `handle`'s frame to the frame as it is now, for a person who asked for its
/// text at `text` (the reader's text size, 1 for its own): at `text`, unless the page would then
/// be wider than the frame (a newsletter laid out for 800 px, its tables and pictures fixed at
/// that width, in a narrower pane), when it is the frame's width over the page's own. When the
/// width is a cell's wish rather than what the page holds, the cells let go of it instead
/// ([`RELAXED`]). A `plain` message wraps to any width, and is only drawn at `text`. With `tall`,
/// the height the frame should have. `None` while the frame has no width, or no document.
///
/// Every step is made here and now, the document laid out again after each, so nothing is read
/// that an earlier fit left behind. A `tall` frame's page is measured against a viewport one
/// pixel high, so a page that fills its viewport (`html { height: 100% }`) measures what it
/// holds, not the height it was last given.
pub(super) fn fit(handle: &NodeHandle, text: f32, plain: bool, tall: bool) -> Option<Measured> {
    let (size, window) = {
        let doc = handle.try_doc()?;
        let size = doc.get_node(handle.node_id())?.final_layout().size;
        (size, doc.viewport().clone())
    };
    if size.width <= 0.0 {
        return None;
    }
    let scale = window.scale();
    let whole = ((size.width * scale) as u32, (size.height * scale) as u32);
    let seen = (whole.0, if tall { scale.ceil() as u32 } else { whole.1 });
    subdoc::in_frame(handle, |doc| {
        let scroll = doc.viewport_scroll();
        let look = |doc: &mut BaseDocument, size: (u32, u32)| {
            let mut viewport = doc.viewport_mut();
            viewport.hidpi_scale = window.hidpi_scale;
            viewport.zoom = window.zoom;
            viewport.color_scheme = window.color_scheme;
            viewport.window_size = size;
        };
        look(doc, seen);
        let mut drawn = Drawn {
            zoom: text,
            relaxed: false,
        };
        lay(doc, drawn);
        if !plain {
            // Twice at most: the second time with the cells let go.
            for _ in 0..2 {
                let Some((boxes, held, zoom)) = measured(doc) else {
                    break;
                };
                let next = decide(boxes / zoom, held / zoom, size.width, text, drawn);
                let again = next.relaxed != drawn.relaxed;
                drawn = next;
                lay(doc, drawn);
                if !again {
                    break;
                }
            }
        }
        let height = if tall { content_height(doc) } else { None };
        look(doc, whole);
        doc.resolve_at_frame_time();
        doc.set_viewport_scroll(scroll);
        Measured { drawn, height }
    })
}

/// Draw `doc` as `drawn`, by its root element's own style and attribute, and lay it out.
fn lay(doc: &mut BaseDocument, drawn: Drawn) {
    let root = doc.root_element().id;
    let name = QualName::new(None, Namespace::from(""), LocalName::from(LET_GO));
    if drawn.relaxed {
        doc.mutate().set_attribute(root, name, "");
    } else {
        doc.mutate().clear_attribute(root, name);
    }
    doc.set_style_property(root, "zoom", &format!("{:.3}", drawn.zoom));
    doc.resolve_at_frame_time();
}

/// [`laid_width`] of `doc`, with the zoom it is drawn at (which a sender's `!important` may hold
/// at its own).
fn measured(doc: &BaseDocument) -> Option<(f32, f32, f32)> {
    let (boxes, held) = laid_width(doc)?;
    let zoom = doc.root_element().primary_styles()?.effective_zoom.value();
    (zoom > 0.0).then_some((boxes, held, zoom))
}

/// [`fit`]'s choice, from the widest box of the page (`boxes`) and the widest of what it holds
/// (`held`, which leaves out the cells and tables sized by a wish), both in the page's own pixels.
fn decide(boxes: f32, held: f32, width: f32, text: f32, now: Drawn) -> Drawn {
    if !now.relaxed && boxes * text > width + 1.0 && held < boxes - 1.0 {
        // Lay it out again with the cells let go before judging its width.
        return Drawn {
            zoom: text,
            relaxed: true,
        };
    }
    Drawn {
        zoom: fitted(boxes, width, text),
        relaxed: now.relaxed,
    }
}

/// The zoom a document `own` pixels wide is drawn at in a frame `width` wide, its text asked for
/// at `text`: `text` while that fits, else what fits, but never under [`LEAST`].
fn fitted(own: f32, width: f32, text: f32) -> f32 {
    if own * text > width + 1.0 {
        (width / own).max(LEAST).min(text)
    } else {
        text
    }
}

/// How wide `doc` is laid out, in its pixels as drawn, as its widest box and as the widest of
/// what it holds ([`is_sized`] leaves out the boxes a wish sizes): its widest box inside the frame's inset
/// (`mail_core::client::testing::core::message`'s `mailo-inset`, the one element of `<body>`), and the insets of the
/// body and the inset either side; a document with no inset, its widest box under `<body>`. The
/// inset itself is a block as wide as the frame whatever it holds, so it is never the widest.
/// Not where boxes end: Blitz starts a centred box that overflows at an offset that does not
/// shrink with the zoom, where its width does. Read to a bound, as a page could be very large.
fn laid_width(doc: &blitz_dom::BaseDocument) -> Option<(f32, f32)> {
    const BOXES: usize = 20_000;
    let root = doc.root_element();
    let body = child_named(doc, root, "body")?;
    let inset = child_named(doc, body, "div").filter(|div| {
        div.attr(blitz_dom::LocalName::from("class"))
            .is_some_and(|class| {
                class
                    .split_ascii_whitespace()
                    .any(|name| name == "mailo-inset")
            })
    });
    let insets = insets_of(body, true) + inset.map_or(0.0, |inset| insets_of(inset, false));
    let mut widest = 0.0_f32;
    let mut held = 0.0_f32;
    let mut stack: Vec<_> = inset.unwrap_or(body).children.to_vec();
    let mut seen = 0;
    while let Some(id) = stack.pop() {
        seen += 1;
        if seen > BOXES {
            break;
        }
        // Text and comments have no box of their own.
        let Some(node) = doc
            .get_node(id)
            .filter(|node| node.is_element() || node.is_anonymous())
        else {
            continue;
        };
        let wide = node.final_layout().size.width;
        widest = widest.max(wide);
        if is_sized(node) {
            held = held.max(wide);
        }
        stack.extend(node.children.iter().copied());
    }
    Some((widest + insets, held + insets))
}

/// `parent`'s first child element named `name`.
fn child_named<'d>(
    doc: &'d blitz_dom::BaseDocument,
    parent: &blitz_dom::Node,
    name: &str,
) -> Option<&'d blitz_dom::Node> {
    parent
        .children
        .iter()
        .filter_map(|id| doc.get_node(*id))
        .find(|node| {
            node.element_data()
                .is_some_and(|data| &*data.name.local == name)
        })
}

/// Whether `node`'s own width says how wide the page is. A table's cells, rows and sections do not,
/// and neither does a table with no width of its own: a browser sizes such a table to what it holds
/// (at most the room it has) and takes a cell's `width` as a wish, not a floor, so a `<td
/// width="960">` round a 480 px message is no 960 px page. Blitz draws that cell at 960, and its
/// table with it, which is why they are left out here: what they hold is counted instead, and
/// a table with a width of its own (`<table width="800">`, or a stylesheet's) still is.
fn is_sized(node: &blitz_dom::Node) -> bool {
    let Some(name) = node.element_data().map(|data| &*data.name.local) else {
        return true;
    };
    match name {
        "td" | "th" | "tr" | "tbody" | "thead" | "tfoot" | "colgroup" | "col" => false,
        "table" => node
            .primary_styles()
            .is_none_or(|style| !style.get_position().width.is_auto()),
        _ => true,
    }
}

/// `node`'s padding, border and margin, left and right together; a margin the page left `auto`
/// (a body of `margin: 0 auto` and a `max-width`, centred in the frame) is room around it, not
/// width the page needs, so it is left out when `centred` allows.
fn insets_of(node: &blitz_dom::Node, centred: bool) -> f32 {
    let outer = node.final_layout();
    let auto = |left: bool| {
        centred
            && node.primary_styles().is_some_and(|style| {
                let margin = style.get_margin();
                if left {
                    margin.margin_left.is_auto()
                } else {
                    margin.margin_right.is_auto()
                }
            })
    };
    let margin = (if auto(true) { 0.0 } else { outer.margin.left })
        + (if auto(false) { 0.0 } else { outer.margin.right });
    outer.padding.left + outer.padding.right + outer.border.left + outer.border.right + margin
}

/// `html`, the frame's document, as it opens: holding [`RELAXED`], and drawn at `zoom`, its
/// lone cells let go of their widths when `relaxed`.
pub(super) fn zoomed(html: &str, zoom: f32, relaxed: bool) -> String {
    let zoom = if (zoom - 1.0).abs() >= 0.001 {
        format!("html {{ zoom: {zoom:.3}; }} ")
    } else {
        String::new()
    };
    let page = html.replacen(
        "</head>",
        &format!("<style>{zoom}{RELAXED}</style></head>"),
        1,
    );
    if relaxed {
        page.replacen("<html", &format!("<html {LET_GO}"), 1)
    } else {
        page
    }
}

#[cfg(test)]
mod tests {
    use super::{Drawn, Fitted, KEPT, LEAST, RELAXED, decide, fit_of, fitted, zoomed};

    const PAGE: &str =
        "<!DOCTYPE html><html><head><style>p {}</style></head><body><p>Hi</p></body></html>";

    #[test]
    fn a_page_opens_at_its_own_size_or_zoomed_after_its_sheets() {
        let opened = |style: &str| {
            format!(
                "<!DOCTYPE html><html><head><style>p {{}}</style><style>{style}{RELAXED}</style>\
                 </head><body><p>Hi</p></body></html>"
            )
        };
        assert_eq!(zoomed(PAGE, 1.0, false), opened(""));
        assert_eq!(
            zoomed(PAGE, 0.6814, false),
            opened("html { zoom: 0.681; } ")
        );
        assert!(zoomed(PAGE, 1.25, true).contains("<html data-mailo-relaxed><head>"));
    }

    /// The text size a person asked for, unless the page would then be wider than its frame:
    /// then what fits, never under the least.
    #[test]
    fn a_larger_text_grows_a_page_only_until_it_fills_its_frame() {
        // (case, the page's own width, the frame's, the text size, the zoom drawn)
        let cases = [
            ("fits at its size", 500.0, 600.0, 1.0, 1.0),
            ("fits larger", 400.0, 600.0, 1.5, 1.5),
            ("grows to the frame", 500.0, 600.0, 1.5, 1.2),
            ("wider at its size", 800.0, 600.0, 1.0, 0.75),
            ("wider, larger, still fits", 800.0, 600.0, 2.0, 0.75),
            ("smaller text fits", 800.0, 600.0, 0.5, 0.5),
            ("far too wide", 3000.0, 600.0, 1.0, LEAST),
        ];
        for (case, own, width, text, want) in cases {
            let got = fitted(own, width, text);
            assert!((got - want).abs() < 1e-4, "{case}: {got}");
        }
    }

    /// A cell's wish for width, not what the page holds, makes it wider than the frame: its cells
    /// let go of it, and the page is judged again; what the page holds that is wider is shrunk.
    #[test]
    fn a_cell_s_wish_is_let_go_before_the_page_is_shrunk() {
        let fresh = Drawn {
            zoom: 1.0,
            relaxed: false,
        };
        // 964 wide in boxes, 480 in what it holds, in a 700 frame.
        let first = decide(964.0, 480.0, 700.0, 1.0, fresh);
        assert_eq!((first.zoom, first.relaxed), (1.0, true));
        // Laid out again, it is 480: the text size.
        let then = decide(480.0, 480.0, 700.0, 1.0, first);
        assert_eq!((then.zoom, then.relaxed), (1.0, true));
        // Boxes as wide as what they hold (an 800 px table) are shrunk, not let go.
        let wide = decide(836.0, 836.0, 700.0, 1.0, fresh);
        assert!(!wide.relaxed && (wide.zoom - 700.0 / 836.0).abs() < 1e-4);
    }

    #[test]
    fn a_fit_is_kept_per_page_and_text_size_and_the_least_lately_used_let_go() {
        let mut fitted = Fitted::default();
        let wide = Drawn {
            zoom: 0.8,
            relaxed: false,
        };
        fitted.keep(fit_of(1, 1.0), wide);
        assert_eq!(fitted.get(fit_of(1, 1.0)), Some(wide));
        assert_eq!(fitted.get(fit_of(1, 1.25)), None, "another text size");
        for page in 2..=KEPT as u64 {
            fitted.keep(fit_of(page, 1.0), wide);
        }
        assert_eq!(fitted.get(fit_of(1, 1.0)), Some(wide), "full, not over");
        fitted.keep(fit_of(2, 1.0), wide);
        assert_eq!(fitted.order.len(), KEPT, "kept again is not kept twice");
        // Page 3 is now the least lately used: 1 was read, 2 kept again.
        fitted.keep(fit_of(9999, 1.0), wide);
        assert_eq!(
            fitted.get(fit_of(3, 1.0)),
            None,
            "the least lately used goes"
        );
        assert_eq!(
            fitted.get(fit_of(1, 1.0)),
            Some(wide),
            "a page read lately stays"
        );
        assert_eq!(fitted.kept.len(), KEPT);
    }
}
