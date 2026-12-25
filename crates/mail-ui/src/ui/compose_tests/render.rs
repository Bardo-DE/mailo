//! The page drawn in the real window's layout: every kind of node, and every state.

use base64::Engine as _;

use super::*;
use crate::compose::composer::page::{Float, Fold, Guard, RowShown, When};
use crate::ui::app::App;
use crate::ui::fixtures::{key, settle_quiet, work};
use mail_core::client::testing::Store;
use mail_logic::editor::{Check, Doc, ImageRef, Level, Object, ParaKind, Table};
use std::sync::Arc;

/// A small picture, embedded the way an image in a draft is: never fetched.
fn picture() -> String {
    let svg = "<svg xmlns='http://www.w3.org/2000/svg' width='640' height='240'>\
        <defs><linearGradient id='g' x1='0' x2='1'><stop offset='0' stop-color='#7a9a6b'/>\
        <stop offset='1' stop-color='#d9c27a'/></linearGradient></defs>\
        <rect width='640' height='240' fill='url(#g)'/>\
        <circle cx='470' cy='90' r='42' fill='#f3e3b0'/>\
        <path d='M0 200 Q160 130 320 190 T640 170 V240 H0 Z' fill='#4f6b45'/></svg>";
    format!(
        "data:image/svg+xml;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(svg)
    )
}

/// A composed message with a heading, a list, a quote, an image, the `/` menu open and the
/// warning bar showing.
fn composed(page: &mut Page) {
    page.subject = "Offsite, Friday".to_owned();
    page.to = vec![dana()];
    page.cc = vec![sam()];
    page.cc_row = RowShown::Shown;
    page.session.doc = Doc {
        nodes: vec![
            Node::plain(ParaKind::Heading(Level::One), "Plans for Friday"),
            Node::plain(
                ParaKind::Paragraph,
                "Here is where we landed, so nobody has to scroll back:",
            ),
            Node::plain(ParaKind::Bullet, "Leave at 08:30 from the north gate"),
            Node::plain(
                ParaKind::Bullet,
                "Lunch is on the terrace, weather allowing",
            ),
            Node::plain(ParaKind::Todo(Check::Done), "Book the minibus"),
            Node::plain(ParaKind::Todo(Check::Open), "Print the maps"),
            Node::plain(ParaKind::Quote, "Keep the talks short and the walks long."),
            Node::plain(ParaKind::Paragraph, "/"),
            Node::Object(Object::Image {
                src: ImageRef::new(picture()),
                alt: "The garden path, last spring".to_owned(),
            }),
            Node::plain(
                ParaKind::Paragraph,
                "I attached the agenda, and the rest is below.",
            ),
        ],
    };
    page.session.caret = mail_logic::editor::Caret::at(7, 1);
    page.float = Float::Slash {
        anchor: Pos::new(7, 0),
        active: 0,
    };
    page.guard = Guard::Warn;
}

/// One way to dress the page before it is drawn.
type Dress = Box<dyn FnOnce(&mut Page)>;

/// The window with the composer open, laid out by the real app.
async fn window_with_page(dress: impl FnOnce(&mut Page)) -> (String, tempfile::TempDir) {
    window_with(async |mut page, _| dress(&mut page.write())).await
}

/// The same, with the page as a signal and the store to dress it from.
pub(super) async fn window_with(
    dress: impl AsyncFnOnce(Signal<Page>, &Arc<Store>),
) -> (String, tempfile::TempDir) {
    crate::ui::fixtures::dispatching();
    let built = work().await;
    with_identities(&built).await;
    let mut dom = VirtualDom::new(App)
        .with_root_context(crate::ui::fixtures::client(&built.store))
        .with_root_context(built.dirs.clone());
    crate::ui::fixtures::rebuild_into(&mut dom);
    settle_quiet(&mut dom).await;
    key(&mut dom, "c");
    // The page opens once the client has read its draft.
    settle_quiet(&mut dom).await;
    let desk = dom.in_scope(crate::ui::fixtures::opened(), consume_context::<Desk>);
    let page = dom.in_runtime(|| {
        desk.current
            .peek()
            .unwrap_or_else(|| panic!("c opened no page"))
    });
    {
        let _runtime = dioxus::core::RuntimeGuard::new(dom.runtime());
        dress(page, &built.store).await;
    }
    settle_quiet(&mut dom).await;
    (dioxus_ssr::render(&dom), built.root)
}

/// The Work Space's accounts have no identity rows; `account add` writes one for each, signed
/// "Ada".
pub(super) async fn with_identities(built: &crate::ui::fixtures::Work) {
    let rows = mail_ui_kit::data::account_rows(&crate::ui::fixtures::client(&built.store)).await;
    for row in rows {
        let (account, address) = (row.id, row.address);
        mail_core::client::testing::seed::add_identity(
            &built.store,
            &account,
            &address,
            IsDefault::Default,
        )
        .await;
        mail_core::client::testing::in_write!(built.store, |write| {
            mail_core::client::testing::core::compose::set_signature(
                &mut write,
                account.clone(),
                Some("Ada"),
            )
            .await
            .unwrap_or_else(|why| panic!("a signature: {why}"))
        });
    }
}

/// Every state the composer has draws in the window, each showing what it is for. A selection's
/// bubble needs a laid-out page with the keyboard: `mail-app`'s `format` tests draw it.
#[tokio::test]
async fn every_state_of_the_composer_draws() {
    let states: Vec<(&str, Dress)> = vec![
        ("class=\"c-head", Box::new(composed)),
        (
            "o-table\"",
            Box::new(|page: &mut Page| {
                composed(page);
                page.float = Float::Object(8);
                page.session
                    .doc
                    .nodes
                    .push(Node::Object(Object::Table(Table {
                        rows: vec![vec!["Item".to_owned(), "Detail".to_owned()]],
                    })));
                page.session.doc.nodes.push(Node::Object(Object::Divider));
                page.session.doc.nodes.push(Node::Object(Object::Signature));
                page.session
                    .doc
                    .nodes
                    .push(Node::plain(ParaKind::Code, "cargo run"));
            }),
        ),
        (
            "role=\"menu\"",
            Box::new(|page: &mut Page| {
                composed(page);
                page.when = When::Tomorrow;
                page.float = Float::Sends;
                page.guard = Guard::NoRecipient(1);
            }),
        ),
        // Every row a choice draws, Bcc, the plain text and the attachments strip.
        (
            "agenda.pdf",
            Box::new(|page: &mut Page| {
                composed(page);
                page.float = Float::Closed;
                page.bcc = vec![dana()];
                page.when = When::Monday;
                page.remind = crate::compose::composer::remind::Remind::After("three-days");
                page.protection =
                    crate::compose::composer::protection::Protection::OpenPgp(Mode::Sign);
                page.receipt = ReceiptRequest::Requested;
                page.plain = Fold::Open;
                page.attached = vec![mail_core::client::compose::Carried {
                    blob: BlobHash::of(b"agenda"),
                    name: "agenda.pdf".to_owned(),
                    size: "1.2 MB".to_owned(),
                }];
            }),
        ),
        (
            "role=\"menu\"",
            Box::new(|page: &mut Page| page.float = Float::SendMenu),
        ),
        (
            "role=\"menu\"",
            Box::new(|page: &mut Page| page.float = Float::More),
        ),
        (
            "remind-field\"",
            Box::new(|page: &mut Page| page.float = Float::PickRemind("fri 9".to_owned())),
        ),
        (
            "em-picker\"",
            Box::new(|page: &mut Page| page.float = Float::EmojiPicker),
        ),
        (
            "pick-time\"",
            Box::new(|page: &mut Page| page.float = Float::PickTime("tomorrow 9".to_owned())),
        ),
        (
            "pick-time\"",
            Box::new(|page: &mut Page| page.float = Float::PickTime("2020-01-01 10:00".to_owned())),
        ),
        (
            "tpl-save\"",
            Box::new(|page: &mut Page| page.float = Float::SaveTemplate("Weekly".to_owned())),
        ),
        (
            "aria-label=\"Start from a template\"",
            Box::new(|page: &mut Page| page.float = Float::Templates { active: 0 }),
        ),
    ];
    let mut missing = Vec::new();
    for (shown, dress) in states {
        let (markup, _root) = window_with_page(dress).await;
        if !markup.contains(shown) {
            missing.push(shown);
        }
    }
    assert!(missing.is_empty(), "not drawn: {missing:?}");
}

/// Every kind of node, marked for the UI kit's `EditSurface`: `data-edit-node` on each, every object
/// an atom, the surface itself `.c-body`, and no `contenteditable` and no wire at all.
#[tokio::test]
async fn the_composed_message_draws_every_kind_of_node_on_the_surface() {
    let (markup, _root) = window_with_page(composed).await;
    for needle in [
        r#"<h2 data-edit-node="0">"#,
        r#"<ul><li data-edit-node="2">"#,
        r#"<ul class="todo"><li class="done" data-edit-node="4">"#,
        r#"<blockquote data-edit-node="6">"#,
        r#"class="obj o-img" data-edit-kind="atom" data-edit-node="8""#,
        // The surface is `.c-body` itself: the UI kit's class, then mailo's, and no wrapper inside.
        r#"class="ds-edit c-body""#,
        r#"data-anchor="below" class="c-float""#,
        r#"class="ds-inline-banner""#,
    ] {
        assert!(markup.contains(needle), "no {needle} in:\n{markup}");
    }
    for gone in [
        "data-n=",
        r#"contenteditable="true""#,
        r#"class="c-wire""#,
        r#"<div class="c-body">"#,
    ] {
        assert!(!markup.contains(gone), "{gone} in:\n{markup}");
    }
}
