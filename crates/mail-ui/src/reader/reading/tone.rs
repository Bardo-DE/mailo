//! A message in a dark window: which tone each is shown in, and the change of tone made on the
//! document a frame already holds, so nothing is fetched again, nothing scrolls and no light
//! page is drawn on the way.

use blitz_dom::{BaseDocument, LocalName, Namespace, NodeId, QualName};
use dioxus::prelude::*;
use dioxus_native_dom::NodeHandle;
use mail_domain::MessageId;
use mail_logic::reader::tone::{OTHER, PLATE, TONE_MARK, TONED, other_of};
use mail_logic::reader::{Drawing, Tone, needs_plate};
use mail_ui_model::settings::DarkMessages;
use ui_components::prelude::Scheme;
use ui_components::style::scope::Scope;

use super::subdoc;

/// The attribute of a picture this has put a plate behind.
const PLATED: &str = "data-mailo-plate";

/// Whether the window is drawn dark. A frame drawn outside a window (a test's) is not.
pub(super) fn use_window_dark() -> bool {
    let scope = use_hook(try_consume_context::<Signal<Scope>>);
    scope.is_some_and(|scope| scope.read().scheme == Scheme::Dark)
}

/// The tone a message is shown in: what was chosen for it from the ⋯, else dark in a dark
/// window, where a formatted one is also `setting`'s to say. One that cannot be drawn dark is
/// light.
pub(super) fn tone_of(
    window_dark: bool,
    setting: DarkMessages,
    chosen: Option<Tone>,
    plain: bool,
    drawing: Drawing,
) -> Tone {
    if drawing == Drawing::Light || !window_dark {
        return Tone::Light;
    }
    chosen.unwrap_or(match setting {
        DarkMessages::AlwaysLight if !plain => Tone::Light,
        DarkMessages::AlwaysLight | DarkMessages::FollowWindow => Tone::Dark,
    })
}

/// The message the reader's ⋯ means among `messages`, each with whether it can be drawn dark:
/// the one opened alone (`only`), else the newest that can.
pub(super) fn meant(
    messages: &[(MessageId, Tone, bool)],
    only: Option<MessageId>,
) -> Option<(MessageId, Tone)> {
    messages
        .iter()
        .rev()
        .find(|(id, _, can)| *can && only.is_none_or(|only| only == *id))
        .map(|(id, tone, _)| (*id, *tone))
}

fn name(local: &str) -> QualName {
    QualName::new(None, Namespace::from(""), LocalName::from(local))
}

fn attr(doc: &BaseDocument, id: NodeId, wanted: &str) -> Option<String> {
    let attrs = doc.get_node(id)?.element_data()?.attrs();
    attrs
        .iter()
        .find(|attr| &*attr.name.local == wanted)
        .map(|attr| attr.value.to_string())
}

/// The elements of `doc`, with each one's tag.
fn elements(doc: &BaseDocument) -> Vec<(NodeId, String)> {
    let mut found = Vec::new();
    doc.visit(|id, node| {
        if let Some(data) = node.element_data() {
            found.push((id, data.name.local.to_string()));
        }
    });
    found
}

/// Exchange what `doc` shows for what it keeps, when it does not show `tone` already.
fn retone(doc: &mut BaseDocument, tone: Tone) {
    let root = doc.root_element().id;
    // A document with no mark was not written by `toned`, and has nothing to exchange.
    if attr(doc, root, TONE_MARK).is_none_or(|shown| shown == tone.word()) {
        return;
    }
    for (id, tag) in elements(doc) {
        for toned in TONED {
            let kept = other_of(toned);
            let Some(other) = attr(doc, id, &kept) else {
                continue;
            };
            let shown = attr(doc, id, toned).unwrap_or_default(); // an empty value was none
            let mut change = doc.mutate();
            change.set_attribute(id, name(toned), &other);
            change.set_attribute(id, name(&kept), &shown);
        }
        if tag == "style"
            && let Some(other) = attr(doc, id, OTHER)
            && let Some(text) = doc
                .get_node(id)
                .and_then(|node| node.children.first().copied())
        {
            let shown = doc
                .get_node(id)
                .map(|node| node.text_content())
                .unwrap_or_default(); // the node was just found
            let mut change = doc.mutate();
            change.set_node_text(text, &other);
            change.set_attribute(id, name(OTHER), &shown);
        }
    }
    doc.mutate()
        .set_attribute(root, name(TONE_MARK), tone.word());
}

/// Put a light plate behind each picture drawn dark on a transparent ground while `doc` is
/// dark, and take it away when it is light. A picture's pixels are never changed. One with a
/// ground of the sender's own keeps it.
fn plates(doc: &mut BaseDocument, tone: Tone) {
    for (id, tag) in elements(doc) {
        if tag != "img" {
            continue;
        }
        let plated = attr(doc, id, PLATED).is_some();
        if tone == Tone::Light {
            if plated {
                doc.set_style_property(id, "background-color", "transparent");
                doc.mutate().clear_attribute(id, name(PLATED));
            }
            continue;
        }
        if plated || attr(doc, id, "style").is_some_and(|style| style.contains("background")) {
            continue;
        }
        let wants = doc
            .get_node(id)
            .and_then(|node| node.element_data())
            .and_then(|data| data.raster_image_data())
            .is_some_and(|image| needs_plate(image.data.data()));
        if wants {
            doc.set_style_property(id, "background-color", PLATE);
            doc.mutate().set_attribute(id, name(PLATED), "");
        }
    }
}

/// Show the page in `handle`'s frame in `tone`. Again whenever a picture arrives, which may
/// need a plate.
pub(super) fn dress(handle: &NodeHandle, tone: Tone, drawing: Drawing) {
    subdoc::in_frame(handle, |doc| {
        retone(doc, tone);
        // A message drawn by its own dark rules has seen to its own pictures.
        if drawing == Drawing::Adapted {
            plates(doc, tone);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_the_setting_and_the_choice_settle_a_message_s_tone() {
        use DarkMessages::{AlwaysLight, FollowWindow};
        use Drawing::{Adapted, Light, Own};
        // (window dark, setting, chosen, plain, drawing, shown)
        let cases = [
            (false, FollowWindow, None, false, Adapted, Tone::Light),
            (true, FollowWindow, None, false, Adapted, Tone::Dark),
            (true, FollowWindow, None, false, Own, Tone::Dark),
            (true, FollowWindow, None, false, Light, Tone::Light),
            (
                true,
                FollowWindow,
                Some(Tone::Light),
                false,
                Adapted,
                Tone::Light,
            ),
            (true, AlwaysLight, None, false, Adapted, Tone::Light),
            (true, AlwaysLight, None, true, Adapted, Tone::Dark),
            (
                true,
                AlwaysLight,
                Some(Tone::Dark),
                false,
                Adapted,
                Tone::Dark,
            ),
        ];
        for (dark, setting, chosen, plain, drawing, shown) in cases {
            assert_eq!(
                tone_of(dark, setting, chosen, plain, drawing),
                shown,
                "{dark} {setting:?} {chosen:?} {plain} {drawing:?}"
            );
        }
    }
}
