//! Signing and encrypting from the composer: the warning bar that says, in words, what stands
//! between the protection chosen and Send, and the send that seals.
//!
//! What stands between them is [`mail_core::client::pgp::check`]'s or [`mail_core::client::smime::check`]'s answer, the
//! same one `mailo compose` gives, asked of the client as Send is pressed and never of the
//! keyring. Signing and encrypting themselves happen in [`super::life::queue`], off the thread
//! that draws, with an OpenPGP key's passphrase asked for in the bar when it has one. S/MIME's
//! private keys have none.

use ui_components::components::overlays::inline_banner::InlineBanner;
use ui_components::prelude::*;
use ui_components::root::common::Common;

use dioxus::prelude::*;
use email_crypto::openpgp::Fingerprint;
use jiff::Timestamp;
use mail_core::client::Client;
use mail_domain::Draft;

use mail_core::client::pgp::PgpError;
use mail_core::client::smime::SmimeError;
use mail_logic::password::Password;
use mail_ui_kit::pgp::{Busy, Passphrase, Scheme, Tried, WRONG, seams, short};
use mail_ui_kit::press::on_primary;

/// What the warning bar says about signing and encrypting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SealBar {
    Clear,
    /// OpenPGP encryption was asked for, and these recipients have no key to encrypt to.
    NoKeyFor(Vec<String>),
    /// The sending identity has no OpenPGP key of its own to sign or encrypt with.
    NoOwnKey(String),
    /// S/MIME encryption was asked for, and these recipients have no certificate to encrypt to.
    NoCertFor(Vec<String>),
    /// The sending identity has no current S/MIME certificate of its own.
    NoOwnCert(String),
    /// The sending identity's S/MIME certificate cannot be encrypted to, so the sent copy could
    /// not be read.
    OwnCertCannotEncrypt(String),
    /// Encryption was asked for with these blind recipients.
    Blind(Scheme, Vec<String>),
    /// Their domains are being asked for these recipients' OpenPGP keys.
    Looking(Vec<String>),
    /// The identity's OpenPGP key needs its passphrase.
    Locked {
        key: Fingerprint,
        tried: Tried,
    },
    /// Being signed and encrypted.
    Sealing,
}

/// What stands between `draft` and being sent as it asks, as the bar says it; `Clear` when
/// nothing does. Reads the client only.
pub(crate) async fn sealable(
    client: &Client,
    draft: &Draft,
    now: Timestamp,
) -> Result<SealBar, String> {
    let identity = client
        .compose()
        .identity_of(draft.account.clone(), Some(draft.identity))
        .await
        .map_err(|why| why.to_string())?;
    match client.pgp().check(draft, &identity, now).await {
        Ok(()) => {}
        Err(PgpError::NoKeyFor(addresses)) => return Ok(SealBar::NoKeyFor(addresses)),
        Err(PgpError::NoOwnKey(address)) => return Ok(SealBar::NoOwnKey(address)),
        Err(PgpError::BlindRecipients(addresses)) => {
            return Ok(SealBar::Blind(Scheme::OpenPgp, addresses));
        }
        Err(other) => return Err(other.to_string()),
    }
    Ok(match client.smime().check(draft, &identity, now).await {
        Ok(()) => SealBar::Clear,
        Err(SmimeError::NoCertFor(addresses)) => SealBar::NoCertFor(addresses),
        Err(SmimeError::NoOwnCert(address)) => SealBar::NoOwnCert(address),
        Err(SmimeError::OwnCertCannotEncrypt(address)) => SealBar::OwnCertCannotEncrypt(address),
        Err(SmimeError::BlindRecipients(addresses)) => SealBar::Blind(Scheme::Smime, addresses),
        Err(other) => return Err(other.to_string()),
    })
}

/// Ask each address's domain for its OpenPGP key, then ask again what stands in the way.
/// Only "Look up keys" asks. Returns the bar, and what the lookups found in words.
pub(crate) async fn look_up(
    client: &Client,
    lookup: std::sync::Arc<mail_ui_kit::pgp::Lookup>,
    draft: &Draft,
    addresses: &[String],
    now: Timestamp,
) -> Result<(SealBar, String), String> {
    let asking = async {
        let mut said = Vec::with_capacity(addresses.len());
        for address in addresses {
            said.push(match lookup(client.clone(), address.clone()).await {
                Ok(Some(key)) => format!("found {address}'s key {}", short(key.fingerprint)),
                Ok(None) => format!("{address}'s domain publishes no key"),
                Err(why) => format!("could not ask about {address}: {why}"),
            });
        }
        said
    };
    let said = mail_core::client::survive("looking up keys", asking)
        .await
        .ok_or_else(|| {
            format!(
                "The lookup stopped: {}",
                mail_ui_model::copy::errors::BROKE_OFF
            )
        })?;
    let bar = sealable(client, draft, now).await?;
    let mut sentence = said.join("; ");
    if let Some(first) = sentence.get(..1) {
        sentence = first.to_uppercase() + &sentence[1..];
    }
    Ok((bar, format!("{sentence}.")))
}

/// What the bar's buttons do. The page acts on them, because each ends in a send or a lookup
/// that must outlive the bar.
#[derive(Debug)]
pub(crate) enum BarAct {
    /// Take encryption off and send.
    WithoutEncryption,
    /// Take the protection off and send.
    Plain,
    LookUp(Vec<String>),
    /// Open Settings on the sending account's page: to make a key, or import a certificate.
    OpenKeys,
    Unlock(Password),
}

/// A button in the bar.
fn act(words: &'static str, on_act: EventHandler<BarAct>, what: fn() -> BarAct) -> Element {
    rsx! {
        Button {
            label: words.to_string(),
            onclick: on_primary(move || on_act.call(what())),
            common: Common { aria_label: Some(words.to_string()), ..Common::default() },
        }
    }
}

/// The signing and encrypting half of the warning bar: one banner, what stopped Send and what
/// could be done about it.
#[component]
pub(crate) fn SealWarn(bar: SealBar, on_act: EventHandler<BarAct>) -> Element {
    let without = "Send without encryption";
    let (severity, text, actions, detail) = match bar {
        SealBar::Clear => return rsx! {},
        // Work with no count: a small spinner leading the words, not a banner.
        SealBar::Sealing => {
            return rsx! {
                mail_ui_kit::pending::Pending { label: "Signing and encrypting…".to_owned() }
            };
        }
        SealBar::Looking(addresses) => {
            let listed = addresses.join(", ");
            return rsx! {
                mail_ui_kit::pending::Pending { label: format!("Looking up keys for {listed}…") }
            };
        }
        SealBar::NoKeyFor(addresses) => {
            let listed = addresses.join(", ");
            let look = "Look up keys";
            (
                Severity::Warn,
                format!("No OpenPGP key for {listed}"),
                rsx! {
                    Button {
                        label: look.to_string(),
                        onclick: on_primary(move || on_act.call(BarAct::LookUp(addresses.clone()))),
                        common: Common { aria_label: Some(look.to_string()), ..Common::default() },
                    }
                    {act(without, on_act, || BarAct::WithoutEncryption)}
                },
                None,
            )
        }
        SealBar::NoOwnKey(address) => (
            Severity::Warn,
            format!("No OpenPGP key for {address}"),
            rsx! {
                {act("Create a key…", on_act, || BarAct::OpenKeys)}
                {act("Send without OpenPGP", on_act, || BarAct::Plain)}
            },
            None,
        ),
        SealBar::NoCertFor(addresses) => {
            let listed = addresses.join(", ");
            // S/MIME has no directory to ask: a certificate arrives with its owner's signed mail.
            (
                Severity::Warn,
                format!("No S/MIME certificate for {listed}"),
                rsx! { {act(without, on_act, || BarAct::WithoutEncryption)} },
                None,
            )
        }
        SealBar::NoOwnCert(address) => (
            Severity::Warn,
            format!("No S/MIME certificate for {address}"),
            rsx! {
                {act("Import your certificate…", on_act, || BarAct::OpenKeys)}
                {act("Send without S/MIME", on_act, || BarAct::Plain)}
            },
            None,
        ),
        SealBar::OwnCertCannotEncrypt(address) => (
            Severity::Warn,
            format!("Your S/MIME certificate for {address} can\u{2019}t decrypt your copy"),
            rsx! { {act(without, on_act, || BarAct::WithoutEncryption)} },
            None,
        ),
        SealBar::Blind(_, addresses) => {
            let listed = addresses.join(", ");
            (
                Severity::Warn,
                format!("Encrypting would reveal your Bcc recipients ({listed})"),
                rsx! { {act(without, on_act, || BarAct::WithoutEncryption)} },
                None,
            )
        }
        SealBar::Locked { key, tried } => {
            let prompt = format!("Passphrase for key {}", short(key));
            (
                if tried == Tried::Wrong {
                    Severity::Danger
                } else {
                    Severity::Warn
                },
                prompt.clone(),
                rsx! {
                    Passphrase {
                        prompt,
                        act: "Unlock and send".to_owned(),
                        working: Busy::Idle,
                        on_unlock: move |passphrase| on_act.call(BarAct::Unlock(passphrase)),
                    }
                },
                (tried == Tried::Wrong).then(|| WRONG.to_owned()),
            )
        }
    };
    rsx! {
        InlineBanner {
            severity,
            icon: Some(Icon::Key),
            text,
            detail: detail.map(TextLine::from),
            actions,
        }
    }
}

/// Seal and queue the saved draft, awaited off the frame, with `passphrase` for its OpenPGP
/// key if one was typed. Answers what the send did: when it may leave, or the bar to show
/// instead. The passphrase is dropped when the send is done.
pub(crate) async fn seal_and_queue(
    client: Client,
    draft: mail_domain::DraftId,
    going: super::life::Going,
    remind: Option<Timestamp>,
    passphrase: Option<Password>,
) -> Result<Timestamp, Sealed> {
    let secrets = seams().secrets;
    // Whether a passphrase was handed to the key: a key locked after one was is locked for the
    // wrong one, and a key locked with none given needs one.
    let given = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    // The passphrase moves into the question and goes with it when the send is done.
    let ask = {
        let given = given.clone();
        move |_: Fingerprint| {
            let typed = passphrase.as_ref().map(|typed| typed.expose().to_owned());
            if typed.is_some() {
                given.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            typed
        }
    };
    let queued = super::life::queue_reminding(
        &client,
        &secrets,
        ask,
        draft,
        going,
        remind,
        Timestamp::now(),
    )
    .await;
    match queued {
        Ok(due) => Ok(due),
        Err(refused) => match refused.locked() {
            Some(key) => Err(Sealed::Locked {
                key,
                tried: if given.load(std::sync::atomic::Ordering::Relaxed) {
                    Tried::Wrong
                } else {
                    Tried::Nothing
                },
            }),
            None => Err(Sealed::Refused(refused.to_string())),
        },
    }
}

/// Why sealing did not queue the send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sealed {
    Locked { key: Fingerprint, tried: Tried },
    Refused(String),
}
