//! What a press in a message's frame asks of the reader around it: a quote opened or closed
//! changes how tall the page is, and a link to a fragment of the message ("jump down") is
//! followed.
//!
//! Blitz opens the `<details>` and scrolls the frame's own document itself; an earlier message's
//! frame is as tall as its page and scrolls nothing, so the reader around it is scrolled here.

use dioxus::prelude::*;

use super::subdoc::{free, in_frame};
use blitz_dom::{LocalName, NodeId};

/// What the last press in a frame was on.
pub(super) enum Pressed {
    /// The toggle of a folded quote.
    Quote,
    /// A link to the part of the message with this `id`.
    Fragment(String),
}

/// How far up from what was pressed a link or a toggle is looked for.
const DEPTH: usize = 32;

/// What the pointer is on in `frame`, once the press has been dealt with.
pub(super) async fn pressed_in(frame: &MountedData) -> Option<Pressed> {
    let handle = free(frame).await?;
    let doc = handle.try_doc()?;
    let sub = doc.subdoc(handle.node_id())?;
    let inner = sub.inner();
    let mut at = inner.get_hover_node_id();
    for _ in 0..DEPTH {
        let node = inner.get_node(at?)?;
        if let Some(element) = node.element_data() {
            match &*element.name.local {
                "summary" => return Some(Pressed::Quote),
                "a" => {
                    return node
                        .attr(LocalName::from("href"))
                        .and_then(|href| href.strip_prefix('#'))
                        .map(|fragment| Pressed::Fragment(fragment.to_owned()));
                }
                _ => {}
            }
        }
        at = node.parent;
    }
    None
}

/// Bring the part of `frame`'s message whose `id` is `fragment` to the top of the frame's own
/// document and of the reader around it.
pub(super) async fn follow(frame: &MountedData, fragment: &str) {
    let Some(handle) = free(frame).await else {
        return;
    };
    let target: Option<NodeId> =
        in_frame(handle, |doc| doc.get_fragment_target(fragment)).flatten();
    if let Some(target) = target {
        super::found::bring_to_top(handle, target);
    }
}
