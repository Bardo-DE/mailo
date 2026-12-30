//! Contact sync, where it is set: an account's switch on its own page ([`AccountContacts`]), for one
//! whose provider has contacts, and the address books added on their own, in Contacts › Address
//! Books ([`BooksPage`]); each with when it last synced, what went wrong, and Sync Now. It only
//! draws and says what `mail_core::client`'s contact sync answers.

use crate::settings::field::leave_field;
use dioxus::prelude::*;
use mail_core::client::SecretText;
use mail_core::client::account::direct::WAIT;
use mail_core::client::calls::{KeptBook, Run, SyncState, SyncedAccount};
use mail_core::client::contacts::{Ask, ConsentError, Failure, OnRemove, Target};
use mail_domain::AccountId;
use mail_ui_kit::common::refusal;
use mail_ui_kit::motion::{Follow, tell};
use mail_ui_kit::press::on_primary;
use mail_ui_model::copy;
use std::collections::BTreeSet;
use std::sync::Arc;
use ui_components::components::fields::field_row::FieldRow;
use ui_components::components::fields::text_field_model::FieldKind;
use ui_components::components::overlays::alert_model::{AlertButton, AlertRole, AlertStyle};
use ui_components::prelude::*;
use ui_components::root::common::Common;

use super::page::key_of;

/// The element id of the switch of the account `id`.
pub fn switch_id(id: &AccountId) -> String {
    format!("contacts-sync-on-{}", key_of(&id.to_string()))
}

/// What is being worked on, by account or source, and the count of changes made here.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Work {
    busy: Signal<BTreeSet<String>>,
    edits: Signal<u64>,
    start: Callback<Task>,
}

type Task = std::pin::Pin<Box<dyn Future<Output = ()>>>;

/// The work of the page that calls this, counted in `edits`. Its tasks are that page's, so a
/// sign-in in the browser is waited for when what started it is no longer drawn, as when the
/// page turns to another account.
pub fn use_work(edits: Signal<u64>) -> Work {
    Work {
        busy: use_signal(BTreeSet::new),
        edits,
        start: use_callback(|task: Task| {
            spawn(task);
        }),
    }
}

impl Work {
    fn is_busy(&self, key: &str) -> bool {
        self.busy.read().contains(key)
    }

    /// Run `work` on the pane, saying what it says went wrong.
    fn run(mut self, key: String, work: impl Future<Output = Result<(), String>> + 'static) {
        self.busy.write().insert(key.clone());
        self.start.call(Box::pin(async move {
            let done = work.await;
            self.busy.write().remove(&key);
            *self.edits.write() += 1;
            if let Err(why) = done {
                tell(why, Follow::Nothing);
            }
        }));
    }

    fn turn_on(self, account: AccountId, ask: Ask) {
        let client = mail_ui_kit::live::client();
        self.run(account.to_string(), async move {
            let browse = Arc::new(|url: &str| webbrowser::open(url));
            client
                .contact_sync()
                .turn_on(account, ask, browse, WAIT)
                .await
                .map_err(|why| consent_said(&why))
        });
    }

    fn turn_off(self, account: AccountId) {
        let client = mail_ui_kit::live::client();
        self.run(account.to_string(), async move {
            client
                .contact_sync()
                .turn_off(account)
                .await
                .map_err(String::from)
        });
    }

    fn sync_now(self, source: String) {
        let client = mail_ui_kit::live::client();
        self.run(source.clone(), async move {
            client
                .contact_sync()
                .sync_now(source)
                .await
                .map_err(String::from)
        });
    }
}

/// Why contact sync was not turned on, in the window's words.
fn consent_said(why: &ConsentError) -> String {
    use copy::errors;
    match why {
        ConsentError::NotOffered => errors::CONTACTS_NOT_OFFERED.to_owned(),
        ConsentError::NoClient => errors::needs_client_id(errors::THIS_ACCOUNT),
        ConsentError::Declined => errors::CONTACTS_CANCELLED.to_owned(),
        ConsentError::TimedOut => errors::CONTACTS_TIMED_OUT.to_owned(),
        ConsentError::NoContacts => errors::CONTACTS_NOT_GIVEN.to_owned(),
        ConsentError::NoMail => errors::CONTACTS_LEFT_OUT_MAIL.to_owned(),
        ConsentError::OtherAccount { asked, signed } => {
            errors::contacts_other_account(asked, signed)
        }
        ConsentError::Browser(why)
        | ConsentError::Network(why)
        | ConsentError::Store(why)
        | ConsentError::Refused(why) => errors::contacts_not_turned_on(why),
    }
}

/// Whether only the person can mend `failure` by signing in.
fn needs_sign_in(failure: Option<Failure>) -> bool {
    matches!(failure, Some(Failure::SignIn | Failure::Permission))
}

fn failure_said(failure: Failure) -> &'static str {
    use copy::errors;
    match failure {
        Failure::SignIn => errors::CONTACTS_SIGN_IN,
        Failure::Permission => errors::CONTACTS_PERMISSION,
        Failure::Unreachable => errors::CONTACTS_UNREACHABLE,
        Failure::Refused => errors::CONTACTS_REFUSED,
        Failure::Keyring => errors::CONTACTS_KEYRING,
        Failure::Other => errors::CONTACTS_FAILED,
    }
}

/// How a source has been going, in one line.
fn run_said(run: &Run) -> String {
    match (run.failure, run.done_at) {
        (Some(failure), _) => failure_said(failure).to_owned(),
        (None, Some(done)) => {
            let ago = jiff::Timestamp::now().duration_since(done).as_secs();
            // A time ahead of the clock reads as just now.
            copy::status::contacts_synced(u64::try_from(ago).unwrap_or(0))
        }
        (None, None) => copy::status::CONTACTS_NOT_SYNCED.to_owned(),
    }
}

/// The Address Books page.
#[component]
pub fn BooksPage(edits: Signal<u64>) -> Element {
    let work = use_work(edits);
    let mut removing = use_signal(|| None::<(Target, String)>);
    let found = use_resource(move || {
        let _ = edits();
        let _ = mail_ui_kit::live::moved_for(mail_core::client::Watch::CONTACTS);
        async move { mail_ui_kit::live::client().contact_sync().state().await }
    });
    let (state, unread) = match &*found.read() {
        Some(Ok(state)) => (state.clone(), None),
        Some(Err(why)) => (SyncState::default(), Some(why.to_string())),
        None => (SyncState::default(), None),
    };
    let SyncState { books, .. } = state;
    rsx! {
        Form {
            if let Some(why) = unread {
                FieldRow { label: why }
            }
            if !books.is_empty() {
                FormSection {
                    for book in books {
                        BookRow { key: "{book.url}", book, work, removing }
                    }
                }
            }
            AddBook { work }
        }
        if let Some((target, name)) = removing() {
            Alert {
                title: copy::confirm::remove_book(&name),
                message: Some(TextLine::from(copy::confirm::REMOVE_BOOK_CONTACTS)),
                style: AlertStyle::Critical,
                buttons: vec![
                    remove_button(copy::controls::KEEP_CONTACTS, AlertRole::Normal, &target, OnRemove::Keep, work, removing),
                    remove_button(copy::controls::REMOVE_CONTACTS, AlertRole::Destructive, &target, OnRemove::Remove, work, removing),
                    AlertButton::new(
                        copy::controls::CANCEL,
                        AlertRole::Cancel,
                        EventHandler::new(move |()| removing.set(None)),
                    ),
                ],
            }
        }
    }
}

/// The contacts of `account`, on its page: nothing for one whose provider has none.
#[component]
pub fn AccountContacts(account: AccountId, work: Work) -> Element {
    let found = use_resource(move || {
        let _ = (work.edits)();
        let _ = mail_ui_kit::live::moved_for(mail_core::client::Watch::CONTACTS);
        async move { mail_ui_kit::live::client().contact_sync().state().await }
    });
    let synced = found.read().as_ref().and_then(|state| {
        // A state that cannot be read offers no switch; Address Books says why.
        let accounts = &state.as_ref().ok()?.accounts;
        accounts.iter().find(|synced| synced.id == account).cloned()
    });
    let Some(synced) = synced else {
        return rsx! {};
    };
    rsx! {
        FormSection {
            AccountRows { account: synced, work }
        }
    }
}

fn remove_button(
    label: &'static str,
    role: AlertRole,
    target: &Target,
    contacts: OnRemove,
    work: Work,
    mut removing: Signal<Option<(Target, String)>>,
) -> AlertButton {
    let target = target.clone();
    AlertButton::new(
        label,
        role,
        EventHandler::new(move |()| {
            removing.set(None);
            let client = mail_ui_kit::live::client();
            let target = target.clone();
            work.run(format!("{target:?}"), async move {
                client
                    .contact_sync()
                    .remove_book(target, contacts)
                    .await
                    .map_err(String::from)
            });
        }),
    )
}

/// One account: its switch, and while it is on, what it brings and where that is changed.
#[component]
fn AccountRows(account: SyncedAccount, work: Work) -> Element {
    let SyncedAccount {
        id,
        address,
        provider,
        on,
        run,
    } = account;
    let busy = work.is_busy(&id.to_string());
    let status = match (&run, on) {
        _ if busy => copy::status::CONTACTS_WORKING.to_owned(),
        (Some(run), true) => run_said(run),
        _ => copy::status::CONTACTS_OFF.to_owned(),
    };
    let failed = run.as_ref().and_then(|run| run.failure);
    let switched = id.clone();
    let again = id.clone();
    rsx! {
        FieldRow {
            label: copy::fields::SYNC_CONTACTS,
            help: Some(TextLine::from(status)),
            Toggle {
                label: copy::aria::sync_contacts_of(&address),
                value: if on || busy { Check::On } else { Check::Off },
                onchange: move |next| match next {
                    Check::On => work.turn_on(switched.clone(), Ask::IfMissing),
                    _ => work.turn_off(switched.clone()),
                },
                common: Common { id: Some(switch_id(&id)), ..Common::default() },
            }
        }
        if let Some(run) = run.filter(|_| on) {
            FieldRow {
                label: TextLine::from(copy::status::contacts_read_only(&provider)),
                if needs_sign_in(failed) {
                    Button {
                        label: copy::controls::SIGN_IN_FOR_CONTACTS,
                        onclick: on_primary(move || work.turn_on(again.clone(), Ask::Again)),
                        common: Common {
                            aria_label: Some(copy::aria::sign_in_for_contacts(&address)),
                            ..Common::default()
                        },
                    }
                }
                Button {
                    label: copy::controls::SYNC_NOW,
                    onclick: on_primary(move || work.sync_now(run.source.clone())),
                    common: Common {
                        aria_label: Some(copy::aria::sync_contacts_now(&address)),
                        ..Common::default()
                    },
                }
            }
        }
    }
}

/// One address book added on its own.
#[component]
fn BookRow(book: KeptBook, work: Work, removing: Signal<Option<(Target, String)>>) -> Element {
    let KeptBook {
        target, name, run, ..
    } = book;
    let busy = run.as_ref().is_some_and(|run| work.is_busy(&run.source));
    let status = match &run {
        _ if busy => copy::status::CONTACTS_WORKING.to_owned(),
        Some(run) => run_said(run),
        None => copy::status::CONTACTS_NOT_KEPT.to_owned(),
    };
    let asked = (target, name.clone());
    rsx! {
        FieldRow {
            label: TextLine::from(name.clone()),
            help: Some(TextLine::from(status)),
            if let Some(run) = run {
                Button {
                    label: copy::controls::SYNC_NOW,
                    onclick: on_primary(move || work.sync_now(run.source.clone())),
                    common: Common {
                        aria_label: Some(copy::aria::sync_contacts_now(&name)),
                        ..Common::default()
                    },
                }
            }
            Button {
                label: copy::controls::REMOVE_BOOK,
                onclick: on_primary(move || removing.set(Some(asked.clone()))),
                common: Common {
                    aria_label: Some(copy::aria::remove_address_book(&name)),
                    ..Common::default()
                },
            }
        }
    }
}

/// The fields that add an address book on its own.
#[component]
fn AddBook(work: Work) -> Element {
    let mut url = use_signal(String::new);
    let mut user = use_signal(String::new);
    let mut password = use_signal(String::new);
    let busy = work.is_busy("add");
    // Add was pressed with a field empty, which each empty field then says.
    let mut tried = use_signal(|| false);
    let unfilled =
        move |value: String, why: &str| refusal((tried() && value.is_empty()).then_some(why));
    let add = move || {
        let (at, name, secret) = (
            url.peek().trim().to_owned(),
            user.peek().trim().to_owned(),
            password.peek().clone(),
        );
        if busy {
            return;
        }
        tried.set(at.is_empty() || name.is_empty() || secret.is_empty());
        if tried() {
            return;
        }
        let client = mail_ui_kit::live::client();
        work.run("add".to_owned(), async move {
            client
                .contact_sync()
                .add_book(at, name, SecretText::new(secret))
                .await
                .map_err(|why| copy::errors::book_not_added(&why.to_string()))?;
            url.set(String::new());
            user.set(String::new());
            password.set(String::new());
            Ok(())
        });
    };
    rsx! {
        FormSection { title: Some(copy::headers::ADD_ADDRESS_BOOK.to_owned()),
            FieldRow { label: copy::fields::BOOK_ADDRESS,
                TextField {
                    label: copy::fields::BOOK_ADDRESS,
                    value: url(),
                    placeholder: copy::fields::BOOK_ADDRESS_EXAMPLE,
                    validity: unfilled(url().trim().to_owned(), copy::errors::TYPE_A_BOOK_ADDRESS),
                    onkey: leave_field,
                    oninput: move |typed: String| url.set(typed),
                    common: Common { id: Some("contacts-sync-address".to_owned()), ..Common::default() },
                }
            }
            FieldRow { label: copy::fields::USER_NAME,
                TextField {
                    label: copy::fields::USER_NAME,
                    value: user(),
                    validity: unfilled(user().trim().to_owned(), copy::errors::TYPE_A_USER_NAME),
                    onkey: leave_field,
                    oninput: move |typed: String| user.set(typed),
                    common: Common { id: Some("contacts-sync-user".to_owned()), ..Common::default() },
                }
            }
            FieldRow { label: copy::fields::PASSWORD,
                TextField {
                    label: copy::fields::PASSWORD,
                    kind: FieldKind::Secure,
                    value: password(),
                    validity: unfilled(password(), copy::errors::TYPE_A_PASSWORD),
                    onkey: leave_field,
                    oninput: move |typed: String| password.set(typed),
                    common: Common { id: Some("contacts-sync-password".to_owned()), ..Common::default() },
                }
            }
            FieldRow { label: if busy { copy::status::CONTACTS_WORKING } else { "" },
                Button {
                    label: copy::controls::ADD_ADDRESS_BOOK,
                    onclick: on_primary(add),
                    common: Common { id: Some("contacts-sync-add".to_owned()), ..Common::default() },
                }
            }
        }
    }
}
