//! Under a message's head: what is wrong with its OpenPGP or S/MIME, and the passphrase field
//! when its OpenPGP key is locked.
//!
//! What is right with it is not said here: it is the head's glyph and its popover
//! (`ui::checks`), which read what this found from the app's `Looks`. Only a signature that does
//! not check, one that is not to be believed, and a message that could not be opened are drawn
//! under the head, as banners nobody can miss. A message encrypted to a key not here has no body
//! to show, so its banner says so and offers the account's page, where the key is imported.

use crate::banner::BannerButton;
use crate::style::css;
use dioxus::prelude::*;
use mail_domain::{AccountId, BlobHash, MessageId};
use mail_ui_model::copy;
use std::sync::Arc;
use ui_components::components::content::label::{LabelRole, LabelStyle};
use ui_components::components::overlays::inline_banner::InlineBanner;
use ui_components::prelude::*;

use super::said::{Said, Tone};
use super::{Busy, Look, Scheme, Unlock, cached, lookup, seams, short, unlock};
use mail_core::client::Watch;
use mail_core::client::message::Looks;
use mail_logic::password::Password;

/// One message's protection, once it is known.
///
/// Draws nothing until then: finding out reads the stored blob and may decrypt, so it runs off
/// the frame and lands here, or is already kept from the last time the message was open.
/// Keyed by the reader on the message and its body, so one message's words are never drawn under
/// another. It is opened again when the keys held change. `account` is the one the message is
/// in, and `from` the sender the reader shows, which a signer is held against. `landed` is the reader's: moved when anything but a plain message is found, so the
/// reader draws the body it opened to, and the head its glyph.
#[component]
pub fn Seal(
    message: MessageId,
    account: AccountId,
    body: Option<BlobHash>,
    from: Option<String>,
    landed: Signal<u64>,
) -> Element {
    let looks = crate::cache::use_looks();
    let mut known = use_signal({
        let (looks, from) = (looks.clone(), from.clone());
        move || cached(&looks, message, body, from.as_deref())
    });
    let working = use_signal(|| Busy::Idle);
    let _look = use_resource({
        let (looks, from) = (looks.clone(), from.clone());
        move || {
            // A key imported since lets a message open that could not.
            let _ = crate::live::moved_for(Watch::KEYS);
            let client = crate::live::client();
            let secrets = seams().secrets;
            let (looks, from) = (looks.clone(), from.clone());
            async move {
                // Found already, by an earlier reader or by the frame's own rendering off the
                // thread, which can land between the head's render and this one's: the head
                // read the cache before it was filled, so it is told all the same.
                let found = match cached(&looks, message, body, from.as_deref()) {
                    Some(had) => had,
                    None => lookup(&looks, &client, &secrets, message, body, from.as_deref()).await,
                };
                let shows = redraws(&found);
                if known.peek().as_ref() != Some(&found) {
                    known.set(Some(found));
                }
                if shows {
                    let mut landed = landed;
                    landed += 1;
                }
            }
        }
    });
    // Made here, not in the field: a task spawned from a component that is gone is dropped with
    // it, and a callback runs in the scope that made it.
    let on_unlock = use_callback(move |passphrase: Password| {
        open_with(
            looks.clone(),
            Sealed {
                message,
                body,
                from: from.clone(),
            },
            passphrase,
            known,
            working,
            landed,
        )
    });
    match known() {
        None | Some(Look::Plain) => rsx! {},
        Some(Look::Failed(why)) => rsx! {
            div { class: css::seal, role: "status", aria_label: "Signature and encryption",
                InlineBanner { severity: Severity::Danger, text: why.clone() }
            }
        },
        Some(Look::Opened(opened)) => {
            let wrong: Vec<Said> = opened
                .said
                .into_iter()
                .filter(|said| is_wrong(said.tone))
                .collect();
            if wrong.is_empty() {
                return rsx! {};
            }
            let scheme = opened.scheme;
            rsx! {
                div { class: css::seal, role: "status", aria_label: scheme.name(),
                    for (at, said) in wrong.into_iter().enumerate() {
                        if said.tone == Tone::Shut {
                            {shut_line(at, said, scheme, account.clone())}
                        } else {
                            {said_line(at, said)}
                        }
                    }
                }
            }
        }
        Some(Look::Locked { key, tried }) => {
            let prompt = format!("Passphrase for key {}", short(key));
            rsx! {
                div { class: css::seal, role: "status", aria_label: "OpenPGP",
                    Unlock {
                        prompt,
                        tried,
                        act: "Unlock".to_owned(),
                        working: working(),
                        on_unlock: move |passphrase| on_unlock.call(passphrase),
                    }
                }
            }
        }
    }
}

/// Whether what was found changes what the reader draws: a body to show, or a glyph in the
/// head. A plain message changes nothing.
fn redraws(found: &Look) -> bool {
    !matches!(found, Look::Plain)
}

/// Whether a line about a message's protection says something is wrong, and so is drawn under
/// its head rather than kept for the popover.
fn is_wrong(tone: Tone) -> bool {
    matches!(tone, Tone::Bad | Tone::Warn | Tone::Shut)
}

/// The banner over a message encrypted to a key not held: why there is nothing to read, and the
/// way to `account`'s page of Settings, where a key or certificate is imported.
fn shut_line(at: usize, said: Said, scheme: Scheme, account: AccountId) -> Element {
    let (label, detail) = match scheme {
        Scheme::OpenPgp => (
            copy::controls::IMPORT_KEY,
            copy::status::protection::IMPORT_KEY_TO_READ,
        ),
        Scheme::Smime => (
            copy::controls::IMPORT_CERTIFICATE,
            copy::status::protection::IMPORT_CERTIFICATE_TO_READ,
        ),
    };
    rsx! {
        InlineBanner {
            key: "{at}",
            severity: Severity::Warn,
            text: said.text,
            detail: Some(TextLine::from(detail)),
            actions: Some(rsx! {
                BannerButton {
                    label,
                    onpress: move |()| crate::settings_at::open_account(account.clone()),
                }
            }),
        }
    }
}

/// The message a passphrase opens: its stored bytes, and the address its From names.
struct Sealed {
    message: MessageId,
    body: Option<BlobHash>,
    from: Option<String>,
}

/// Open the message again with `passphrase`, off the frame, and say what that found.
fn open_with(
    looks: Arc<Looks>,
    sealed: Sealed,
    passphrase: Password,
    mut known: Signal<Option<Look>>,
    mut working: Signal<Busy>,
    mut landed: Signal<u64>,
) {
    if *working.peek() == Busy::Working {
        return;
    }
    working.set(Busy::Working);
    let client = crate::live::client();
    let secrets = seams().secrets;
    // Spawned from a press, which is where a task is polled.
    spawn(async move {
        let Sealed {
            message,
            body,
            from,
        } = sealed;
        let from = from.as_deref();
        let found = unlock(&looks, &client, &secrets, message, body, passphrase, from).await;
        let shows = redraws(&found);
        known.set(Some(found));
        working.set(Busy::Idle);
        if shows {
            landed += 1;
        }
    });
}

/// One thing the reader says about a message's protection: a signature that does not check is a
/// banner nobody can miss, one that is believed only in part a warning, as is a message that
/// cannot be read here; the rest are a line in the status colour that fits.
pub fn said_line(at: usize, said: Said) -> Element {
    match said.tone {
        Tone::Bad => {
            rsx! { InlineBanner { key: "{at}", severity: Severity::Danger, text: said.text } }
        }
        Tone::Warn | Tone::Shut => {
            rsx! { InlineBanner { key: "{at}", severity: Severity::Warn, text: said.text } }
        }
        Tone::Good => rsx! { Label { key: "{at}", text: said.text, severity: Some(Severity::Ok) } },
        Tone::Unknown => {
            rsx! { Label { key: "{at}", text: said.text, severity: Some(Severity::Warn) } }
        }
        Tone::Plain => rsx! { Label { key: "{at}", text: said.text, role: LabelRole::Secondary } },
        Tone::Detail => rsx! {
            Label { key: "{at}", text: said.text, role: LabelRole::Secondary, style: LabelStyle::Footnote }
        },
    }
}
