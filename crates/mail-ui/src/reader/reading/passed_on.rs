//! The message a forward passes on, drawn under what is written as the reader draws a message:
//! in the sealed frame, its remote images blocked unless the person's settings load them for its
//! sender. There is no offer to load them here, no link is followed, and nothing can be edited.

use super::{blocks, images, tone};
use dioxus::prelude::*;
use mail_core::client::Client;
use mail_core::client::message::Looks;
use mail_domain::{MessageId, ThreadId};
use mail_logic::reader::{FrameBody, SanitizePolicy, Tone};
use mail_ui_kit::composing::Passed;
use mail_ui_model::settings::{MailSettings, ReadingSettings};
use std::sync::Arc;

/// `passed` drawn, for the composer ([`mail_ui_kit::composing::DrawsPassed`]).
pub fn draw(passed: Passed) -> Element {
    rsx! { PassedOn { passed } }
}

/// What the message passed on says of its own images.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Standing {
    thread: ThreadId,
    load: bool,
}

/// How `message`'s images stand under `reading`; `None` when it is no longer here, when nothing
/// of it may load.
async fn standing(
    client: &Client,
    looks: &Arc<Looks>,
    reading: &ReadingSettings,
    message: MessageId,
) -> Option<Standing> {
    // A message that cannot be read loads nothing.
    let message = client.stored().message(message).await.ok()?;
    // One reported as phishing loads nothing, and neither does one nothing is known about.
    let reported = client
        .phishing()
        .reported(&[message.id])
        .await
        .map_or(true, |reported| reported.contains(&message.id));
    let load = !reported && images::allowed(client, looks, reading, &message).await;
    Some(Standing {
        thread: message.thread,
        load,
    })
}

#[component]
fn PassedOn(passed: Passed) -> Element {
    // A composer drawn with no window around it (a test's) loads nothing.
    let settings = use_hook(try_consume_context::<Signal<MailSettings>>);
    let reading = settings
        .map(|settings| settings.read().reading.clone())
        .unwrap_or_default(); // the defaults load nothing unasked
    let dark = reading.dark_messages;
    let looks = mail_ui_kit::cache::use_looks();
    let of = passed.of;
    let stands = use_resource(use_reactive!(|of, reading| {
        let looks = looks.clone();
        async move {
            let client = mail_ui_kit::live::client();
            standing(&client, &looks, &reading, of?).await
        }
    }));
    let stands = (*stands.read()).flatten();
    let load = stands.is_some_and(|stands| stands.load);
    let body = use_memo(use_reactive!(|passed, load| {
        let policy = match load {
            true => SanitizePolicy::PASSED_ON,
            false => SanitizePolicy::FRAME,
        };
        mail_logic::reader::frame::html_frame(
            &passed.html,
            &passed.pictures,
            policy,
            &mail_logic::frames::FRAME_WORDS,
        )
    }));
    let consent = use_hook(|| {
        try_consume_context::<mail_ui_kit::original::Consent>().map(|consent| {
            let holder = consent.holder();
            (consent, holder)
        })
    });
    let menus = use_hook(try_consume_context::<mail_ui_kit::original::FrameMenus>);
    // What the frame is tagged by when the message it is of is gone.
    let gone = use_hook(MessageId::generate);
    let tagged = of.unwrap_or(gone);
    if let (Some(menus), Some((_, holder))) = (&menus, &consent) {
        // It is being written about, not read: no link in it is followed from here.
        menus.shut(*holder, &[tagged]);
    }
    {
        let consent = consent.clone();
        use_drop(move || {
            if let Some((consent, holder)) = consent {
                consent.release(holder);
                if let Some(menus) = menus {
                    menus.shut(holder, &[]);
                }
            }
        });
    }
    let window_dark = tone::use_window_dark();
    let body = body.read();
    let Some(FrameBody::Present {
        html,
        drawing,
        fetches,
        ..
    }) = &*body
    else {
        return rsx! {};
    };
    if let (Some((consent, holder)), Some(stands), Some(of)) = (&consent, stands, of) {
        let allowed = stands.load.then(|| vec![(of, fetches.clone())]);
        consent.hold(*holder, stands.thread, allowed);
    }
    let tone: Tone = tone::tone_of(window_dark, dark, None, false, *drawing);
    rsx! {
        blocks::Sandbox {
            html: html.clone(),
            fit: true,
            tone,
            drawing: Some(*drawing),
            tag: consent.as_ref().map(|(_, holder)| holder.tag(tagged)),
        }
    }
}
