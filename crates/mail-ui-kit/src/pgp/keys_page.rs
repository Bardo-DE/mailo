//! The keys and certificates Settings lists: an account's own on its page (its Encryption
//! group), and every other on the Other Keys page under Privacy. OpenPGP keys come first, then
//! S/MIME certificates, each a row of the UI kit's list with its actions; under them, a list of its
//! own of what adds to them, a key to make when the account has none and Import for each kind;
//! and the questions asked before an act that cannot be undone (`key_row::Asking`).

use dioxus::prelude::*;
use mail_domain::SecretHeld;
use ui_components::components::lists::list::model::ListStyle;
use ui_components::components::lists::row::size::RowSize;
use ui_components::prelude::*;
use ui_components::root::common::Common;

use super::add_key::{AddKey, Adding};
use super::certs::{IMPORT, cert_items, quiet_item};
use super::key_row::{Asking, Confirm, KeyRow};
use super::keys::{Done, Job, keyless, ordered, work};
use super::{Busy, seams, who};
use crate::common::{Told, tagged};
use crate::press::{available, on_primary};
use mail_ui_model::copy;

/// Whose keys and certificates a [`KeysPage`] lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Whose {
    /// One account's own, by its address: what signs and decrypts its mail.
    Account(String),
    /// Every other: correspondents', authorities', and the user's own for an address no
    /// account here has.
    Others,
}

impl Whose {
    /// Whether a key or certificate for `emails`, whose secret half is `secret`, is listed here,
    /// `accounts` being the addresses of the accounts here, lowercased.
    pub fn lists(&self, emails: &[String], secret: SecretHeld, accounts: &[String]) -> bool {
        let own = |address: &str| secret == SecretHeld::Held && emails.iter().any(|e| e == address);
        match self {
            Whose::Account(address) => own(&address.to_lowercase()),
            Whose::Others => !accounts.iter().any(|address| own(address)),
        }
    }
}

/// What a page has read of the store: the keys and certificates, why a list could not be read,
/// and the addresses of the accounts that have no key of their own yet.
#[derive(Debug, Clone, Default)]
struct Read {
    keys: Vec<mail_domain::PgpKey>,
    failed: Option<String>,
    certs: Vec<mail_domain::SmimeCert>,
    certs_failed: Option<String>,
    keyless: Vec<String>,
}

impl Read {
    async fn of(client: &mail_core::client::Client, rows: &[crate::data::AccountRow]) -> Read {
        let unread = |why| {
            Some(crate::remedy::plainly(
                mail_ui_model::copy::errors::NOT_READ_HERE,
                why,
            ))
        };
        let (keys, failed) = match client.stored().pgp_keys().await {
            Ok(keys) => (ordered(keys), None),
            Err(why) => (Vec::new(), unread(why)),
        };
        let (certs, certs_failed) = match client.stored().smime_certs().await {
            Ok(certs) => (super::certs::ordered(certs), None),
            Err(why) => (Vec::new(), unread(why)),
        };
        Read {
            keys,
            failed,
            certs,
            certs_failed,
            keyless: keyless(client, rows).await,
        }
    }
}

/// The group: its rows, then what the last act came to under them.
#[component]
pub fn KeysPage(whose: Whose) -> Element {
    let mut said = use_signal(|| None::<Result<String, String>>);
    let mut busy = use_signal(|| Busy::Idle);
    let mut confirm = use_signal(|| Confirm::Nothing);
    let mut adding = use_signal(|| Adding::Nothing);
    let rows = crate::data::use_account_rows();
    // Which list a key or certificate belongs on depends on the accounts, so nothing is listed
    // until they are read: Other Keys would list an own certificate before its account is known.
    let known = crate::live::use_live(|| mail_core::client::query::Accounts);
    let accounts_read = known.read().value().is_some();
    let accounts: Vec<String> = rows
        .read()
        .iter()
        .filter(|row| !row.is_local())
        .map(|row| row.address.to_lowercase())
        .collect();
    // Read off the frame, again whenever the store moves (every change, and a toast's Undo that
    // puts a deleted key back, moves it) or the accounts change; nothing is
    // listed until the first read has ended and the accounts are known.
    let mut read = use_signal(|| None::<Read>);
    let _reading = use_resource(move || {
        let _ = crate::live::moved_for(
            mail_core::client::Watch::KEYS | mail_core::client::Watch::ACCOUNTS,
        );
        let rows = rows.read().clone();
        let client = crate::live::client();
        async move {
            read.set(Some(Read::of(&client, &rows).await));
        }
    });
    let loaded = read.read().clone().filter(|_| accounts_read);
    let Read {
        keys,
        failed,
        certs,
        certs_failed,
        keyless: make,
    } = loaded.clone().unwrap_or_default();
    let keys: Vec<_> = keys
        .into_iter()
        .filter(|key| whose.lists(&key.emails, key.secret, &accounts))
        .collect();
    let certs: Vec<_> = certs
        .into_iter()
        .filter(|cert| whose.lists(&cert.emails, cert.secret, &accounts))
        .collect();
    let make: Vec<String> = match &whose {
        Whose::Account(address) => make
            .into_iter()
            .filter(|keyless| keyless.eq_ignore_ascii_case(address))
            .collect(),
        Whose::Others => Vec::new(),
    };
    // Made here, so the task belongs to the page and not to a row a deletion takes away.
    let run = use_callback(move |job: Job| {
        if *busy.peek() == Busy::Working {
            return;
        }
        busy.set(Busy::Working);
        said.set(None);
        let client = crate::live::client();
        let seams = seams();
        let motion = crate::motion::motion();
        spawn(async move {
            match work(&client, &seams, job).await {
                Ok(Done::Said(text)) => said.set(Some(Ok(text))),
                Ok(Done::Password(path)) => confirm.set(Confirm::Password(path)),
                Ok(Done::Found(found)) => adding.set(Adding::Found(found)),
                // Said in the toast with its Undo; on the page only with no window to toast in.
                Ok(Done::Gone(text, restore)) => {
                    if let Err(text) = crate::motion::offer_restore(motion, text, *restore) {
                        said.set(Some(Ok(text)));
                    }
                }
                Err(why) => said.set(Some(Err(why))),
            }
            busy.set(Busy::Idle);
        });
    });
    let working = busy() == Busy::Working;
    let import_label = "Import from a File…";
    let nothing = keys.is_empty() && certs.is_empty() && make.is_empty();
    let mut items: Vec<ListItem<String>> = keys
        .into_iter()
        .map(|key| {
            let id = key.fingerprint.to_string();
            let name = who(&key);
            ListItem::row(
                id.clone(),
                name,
                rsx! { KeyRow { key: "{id}", pgp: key, confirm, run, busy: busy() } },
            )
        })
        .collect();
    // Why a list could not be read, or that the others have nothing, is a row of its own.
    let quiet = failed.or(certs_failed).or_else(|| {
        (nothing && loaded.is_some() && whose == Whose::Others)
            .then(|| copy::empty::NO_OTHER_KEYS.to_owned())
    });
    if let Some(quiet) = quiet {
        items.push(quiet_item(quiet));
    }
    let (cert_rows, cert_import) = cert_items(certs, confirm, run, busy());
    items.extend(cert_rows);
    // What adds to the list is a list of its own under it, as Add Account… is under the
    // accounts: a key to make, then Import for each kind.
    let mut adds: Vec<ListItem<String>> = Vec::new();
    for address in make {
        let label = format!("Make a key for {address}");
        let make = address.clone();
        adds.push(ListItem::row(
            format!(" make {address}"),
            label.clone(),
            rsx! {
                Row {
                    title: address.clone(),
                    common: tagged("wraps", "yes"),
                    size: RowSize::Settings,
                    accessory: Accessory::Slot(rsx! {
                        Button {
                            label: "Make a Key",
                            availability: available(!working),
                            onclick: on_primary(move || run.call(Job::Generate(make.clone()))),
                            common: Common { aria_label: Some(label.clone()), ..Common::default() },
                        }
                    }),
                }
            },
        ));
    }
    adds.push(ListItem::row(
        IMPORT.to_owned(),
        import_label.to_owned(),
        rsx! {
            Row {
                title: copy::fields::OPENPGP_KEY,
                common: tagged("wraps", "yes"),
                size: RowSize::Settings,
                accessory: Accessory::Slot(rsx! {
                    Button {
                        label: "Import…",
                        availability: available(!working),
                        onclick: on_primary(move || run.call(Job::Import)),
                        common: Common { aria_label: Some(import_label.to_owned()), ..Common::default() },
                    }
                }),
            }
        },
    ));
    adds.push(ListItem::row(
        " paste".to_owned(),
        copy::controls::PASTE_KEY.to_owned(),
        rsx! {
            Row {
                title: copy::fields::PASTED_KEY,
                common: tagged("wraps", "yes"),
                size: RowSize::Settings,
                accessory: Accessory::Slot(rsx! {
                    Button {
                        label: copy::controls::PASTE,
                        availability: available(!working),
                        onclick: on_primary(move || adding.set(Adding::Paste)),
                        common: Common { aria_label: Some(copy::controls::PASTE_KEY.to_owned()), ..Common::default() },
                    }
                }),
            }
        },
    ));
    // One's own keys are held here already: only someone else's is looked up.
    if whose == Whose::Others {
        adds.push(ListItem::row(
            " lookup".to_owned(),
            copy::controls::LOOK_UP_KEY.to_owned(),
            rsx! {
                Row {
                    title: copy::fields::KEY_BY_ADDRESS,
                    common: tagged("wraps", "yes"),
                    size: RowSize::Settings,
                    accessory: Accessory::Slot(rsx! {
                        Button {
                            label: copy::controls::LOOK_UP_MORE,
                            availability: available(!working),
                            onclick: on_primary(move || adding.set(Adding::LookUp)),
                            common: Common { aria_label: Some(copy::controls::LOOK_UP_KEY.to_owned()), ..Common::default() },
                        }
                    }),
                }
            },
        ));
    }
    adds.push(cert_import);
    let title = match whose {
        Whose::Account(_) => Some(copy::headers::ENCRYPTION.to_owned()),
        Whose::Others => None,
    };
    let empty = items.is_empty();
    rsx! {
        Told { title: mail_ui_model::copy::titles::KEYS_FAILED, said }
        // The group's title heads its first list: the keys, or with none, what adds one.
        if !items.is_empty() {
            FormSection { title: title.clone(),
                List::<String> { label: copy::headers::ENCRYPTION, items, style: ListStyle::Grouped }
            }
        }
        FormSection { title: if empty { title } else { None },
            List::<String> { label: copy::aria::ADD_A_KEY, items: adds, style: ListStyle::Grouped }
        }
        Asking { confirm, run, busy: busy() }
        AddKey { adding, run, busy: busy() }
    }
}
