//! The composer page, without a window: recorded editor events replayed through the page's own
//! handler, the guards, the draft's life against a real client, and the pill's faces.

mod emoji;
mod faces;
mod later;
pub(in crate::ui) mod later_render;
mod life;
mod local_from;
pub(in crate::ui) mod openpgp;
pub(in crate::ui) mod people;
mod people_groups;
mod receipt;
pub(in crate::ui) mod render;
mod rows;
mod search_fields;
mod smime;
mod templates;
mod wire;

use crate::ui::row::listed::Listed;
use std::cell::Cell;
use ui_components::prelude::*;

use dioxus::prelude::*;
use dioxus_core::{NoOpMutations, VirtualDom};
use mail_client::Client;
use mail_domain::*;

use mail_logic::editor::{InputEvent, Node, Person, Pos, Range};
use mail_ui_compose::compose::body::Body;
use mail_ui_compose::compose::desk::{Desk, use_desk};
use mail_ui_compose::compose::page::Page;
use mail_ui_compose::compose::wire::{Heard, hear};
use mail_ui_compose::compose::{ComposerPage, SendPill, composing};
use mail_ui_kit::appearance::WindowDirs;
use mail_ui_kit::view::Shell;

/// A fixed instant, so nothing here depends on the clock.
fn at(minutes: i64) -> jiff::Timestamp {
    jiff::civil::date(2026, 9, 23)
        .at(10, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap_or_else(|why| panic!("a real instant: {why}"))
        .timestamp()
        + jiff::SignedDuration::from_mins(minutes)
}

/// A draft holding `text`, belonging to nobody in particular.
fn draft_of(text: &str) -> Draft {
    Draft {
        subject: "Plans".to_owned(),
        text: text.to_owned(),
        ..Draft::blank(&mail_domain::testing::identity(), at(0))
    }
}

fn dana() -> Person {
    Person {
        name: "Dana Whitfield".to_owned(),
        address: "dana@example.test".to_owned(),
    }
}

fn sam() -> Person {
    Person {
        name: "Sam Okafor".to_owned(),
        address: "sam@example.test".to_owned(),
    }
}

fn page_of(text: &str) -> Page {
    Page::of(&draft_of(text), vec![dana(), sam()], Vec::new())
}

/// One recorded editor event, as a line of a transcript: its number `k`, its input type `t`,
/// its data, its target ranges and the selection when it happened, each range
/// `[node, offset, node, offset]`.
fn message(
    k: u64,
    input_type: &str,
    data: Option<&str>,
    ranges: &[[usize; 4]],
    sel: Option<[usize; 4]>,
) -> String {
    serde_json::json!({
        "k": k,
        "t": input_type,
        "data": data,
        "ranges": ranges,
        "sel": sel,
        "html": null,
    })
    .to_string()
}

/// One transcript line, as it is read.
#[derive(Debug, serde::Deserialize)]
struct Raw {
    k: u64,
    t: String,
    #[serde(default)]
    data: Option<String>,
    #[serde(default)]
    ranges: Vec<[usize; 4]>,
    #[serde(default)]
    sel: Option<[usize; 4]>,
    #[serde(default)]
    html: Option<String>,
}

fn range([start_node, start_offset, end_node, end_offset]: [usize; 4]) -> Range {
    Range {
        start: Pos::new(start_node, start_offset),
        end: Pos::new(end_node, end_offset),
    }
    .ordered()
}

/// Replay one transcript line through the page's handler, as the surface hands an event over.
fn feed(page: &mut Page, raw: &str, at_ms: u64) {
    let raw: Raw =
        serde_json::from_str(raw).unwrap_or_else(|e| panic!("not a transcript line: {raw}: {e}"));
    let mut event = InputEvent::new(
        raw.t,
        raw.data,
        raw.ranges.into_iter().map(range).collect(),
        false,
    );
    event.html = raw.html.filter(|html| !html.is_empty());
    let heard = Heard::Input {
        seq: raw.k,
        event,
        selection: raw.sel.map(range),
    };
    hear(page, heard, at_ms);
}

/// Type `text` one grapheme at a time, each event at the caret, the way an up-to-date page
/// reports it.
fn type_text(page: &mut Page, text: &str) {
    use unicode_segmentation::UnicodeSegmentation;
    for grapheme in text.graphemes(true) {
        let caret = page.session.caret.pos;
        let here = [caret.node, caret.offset, caret.node, caret.offset];
        let k = page.wire.seq + 1;
        let raw = message(k, "insertText", Some(grapheme), &[here], Some(here));
        feed(page, &raw, k * 40);
    }
}

/// The paragraphs' text, `|` between them.
fn body(page: &Page) -> String {
    page.session
        .doc
        .nodes
        .iter()
        .map(|node| match node {
            Node::Para { runs, .. } => mail_logic::editor::runs_text(runs),
            Node::Object(_) => "[object]".to_owned(),
        })
        .collect::<Vec<_>>()
        .join("|")
}

thread_local! {
    static BODY_PAGE: Cell<Option<Signal<Page>>> = const { Cell::new(None) };
    static DESK: Cell<Option<Desk>> = const { Cell::new(None) };
    static SHELL: Cell<Option<Signal<Shell>>> = const { Cell::new(None) };
}

/// The body alone, on a page the test holds.
#[component]
fn BodyHarness(initial: Page) -> Element {
    let page = use_signal(|| initial.clone());
    BODY_PAGE.with(|slot| slot.set(Some(page)));
    let shell = use_signal(Shell::default);
    rsx! { Body { page, shell, on_attach: |_| {} } }
}

fn body_dom(page: Page) -> (VirtualDom, Signal<Page>) {
    let mut dom = VirtualDom::new_with_props(BodyHarness, BodyHarnessProps { initial: page });
    crate::ui::fixtures::rebuild_into(&mut dom);
    let signal = BODY_PAGE
        .with(Cell::get)
        .unwrap_or_else(|| panic!("the harness did not render"));
    (dom, signal)
}

/// The whole page for `draft`, with a desk, a shell and the pill, as the app lays them out.
#[component]
fn PageHarness(draft: Draft) -> Element {
    let mut shell = use_signal(Shell::default);
    let today = use_signal(mail_ui_kit::today::Today::default);
    let spaces = use_signal(|| mail_ui_kit::space::first_run(&[]));
    let dirs = try_consume_context::<WindowDirs>();
    // The settings, as the window provides them: from the config directory, when one was handed.
    mail_ui_kit::prefs::use_prefs(dirs.as_ref());
    let desk = use_desk(today, spaces, dirs.clone());
    use_hook(|| shell.write().compose(&draft));
    DESK.with(|slot| slot.set(Some(desk)));
    SHELL.with(|slot| slot.set(Some(shell)));
    let open = composing(&shell.read());
    // Inside a the UI kit root, as the window has it: the page's menus float in its overlay.
    rsx! {
        Ds {
            appearance: Appearance::default(),
            material: Material::Window,
            stylesheet: ui_components::assembly::ds::Inject::Host,
            div { class: "app",
                if let Some((id, _)) = open {
                    ComposerPage { key: "{id}", draft: id, shell }
                }
                SendPill { shell }
                // The Scheduled place's rows, the messages waiting for their time.
                ScheduledRows { shell }
            }
        }
    }
}

/// The rows the Scheduled place lists, as the list draws them.
#[component]
fn ScheduledRows(shell: Signal<Shell>) -> Element {
    let desk = use_context::<Desk>();
    let _ = desk.outbox.read();
    let _ = mail_ui_kit::live::moved();
    let client = mail_ui_kit::live::client();
    let held = mail_ui_compose::compose::scheduled(&client, &mail_ui_kit::space::Scope::All);
    rsx! {
        for listed in held.into_iter().filter(|draft| matches!(draft.state, SendState::Scheduled { .. })).map(Listed::Draft) {
            crate::ui::row::ListRow {
                key: "{listed.key()}",
                model: listed.row(
                    None,
                    false,
                    jiff::Timestamp::now(),
                    &jiff::tz::TimeZone::system(),
                    mail_logic::when::HourCycle::H23,
                ),
                listed,
                shell,
                chips: Vec::new(),
                via: None,
                selection: false,
            }
        }
    }
}

struct Window {
    dom: VirtualDom,
    desk: Desk,
    shell: Signal<Shell>,
}

impl Window {
    fn open(
        client: Client,
        draft: Draft,
        dirs: Option<WindowDirs>,
    ) -> (Self, crate::ui::fixtures::Seen) {
        crate::ui::fixtures::dispatching();
        let mut dom = VirtualDom::new_with_props(PageHarness, PageHarnessProps { draft })
            .with_root_context(client);
        if let Some(dirs) = dirs {
            dom = dom.with_root_context(dirs);
        }
        let seen = crate::ui::fixtures::rebuild_into(&mut dom);
        let desk = DESK.with(Cell::get).unwrap_or_else(|| panic!("no desk"));
        let shell = SHELL.with(Cell::get).unwrap_or_else(|| panic!("no shell"));
        (Self { dom, desk, shell }, seen)
    }

    /// The page on screen.
    fn page(&self) -> Signal<Page> {
        self.dom.in_runtime(|| {
            self.desk
                .current
                .peek()
                .unwrap_or_else(|| panic!("no page is open"))
        })
    }

    fn render(&mut self) -> String {
        crate::ui::fixtures::drain(&mut self.dom);
        dioxus_ssr::render(&self.dom)
    }
}

#[test]
fn a_reply_text_opens_as_paragraphs_a_signature_and_a_folded_original() {
    use mail_logic::editor::Object;
    let text = "Sounds good.\r\n\r\n-- \r\nDana\r\n\r\nOn Wed, 23 Sep 2026 at 09:02, Sam Okafor wrote:\r\n> first line\r\n> second line\r\n";
    let nodes = mail_client::testing::core::compose::doc_from_text(text);
    let shape: Vec<String> = nodes
        .iter()
        .map(|node| match node {
            Node::Para { runs, .. } => format!("p:{}", mail_logic::editor::runs_text(runs)),
            Node::Object(Object::Signature) => "sig".to_owned(),
            Node::Object(Object::QuotedMessage { who, when, body }) => {
                format!("quoted:{who}/{when}/{}", body.len())
            }
            Node::Object(_) => "object".to_owned(),
        })
        .collect();
    assert_eq!(
        shape,
        [
            "p:Sounds good.",
            "sig",
            "p:Dana",
            "quoted:Sam Okafor/Wed, 23 Sep 2026 at 09:02/2",
        ]
    );
}

/// A kept text draft is flowed: it opens as the paragraph its author typed, not as the lines
/// it was wrapped into at 72.
#[test]
fn a_flowed_text_draft_opens_as_its_paragraphs() {
    let para = "word ".repeat(40);
    let para = para.trim_end();
    let draft = Draft {
        text: mail_logic::editor::to_flowed(&mail_logic::editor::Doc::from_text(para)),
        html: None,
        ..Draft::blank(&mail_domain::testing::identity(), at(0))
    };
    let doc = mail_client::testing::core::compose::doc_of(&draft, &[]);
    let paras: Vec<String> = doc
        .nodes
        .iter()
        .filter_map(|node| match node {
            Node::Para { runs, .. } => Some(mail_logic::editor::runs_text(runs)),
            Node::Object(_) => None,
        })
        .filter(|text| !text.is_empty())
        .collect();
    assert_eq!(paras, vec![para.to_owned()]);
}
