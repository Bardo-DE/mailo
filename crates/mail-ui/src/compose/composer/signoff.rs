//! The signature on the page: which of the identity's it is, the Signature row that picks
//! another, and the change From makes to it.
//!
//! The signature is the paragraphs under the `-- ` separator (`mail_core::client::testing::core::signature`). A draft is
//! kept as text until the page writes it, so a signature arrives here as its words alone; the
//! page puts its formatting back as it opens, when its words are one of the identity's. The row
//! is drawn while the identity has a signature to pick, so an account with none is asked nothing.

use dioxus::prelude::*;
use mail_core::client::Client;
use mail_core::client::signature::{self, Placement};
use mail_domain::{Draft, IdentityId, Signature, SignatureId};
use mail_logic::editor::{Caret, Doc, apply};
use mail_ui_model::settings::MessageFormat;

use super::float::commit;
use super::page::{Float, Page};
use super::props::ChoiceRow;
use mail_ui_kit::menu::{MenuItem, Right};
use mail_ui_model::copy;

/// The menu key of "None", which takes the signature off.
const NONE_KEY: &str = "signature:none";

/// The page's identity's signatures, or none when they cannot be read: the row is then not drawn,
/// and the message is signed as it was opened.
async fn signatures(client: &Client, identity: IdentityId) -> Vec<Signature> {
    // Unreadable is none to pick: the row goes, and the signature on the page stays as it is.
    client
        .signing()
        .of_identity(identity)
        .await
        .unwrap_or_default()
}

/// Where a signature the page has none of goes: the person's setting.
fn placement() -> Placement {
    mail_ui_kit::prefs::current()
        .compose
        .signature_above_quote
        .placement()
}

/// `signature` as a page written as `format` shows it: on a plain one its words, with no picture,
/// which would not go.
fn as_written(signature: &Signature, format: MessageFormat) -> Signature {
    match format {
        MessageFormat::Plain if !signature::pictures_of(signature).is_empty() => Signature {
            html: None,
            ..signature.clone()
        },
        MessageFormat::Plain | MessageFormat::Rich => signature.clone(),
    }
}

/// `page`, just opened on `draft`, knowing which of its identity's signatures it has, with that
/// signature's own formatting in place of its words. `page.format` is already `draft`'s.
pub async fn adopt(client: &Client, page: &mut Page, draft: &Draft) {
    let known = signatures(client, page.identity).await;
    page.signable = !known.is_empty();
    let Some((id, at)) = signature::recognise(&page.session.doc, &known) else {
        return;
    };
    page.signature = Some(id);
    let Some(rich) = known.iter().find(|signature| signature.id == id) else {
        return;
    };
    let rich = as_written(rich, page.format);
    let mut nodes = vec![mail_logic::editor::Node::Object(
        mail_logic::editor::Object::Signature,
    )];
    nodes.extend(signature::nodes_of(&rich));
    // A draft with HTML said what it shows: a picture taken out of it is not put back.
    let had = &page.session.doc.nodes[at.clone()];
    if draft.html.is_some()
        && nodes
            .iter()
            .filter_map(picture_of)
            .any(|cid| had.iter().filter_map(picture_of).all(|held| held != cid))
    {
        page.signed_as = had.to_vec();
        return;
    }
    show(page, &rich);
    page.signed_as.clone_from(&nodes);
    // Not an edit: the draft says this already, so nothing is to be saved and nothing undone.
    page.session.doc.nodes.splice(at, nodes);
}

/// The picture `node` shows, when it is one.
fn picture_of(node: &mail_logic::editor::Node) -> Option<mail_domain::ContentId> {
    match node {
        mail_logic::editor::Node::Object(mail_logic::editor::Object::Image { src, .. }) => {
            src.cid()
        }
        mail_logic::editor::Node::Object(_) | mail_logic::editor::Node::Para { .. } => None,
    }
}

/// Have the page draw `signature`'s pictures; the draft takes them when it is saved.
fn show(page: &mut Page, signature: &Signature) {
    for picture in signature::pictures_of(signature) {
        let part = picture.part();
        page.images.insert(&picture.cid, &part.mime, &part.bytes);
    }
}

/// Make the page's signature `next`, or take it off with `None`, as one edit Undo takes back.
fn put(page: &mut Page, known: &[Signature], next: Option<&Signature>) {
    page.float = Float::Closed;
    let shown = next.map(|next| as_written(next, page.format));
    let next = shown.as_ref();
    if let Some(next) = next {
        show(page, next);
    }
    page.signed_as = next
        .into_iter()
        .flat_map(|next| {
            std::iter::once(mail_logic::editor::Node::Object(
                mail_logic::editor::Object::Signature,
            ))
            .chain(signature::nodes_of(next))
        })
        .collect();
    let swapped = signature::swap(&page.session.doc, known, next, placement());
    if let Some((op, at)) = swapped {
        let mut after: Doc = page.session.doc.clone();
        if apply(&mut after, op.clone()).is_ok() {
            // The caret stays where it was, unless the signature took the place it was in.
            let caret = page.session.caret;
            let keep = caret.pos.node < at && caret.pos.node < after.nodes.len();
            let caret = if keep {
                caret
            } else {
                Caret::at(at.saturating_sub(1), 0)
            };
            commit(page, vec![op], caret);
        }
    }
    page.signature = next.map(|signature| signature.id);
}

/// From moved the draft to `moved`'s identity: the signature becomes that identity's default, in
/// place of the one the page had from the identity it left.
///
/// The page is borrowed only between awaits, so what is typed meanwhile is kept.
pub(crate) async fn follow_from(client: &Client, mut page: Signal<Page>, moved: &Draft) {
    let left = page.peek().identity;
    if left == moved.identity {
        return;
    }
    let known = signatures(client, left).await;
    // A default that cannot be read is none: the signature comes off rather than staying the
    // identity's the draft left.
    let next = client
        .signing()
        .default_for(moved.identity, signature::purpose_of(moved))
        .await
        // None, as the comment above says.
        .ok()
        .flatten();
    let signable = !signatures(client, moved.identity).await.is_empty();
    let mut page = page.write();
    page.identity = moved.identity;
    page.signable = signable;
    put(&mut page, &known, next.as_ref());
}

/// The Signature row's menu: "None", then each of the identity's, the one on the page checked.
fn items(known: &[Signature], on: Option<SignatureId>) -> Vec<MenuItem> {
    let none = MenuItem {
        right: Right::Check(on.is_none()),
        ..MenuItem::plain(NONE_KEY, copy::menus::NO_SIGNATURE)
    };
    std::iter::once(none)
        .chain(known.iter().map(|signature| MenuItem {
            right: Right::Check(on == Some(signature.id)),
            ..MenuItem::plain(signature.id.to_string(), signature.name.clone())
        }))
        .collect()
}

/// The Signature row: the identity's signature on the page, and the menu that picks another.
/// Drawn only while the identity has one to pick.
#[component]
pub(crate) fn SignatureRow(page: Signal<Page>) -> Element {
    // Read again when the identity changes and when an account or identity is written.
    let read = use_resource(move || {
        let _ = mail_ui_kit::live::moved_for(mail_core::client::Watch::ACCOUNTS);
        let identity = page.read().identity;
        let client = mail_ui_kit::live::client();
        async move { signatures(&client, identity).await }
    });
    // Not read yet is none to pick: the row comes once the read is in.
    let known = read.read().clone().unwrap_or_default();
    if known.is_empty() {
        return rsx! {};
    }
    let on = page.read().signature;
    let value = known
        .iter()
        .find(|signature| Some(signature.id) == on)
        .map_or_else(
            || copy::menus::NO_SIGNATURE.to_owned(),
            |signature| signature.name.clone(),
        );
    let menu = items(&known, on);
    rsx! {
        ChoiceRow {
            page,
            label: copy::fields::SIGNATURE,
            row: "signature",
            value,
            float: Float::Signature,
            items: menu,
            on_pick: move |key: String| {
                let mut page = page;
                let next = known.iter().find(|signature| signature.id.to_string() == key);
                put(&mut page.write(), &known, next);
            },
        }
    }
}
