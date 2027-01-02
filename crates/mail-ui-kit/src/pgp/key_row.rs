//! One OpenPGP key in the keys Settings lists, its actions, and the questions the page
//! asks again before an act that cannot be undone — for the certificates' rows too.

use crate::style::css;
use std::path::PathBuf;
use ui_components::base::press::{PointerButton, Press};
use ui_components::components::content::label::LabelRole;
use ui_components::components::content::text_runs::RunTone;
use ui_components::components::controls::button_model::Answers;
use ui_components::components::lists::row::size::RowSize;
use ui_components::components::menus::item::item::MenuItem as Line;
use ui_components::components::overlays::alert_model::{AlertButton, AlertRole, AlertStyle};
use ui_components::components::overlays::sheet_width::SheetWidth;
use ui_components::prelude::*;
use ui_components::root::common::Common;
use ui_components::style::icon::family::PlateFamily;

use dioxus::prelude::*;
use email_crypto::{openpgp, smime};
use jiff::Timestamp;
use mail_domain::{KeySource, KeyTrust, PgpKey, SecretHeld};

use super::actions::{Act, Opened, RowActions, line};
use super::certs::CertJob;
use super::keys::Job;
use super::{Busy, Passphrase, cert_short, short, who};
use crate::common::tagged;
use crate::common::{in_card, tile};
use crate::press::{available, on_primary};
use mail_core::client::pgp::WithSecret;
use mail_logic::password::Password;
use mail_ui_model::copy::menus;

/// A question the page is asking before it acts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Confirm {
    Nothing,
    /// Write this key's secret half to a file.
    ExportSecret(openpgp::Fingerprint),
    /// Delete this key and its secret half.
    Delete(openpgp::Fingerprint),
    /// Delete this certificate and its private key.
    DeleteCert(smime::Fingerprint),
    /// The password of the PKCS#12 file at this path, to import it.
    Password(PathBuf),
}

/// What a [`Confirm`] asks about, as the store holds it.
#[derive(Debug, Clone)]
enum Asked {
    Key(PgpKey),
    Cert(mail_domain::SmimeCert),
}

/// Where a key came from, in words.
fn source(key: &PgpKey) -> &'static str {
    match key.source {
        KeySource::Generated => "made here",
        KeySource::Imported => "imported",
        KeySource::Wkd => "from its domain",
        KeySource::Autocrypt => "from their mail",
        KeySource::Gossip => "passed on by someone else",
    }
}

/// When a key was made and until when it holds, as far as that is recorded. A key whose dates
/// were never read says nothing of either, rather than "does not expire".
pub fn lifetime(key: &PgpKey, now: Timestamp) -> Vec<String> {
    let day = |at: Timestamp| at.strftime("%Y-%m-%d").to_string();
    let mut out = Vec::new();
    if let Some(created) = key.created {
        out.push(format!("created {}", day(created)));
    }
    match (key.created, key.expires) {
        (_, Some(expires)) if expires <= now => out.push(format!("expired {}", day(expires))),
        (_, Some(expires)) => out.push(format!("expires {}", day(expires))),
        (Some(_), None) => out.push("does not expire".to_owned()),
        (None, None) => {}
    }
    out
}

/// One key: who it is for, what is known of it, and its actions. An act that cannot be undone
/// sets `confirm`, and the page asks ([`Asking`]).
#[component]
pub fn KeyRow(pgp: PgpKey, confirm: Signal<Confirm>, run: Callback<Job>, busy: Busy) -> Element {
    let working = busy == Busy::Working;
    let fingerprint = pgp.fingerprint;
    let name = who(&pgp);
    let id = short(fingerprint);
    let mine = pgp.secret == SecretHeld::Held;
    let verified = pgp.trust == KeyTrust::Verified;
    // The row cuts its line short where it runs out: what an act changes stands first.
    let mut meta = vec![
        if verified {
            "verified by you"
        } else {
            "not verified"
        }
        .to_owned(),
    ];
    if mine {
        meta.push("secret key held here".to_owned());
    }
    meta.push(pgp.emails.join(", "));
    meta.extend(lifetime(&pgp, Timestamp::now()));
    meta.push(format!("added {}", pgp.first_seen.strftime("%Y-%m-%d")));
    meta.push(source(&pgp).to_owned());
    let meta = meta
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let mut confirm = confirm;
    let mut opened = use_signal(|| Opened::Closed);
    let can = available(!working);
    let mut items = vec![
        line(Act::Copy, menus::COPY_PUBLIC_KEY, Some(Icon::Copy)),
        line(Act::Save, menus::SAVE_PUBLIC_KEY, Some(Icon::Download)).with_availability(can),
    ];
    if mine {
        items.push(
            line(Act::ExportSecret, menus::EXPORT_SECRET_KEY, Some(Icon::Key))
                .with_availability(can),
        );
    }
    if verified {
        items.push(
            line(Act::Unverify, menus::REMOVE_VERIFICATION, Some(Icon::X)).with_availability(can),
        );
    } else {
        items.push(
            line(Act::Verify, menus::MARK_VERIFIED, Some(Icon::CircleCheck))
                .with_tip(menus::CHECK_THE_FINGERPRINT)
                .with_availability(can),
        );
    }
    items.push(Line::Separator);
    items.push(line(Act::Delete, menus::DELETE, Some(Icon::Trash)).with_availability(can));
    let onpick = move |act: Act| match act {
        Act::Copy => match mail_core::client::pgp::keys::export_public(&pgp) {
            Ok(armored) => crate::host::Host::copy_saying(&armored, "Public key copied"),
            Err(why) => {
                log::warn!("a copy could not be made: {why}");
                crate::host::not_copied();
            }
        },
        Act::Save => run.call(Job::SavePublic(pgp.clone())),
        Act::ExportSecret => confirm.set(Confirm::ExportSecret(fingerprint)),
        Act::Verify => run.call(Job::Verify(fingerprint, KeyTrust::Verified)),
        Act::Unverify => run.call(Job::Verify(fingerprint, KeyTrust::Unverified)),
        Act::Delete if pgp.secret == SecretHeld::Held => confirm.set(Confirm::Delete(fingerprint)),
        Act::Delete => run.call(Job::Delete(pgp.clone(), WithSecret::Refuse)),
        Act::Trust | Act::Distrust => {}
    };
    let actions = rsx! {
        RowActions { label: mail_ui_model::copy::aria::actions_for(&id.to_string()), items, opened, onpick }
    };
    let title = TextLine::Runs(vec![
        TextRun::new(name, RunTone::Strong),
        TextRun::new(format!("  {id}"), RunTone::Faint),
    ]);
    rsx! {
        Row {
            leading: if mine {
                tile(Icon::Key, PlateFamily::Amber)
            } else {
                tile(Icon::Mail, PlateFamily::Blue)
            },
            title,
            detail: Some(TextLine::from(meta)),
            size: RowSize::Settings,
            accessory: Accessory::Slot(actions),
            // A right click anywhere on the row opens its menu at the pointer.
            onclick: move |press: Press| {
                if press.button == PointerButton::Secondary {
                    opened.set(Opened::At(press.at));
                }
            },
            common: tagged("mine", if mine { "yes" } else { "no" }),
        }
    }
}

/// The question the page is asking, if any: the UI kit's alert before an act that cannot be undone,
/// or a sheet for an identity file's password. The key or certificate is read again by its
/// fingerprint, so a question about one that is gone asks nothing.
#[component]
pub fn Asking(confirm: Signal<Confirm>, run: Callback<Job>, busy: Busy) -> Element {
    let mut confirm = confirm;
    // What the question is about, read off the frame each time the question changes.
    let mut asked = use_signal(|| None::<Asked>);
    let _reading = use_resource(move || {
        let client = crate::live::client();
        let question = confirm();
        async move {
            let read = match question {
                Confirm::ExportSecret(fingerprint) | Confirm::Delete(fingerprint) => client
                    .stored()
                    .pgp_key(fingerprint)
                    .await
                    // A key that cannot be read is as good as gone: nothing is asked.
                    .ok()
                    .flatten()
                    .map(Asked::Key),
                Confirm::DeleteCert(fingerprint) => client
                    .stored()
                    .smime_cert(fingerprint)
                    .await
                    // A certificate that cannot be read is as good as gone: nothing is asked.
                    .ok()
                    .flatten()
                    .map(Asked::Cert),
                Confirm::Nothing | Confirm::Password(_) => None,
            };
            asked.set(read);
        }
    });
    let cancel = move || {
        AlertButton::new(
            "Cancel",
            AlertRole::Cancel,
            EventHandler::new(move |()| confirm.set(Confirm::Nothing)),
        )
    };
    match confirm() {
        Confirm::Nothing => rsx! {},
        Confirm::ExportSecret(fingerprint) => {
            let Some(Asked::Key(key)) = asked()
                .filter(|read| matches!(read, Asked::Key(key) if key.fingerprint == fingerprint))
            else {
                return rsx! {};
            };
            let title = format!("Export the Secret Key of {}?", who(&key));
            rsx! {
                Alert {
                    title,
                    message: Some(TextLine::from("Anyone with this file can read your mail and sign as you. Keep it offline.")),
                    style: AlertStyle::Warning,
                    buttons: vec![
                        AlertButton::new("Save the Secret Key…", AlertRole::Normal, EventHandler::new(move |()| {
                            confirm.set(Confirm::Nothing);
                            run.call(Job::SaveSecret(key.clone()));
                        })),
                        cancel(),
                    ],
                }
            }
        }
        Confirm::Delete(fingerprint) => {
            let Some(Asked::Key(key)) = asked()
                .filter(|read| matches!(read, Asked::Key(key) if key.fingerprint == fingerprint))
            else {
                return rsx! {};
            };
            let id = short(fingerprint);
            rsx! {
                Alert {
                    title: format!("Delete {id}?"),
                    message: Some(TextLine::from(format!("Its secret key is deleted too. {}", mail_ui_model::copy::confirm::CANT_BE_UNDONE))),
                    style: AlertStyle::Critical,
                    buttons: vec![
                        AlertButton::new("Delete", AlertRole::Destructive, EventHandler::new(move |()| {
                            confirm.set(Confirm::Nothing);
                            run.call(Job::Delete(key.clone(), WithSecret::Confirmed));
                        })),
                        cancel(),
                    ],
                }
            }
        }
        Confirm::DeleteCert(fingerprint) => {
            let Some(Asked::Cert(cert)) = asked().filter(
                |read| matches!(read, Asked::Cert(cert) if cert.fingerprint == fingerprint),
            ) else {
                return rsx! {};
            };
            let id = cert_short(fingerprint);
            rsx! {
                Alert {
                    title: format!("Delete {id}?"),
                    message: Some(TextLine::from(format!("Its private key is deleted too. {}", mail_ui_model::copy::confirm::CANT_BE_UNDONE))),
                    style: AlertStyle::Critical,
                    buttons: vec![
                        AlertButton::new("Delete", AlertRole::Destructive, EventHandler::new(move |()| {
                            confirm.set(Confirm::Nothing);
                            run.call(Job::Cert(CertJob::Delete(cert.clone(), WithSecret::Confirmed)));
                        })),
                        cancel(),
                    ],
                }
            }
        }
        Confirm::Password(path) => {
            let file = path.file_name().map_or_else(
                || path.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            );
            rsx! {
                Sheet {
                    label: "Import an Identity".to_owned(),
                    width: SheetWidth::Narrow,
                    common: in_card(),
                    onclose: move |()| confirm.set(Confirm::Nothing),
                    div { class: css::sheet_form,
                        Label { text: mail_ui_model::copy::help::identity_file(&file), role: LabelRole::Secondary }
                        Passphrase {
                            act: "Import".to_owned(),
                            noun: mail_ui_model::copy::fields::PASSWORD.to_owned(),
                            working: busy,
                            on_unlock: move |password: Password| {
                                confirm.set(Confirm::Nothing);
                                run.call(Job::Cert(CertJob::ImportWith(path.clone(), password)));
                            },
                        }
                        div { class: css::sheet_actions,
                            Button {
                                label: "Cancel",
                                answers: Answers::Escape,
                                onclick: on_primary(move || confirm.set(Confirm::Nothing)),
                                common: Common { aria_label: Some(format!("Cancel: Import {file}")), ..Common::default() },
                            }
                        }
                    }
                }
            }
        }
    }
}
