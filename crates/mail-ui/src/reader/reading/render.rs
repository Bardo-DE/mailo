//! The renderings the reader sends off the frame (`mail_ui_kit::cache` keeps what they land in).

use dioxus::prelude::*;
use mail_core::client::Client;
use mail_core::client::message::{Frames, Key, Sent};
use mail_domain::{Message, MessageId};
use mail_logic::reader::{FrameBody, SanitizePolicy};
use std::sync::Arc;

/// One rendering the reader holds, for the frames the cache does not keep: a message whose
/// rendering has no key (its body was opened, not stored), and one too large for the cache.
#[derive(Debug)]
struct Rendered {
    message: MessageId,
    policy: SanitizePolicy,
    /// What the rendering is cached under now, when it can be; a rendering made for another is
    /// stale.
    key: Option<Key>,
    /// The count of bodies opened when it was made.
    stamp: u64,
    body: Arc<FrameBody>,
}

/// The renderings [`render_later`] made, which the reader draws from where the cache has none.
#[derive(Debug, Default)]
pub(super) struct Kept(Vec<Rendered>);

impl Kept {
    fn find(
        &self,
        message: &Message,
        policy: SanitizePolicy,
        key: Option<Key>,
        stamp: u64,
    ) -> Option<Arc<FrameBody>> {
        self.0
            .iter()
            .find(|held| {
                held.message == message.id
                    && held.policy == policy
                    && held.key == key
                    && held.stamp == stamp
            })
            .map(|held| Arc::clone(&held.body))
    }

    fn put(&mut self, held: Rendered) {
        self.0
            .retain(|had| !(had.message == held.message && had.policy == held.policy));
        self.0.push(held);
    }
}

/// The rendering of `message` under `policy`, if it is cached or [`render_later`] kept it; else
/// `None`, and the message is added to `later` unless it is already being rendered.
pub(super) fn drawn_or_later(
    frames: &Frames,
    kept: &Kept,
    stamp: u64,
    message: &Message,
    policy: SanitizePolicy,
    sent: &Sent,
    later: &mut Vec<(Message, SanitizePolicy)>,
) -> Option<Arc<FrameBody>> {
    let key = frames.keyed(message, policy);
    if let Some(had) = frames
        .peek(message, policy)
        .or_else(|| kept.find(message, policy, key, stamp))
    {
        return Some(had);
    }
    let going = key.is_some_and(|key| sent.is_going(&key));
    let asked = later
        .iter()
        .any(|(held, wanted)| held.id == message.id && *wanted == policy);
    if !going && !asked {
        later.push((message.clone(), policy));
    }
    None
}

/// Render `later` off the frame, then move `landed` so the reader draws them.
pub(super) fn render_later(
    frames: Arc<Frames>,
    client: Client,
    later: Vec<(Message, SanitizePolicy)>,
    sent: std::rc::Rc<std::cell::RefCell<Sent>>,
    kept: std::rc::Rc<std::cell::RefCell<Kept>>,
    stamp: u64,
    mut landed: Signal<u64>,
) {
    let keys: Vec<Key> = later
        .iter()
        .filter_map(|(message, policy)| frames.keyed(message, *policy))
        .collect();
    sent.borrow_mut().start(&keys);
    spawn(async move {
        for (message, policy) in &later {
            let body = client.framing(&frames).rendered(message, *policy).await;
            kept.borrow_mut().put(Rendered {
                message: message.id,
                policy: *policy,
                key: frames.keyed(message, *policy),
                stamp,
                body,
            });
        }
        sent.borrow_mut().finish(keys);
        landed += 1;
    });
}
