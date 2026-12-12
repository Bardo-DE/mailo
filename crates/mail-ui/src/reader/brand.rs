//! A sender's brand logo in place of their initial: in the reader's head, and on the sender card.
//! A photo on the sender's card in Contacts comes first: it is the person, where a logo is only
//! their domain's.
//!
//! Found off the thread that draws, once per message and body, like the checks line beside it
//! (`checks.rs`): the switch, the believed `Authentication-Results` and the cache are read off the frame, the
//! cache on a blocking thread, and only a domain the cache knows nothing about is looked up, on the async
//! runtime (`mail_core::client::bimi`, `mail_core::client::bimi`). The window hands the cache's directory in as
//! a [`BrandCache`]; without one, and without a config directory to read the switch from,
//! nothing is looked up at all. The logo reaches the page as a PNG `data:` URL, drawn from the
//! SVG beforehand; the SVG itself is never put in the page.

use base64::Engine as _;
use dioxus::prelude::*;
use mail_core::client::bimi::{Cached, Lookup, cached};
use mail_core::client::bimi::{Setting, domain_of};
use mail_domain::{BlobHash, MessageId};
use mail_ui_kit::appearance::WindowDirs;
use std::path::PathBuf;
use ui_components::components::content::avatar::AvatarSize;

/// Where drawn logos are kept: the cache directory's `bimi/`. A root context; a window without
/// one shows no logos.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrandCache(pub PathBuf);

/// What the blocking half found.
enum Local {
    /// Nothing to show and nothing to ask: the switch is off, DMARC did not pass for the sender,
    /// or the cache says the domain has none.
    Nothing,
    /// A drawn logo, from the cache.
    Drawn(Vec<u8>),
    /// Worth asking, with these roots.
    Ask(
        Vec<email_crypto::smime::Certificate>,
        email_headers::AuthenticationResults,
    ),
}

/// The switch, the checks (asked only once the switch is on and the sender has a domain) and
/// the cache, read from disk on a blocking thread.
async fn local(
    client: &mail_core::client::Client,
    looks: &mail_core::client::message::Looks,
    message: MessageId,
    raw: BlobHash,
    logos: mail_ui_model::settings::BrandLogos,
    config: PathBuf,
    cache: PathBuf,
    from: String,
) -> Local {
    if Setting::from(logos) == Setting::Off || domain_of(&from).is_none() {
        return Local::Nothing;
    }
    let Some(results) = client.looking(looks).checks(message, raw).await else {
        return Local::Nothing;
    };
    let found = tokio::task::spawn_blocking(move || {
        let domain = domain_of(&from)?;
        if !results.dmarc_passed_for(domain) {
            return Some(Local::Nothing);
        }
        Some(match cached(&cache, domain, jiff::Timestamp::now()) {
            Cached::Logo(png) => Local::Drawn(png),
            Cached::None => Local::Nothing,
            Cached::Unknown => Local::Ask(mail_core::client::bimi::anchors(&config), results),
        })
    })
    .await;
    // A lookup that panicked found nothing to show.
    found.ok().flatten().unwrap_or(Local::Nothing)
}

/// The sender's logo as a `data:` URL, once found; `None` before, and for a sender without one.
fn use_brand_logo(
    message: MessageId,
    body: Option<BlobHash>,
    from: String,
) -> Signal<Option<String>> {
    let mut logo = use_signal(|| None::<String>);
    let looks = mail_ui_kit::cache::use_looks();
    let settings = mail_ui_kit::prefs::use_settings();
    let _find = use_resource(move || {
        // Read here, so turning brand logos on or off looks again.
        let logos = settings.read().reading.brand_logos;
        let client = mail_ui_kit::live::client();
        let looks = looks.clone();
        let dirs = try_consume_context::<WindowDirs>();
        let place = try_consume_context::<BrandCache>();
        let from = from.clone();
        async move {
            let (Some(dirs), Some(BrandCache(dir)), Some(raw)) = (dirs, place, body) else {
                return;
            };
            let found = local(
                &client,
                &looks,
                message,
                raw,
                logos,
                dirs.config.clone(),
                dir.clone(),
                from.clone(),
            )
            .await;
            let png = match found {
                Local::Drawn(png) => Some(png),
                Local::Ask(anchors, results) => ask(&anchors, &results, &from, &dir).await,
                Local::Nothing => None,
            };
            if let Some(png) = png {
                logo.set(Some(format!(
                    "data:image/png;base64,{}",
                    base64::engine::general_purpose::STANDARD.encode(png)
                )));
            }
        }
    });
    logo
}

/// Look the sender's domain up with the system's resolver.
async fn ask(
    anchors: &[email_crypto::smime::Certificate],
    results: &email_headers::AuthenticationResults,
    from: &str,
    dir: &std::path::Path,
) -> Option<Vec<u8>> {
    // Building the resolver and the client blocks, so it is not done on the window's thread; the
    // first lookup waits for it and the rest find it built.
    let shared = tokio::task::spawn_blocking(mail_core::client::bimi::shared)
        .await
        .ok()??;
    let lookup = Lookup {
        dns: &shared.dns,
        http: &shared.http,
        anchors,
        now: jiff::Timestamp::now(),
    };
    mail_core::client::bimi::brand_logo(Setting::On, Some(results), from, &lookup, dir).await
}

/// How many px across an avatar of `size` is: the UI kit's `data-size`, which it keeps to itself. A
/// logo stands where the avatar would, at the same size.
fn side_of(size: AvatarSize) -> u8 {
    match size {
        AvatarSize::Size16 => 16,
        AvatarSize::Size18 => 18,
        AvatarSize::Size20 => 20,
        AvatarSize::Size22 => 22,
        AvatarSize::Size26 => 26,
        AvatarSize::Size28 => 28,
        AvatarSize::Size30 => 30,
        AvatarSize::Size34 => 34,
        AvatarSize::Size48 => 48,
        AvatarSize::Size64 => 64,
    }
}

/// The photo on the sender's card in Contacts, read off the frame; `None` before,
/// and for a sender whose card has none written in.
fn use_card_photo(from: String) -> Signal<Option<String>> {
    let mut photo = use_signal(|| None::<String>);
    let _find = use_resource(move || {
        let client = mail_ui_kit::live::client();
        let from = from.clone();
        async move {
            if let Some(src) = mail_ui_kit::book::photo(&client, &from).await {
                photo.set(Some(src));
            }
        }
    });
    photo
}

/// The message header's avatar: the photo on the sender's card when there is one, else their
/// logo when there is one, else the UI kit's avatar with their initial. Keyed by its parent on the
/// message and its body, as the checks line is.
#[component]
pub fn ReaderAvatar(
    message: MessageId,
    body: Option<BlobHash>,
    from: String,
    face: ui_components::components::content::avatar::AvatarFace,
) -> Element {
    let photo = use_card_photo(from.clone());
    let logo = use_brand_logo(message, body, from.clone());
    if let Some(src) = photo() {
        let alt = mail_ui_model::copy::aria::photo_of(&from);
        let side = side_of(face.size);
        return rsx! {
            div { class: "reader-av reader-logo", style: "width: {side}px; height: {side}px;",
                img { src: "{src}", alt: "{alt}" }
            }
        };
    }
    match logo() {
        Some(src) => {
            let alt = format!("Logo of {}", domain_of(&from).unwrap_or_default());
            let side = side_of(face.size);
            rsx! {
                div { class: "reader-av reader-logo", style: "width: {side}px; height: {side}px;",
                    img { src: "{src}", alt: "{alt}" }
                }
            }
        }
        None => rsx! {
            div { class: "reader-av",
                ui_components::components::content::avatar::Avatar { initial: face.initial, size: face.size, tone: face.tone }
            }
        },
    }
}
