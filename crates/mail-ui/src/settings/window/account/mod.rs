//! Settings' Account pane, of the account whose tile is pressed ([`super::tiles`]). Its page has
//! what a person changes, most often first: what the account is called and whether it syncs
//! ([`edit`]), whether its new mail is announced, how often it is checked and how far back
//! ([`super::syncing`]), whether all its mail is downloaded ([`super::offline`]), its contacts'
//! sync, the name it sends as and its aliases ([`sends_as`]), its own keys and certificates
//! (`pgp::keys`), and, last and alone, Remove Account…. What is seldom looked at is on a page of
//! its own pushed over it ([`advanced`]).
//!
//! The servers are read, not edited. Remove asks first in the UI kit's alert, naming
//! how much mail goes and whether the server still has it. Only the
//! confirming button removes; Escape and Cancel leave the page as it was. A removal is waited for by
//! a task of the window's, so turning to another page does not cut it short. When it is done the offline setting forgets the account, the store
//! has moved and the page is the first account's: the links, the lists, the Spaces and the pressed
//! tile follow it, as they do for an account removed with `mailo account remove`. What the page
//! says is [`words`]'s.

pub mod advanced;
pub mod edit;
pub mod sends_as;
pub mod words;

use crate::settings::contacts::sync::{AccountContacts, Work, use_work};
use crate::settings::css;
use crate::settings::unsaved::leave;
use dioxus::prelude::*;
use futures_util::future::BoxFuture;
use mail_core::client::Storage;
use mail_core::client::survive;
use mail_domain::{AccountId, AuthPlan};
use mail_ui_kit::common::Problem;
use mail_ui_kit::data::{AccountRow, use_account_rows};
use mail_ui_kit::key_list::KeyList;
use mail_ui_kit::need::{Need, Needing, use_needs, use_stopped};
use mail_ui_kit::pgp::keys::Whose;
use mail_ui_kit::press::on_primary;
use mail_ui_kit::reauth::SIGN_IN;
use mail_ui_kit::view::{AccountAt, AccountStep, Shell};
use mail_ui_model::copy;
use mail_ui_model::settings::Assisted as Assisting;
use std::sync::Arc;
use ui_components::components::content::label::Label;
use ui_components::components::controls::button_model::Bezel;
use ui_components::components::fields::field_row::FieldRow;
use ui_components::components::overlays::alert_model::{AlertButton, AlertRole, AlertStyle};
use ui_components::prelude::*;
use ui_components::root::common::Common;
use ui_components::style::tokens::control_size::ControlSize;

/// What the button that asks says.
const ASK: &str = "Remove Account\u{2026}";

/// Ask an account's server how much of its storage is used: [`mail_core::client::testing::core::SyncOps::quota`], or
/// why it could not say.
pub type ReadStorage = Arc<
    dyn Fn(
            mail_core::client::Client,
            AccountId,
        ) -> BoxFuture<'static, Result<Option<Storage>, String>>
        + Send
        + Sync,
>;

/// What asks a server how full the account is, handed in as a context so tests reach their own and never the user's.
#[derive(Clone)]
pub struct Seams {
    pub storage: ReadStorage,
}

impl std::fmt::Debug for Seams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Seams")
    }
}

impl Seams {
    /// The servers asked: the launched window's, handed as a root context there
    /// (`launch::native`) and nowhere else.
    pub fn real() -> Seams {
        Seams {
            storage: remembered(
                Arc::new(|client, account| {
                    Box::pin(async move {
                        client
                            .net()
                            .quota(account)
                            .await
                            .map_err(mail_ui_kit::remedy::told)
                    })
                }),
                STORAGE_KEPT,
            ),
        }
    }

    /// A window's whose root handed none, as a test's does: no server to ask, so
    /// the page says nothing of storage and opens no socket.
    fn none() -> Seams {
        Seams {
            storage: Arc::new(|_, _| Box::pin(async { Ok(None) })),
        }
    }
}

/// How long a server's answer about an account's storage is kept: the page is opened again and
/// again, and each ask is a connection and a sign-in.
const STORAGE_KEPT: std::time::Duration = std::time::Duration::from_secs(300);

/// How long the page waits for a server to say how full the account is before it says nothing of
/// storage: a server that does not answer is not a reason to hold the row for good.
const STORAGE_WAIT: std::time::Duration = std::time::Duration::from_secs(20);

/// `ask`, but an answer is kept for `kept` and handed back to the next ask for the same account.
/// A server that failed to answer is asked again.
pub fn remembered(ask: ReadStorage, kept: std::time::Duration) -> ReadStorage {
    type Told = std::collections::HashMap<AccountId, (std::time::Instant, Option<Storage>)>;
    let told: Arc<std::sync::Mutex<Told>> = Arc::default();
    Arc::new(move |client, account| {
        let (ask, told) = (Arc::clone(&ask), Arc::clone(&told));
        Box::pin(async move {
            let now = std::time::Instant::now();
            let held = told
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .get(&account)
                .filter(|(at, _)| now.saturating_duration_since(*at) < kept)
                .map(|(_, storage)| *storage);
            if let Some(storage) = held {
                return Ok::<_, String>(storage);
            }
            let storage = ask(client, account.clone()).await?;
            told.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(account, (now, storage));
            Ok(storage)
        })
    })
}

/// What `ask` says of `account`'s storage, or nothing once `wait` has passed. The ask is not
/// stopped, only left behind: it is a task of the client's, and an answer that comes late is kept
/// for the next ask.
pub async fn asked_within(
    wait: std::time::Duration,
    ask: ReadStorage,
    client: mail_core::client::Client,
    account: AccountId,
) -> Option<Storage> {
    let asked = client.on_runtime(move |client| ask(client, account));
    let Ok(done) =
        tokio::time::timeout(wait, survive("asking how full an account is", asked)).await
    else {
        log::debug!("no storage for the account page: the server did not answer in time");
        return None;
    };
    done?
        // Said nowhere: the row is left out, and the page is no place for a server's trouble,
        // which the account's own status says when it matters.
        .unwrap_or_else(|why| {
            log::debug!("no storage for the account page: {why}");
            None
        })
}

fn seams() -> Seams {
    try_consume_context::<Seams>().unwrap_or_else(Seams::none)
}

/// The account's row, from the accounts the client keeps read. `None` once it is gone.
pub fn row_of(rows: &[AccountRow], account: &AccountId) -> Option<AccountRow> {
    rows.iter().find(|row| row.id == *account).cloned()
}

/// Move the page to `step`.
fn to(mut shell: Signal<Shell>, step: AccountStep) {
    shell.write().account_step = step;
}

/// The confirming button: remove the account, which takes how it was synced with it. Its page is
/// then the first account's. Added again, it is closed to assistants until opened again.
fn confirm(mut shell: Signal<Shell>, account: AccountId, address: String) {
    if shell.peek().account_step != AccountStep::Asking(account.clone()) {
        return;
    }
    let Some(client) = mail_ui_kit::live::try_client() else {
        return;
    };
    to(shell, AccountStep::Removing(account.clone()));
    let removing = account.clone();
    let closed = mail_ui_kit::prefs::change_later(move |settings| {
        settings.assistants.set(&address, Assisting::Closed);
    });
    // The client forgets the secrets and then the account's mail in a task of its own, which a
    // caller that stops waiting does not cut short. The task that waits is the window's, not the
    // page's, so the removal is followed to its end when the page was left meanwhile.
    dioxus::core::spawn_forever(async move {
        let net = client.net();
        let removed = survive("removing an account", net.remove_account(removing)).await;
        // A removal that panicked removed nothing it can say.
        let Some(removed) = removed else {
            return;
        };
        match removed {
            Ok(_) => {
                if let Err(why) = closed.await {
                    log::warn!("the account removed is still named as open to assistants: {why}");
                }
                let mut write = shell.write();
                write.account_step = AccountStep::Showing;
                if write.settings_account.as_ref() == Some(&account) {
                    write.settings_account = None;
                }
            }
            Err(error) => to(shell, AccountStep::Refused(account, words::refused(&error))),
        }
    });
}

/// Sign `account` in again, as the dialog in the first window does; that window is told, so that
/// it tries the account again when the sign-in is done.
fn sign_in(address: &str, account: &AccountId, need: Need) {
    if let Some(needing) = try_consume_context::<Needing>() {
        needing.signing_in(account.clone());
    }
    match need {
        Need::SignIn => mail_ui_kit::add_account::direct::again(address.to_owned()),
        Need::Allow => mail_ui_kit::add_account::allow_again(),
    }
}

/// How much of `account`'s storage its server says is used, once it has said: `None` until then,
/// and for an account whose server keeps no quota, cannot be reached, or has none to ask.
///
/// Not asked of an account that waits for the person to sign in again (that would be a sign-in
/// attempt for nothing, each time the page opens), nor of one whose syncing is paused: a paused
/// account is left alone by every connection mailo makes.
fn use_storage(
    account: AccountId,
    rows: Memo<Vec<AccountRow>>,
    waiting: Signal<Vec<(AccountId, Need)>>,
) -> Option<Storage> {
    let read = use_resource(use_reactive!(|account| {
        let waits = waiting.read().iter().any(|(id, _)| *id == account);
        let asked = row_of(&rows.read(), &account)
            .is_some_and(|row| {
                !waits
                    && row.syncing != mail_core::client::Syncing::Paused
                    && row.plan.incoming.caps().has_quota
            })
            .then(mail_ui_kit::live::try_client)
            .flatten();
        let ask = seams().storage;
        async move { asked_within(STORAGE_WAIT, ask, asked?, account).await }
    }));
    (*read.read()).flatten()
}

/// The element id of the page's pane.
const PANE: &str = "account-pane";

/// The element id of the row that opens Advanced, where the keyboard goes back to.
pub const ADVANCED_ROW: &str = "account-pane-advanced";

/// Push `account`'s Advanced over its page. An alias being written asks first.
fn open_advanced(shell: Signal<Shell>, account: AccountId) {
    leave(move || {
        let mut shell = shell;
        shell.write().account_pane =
            PanePath::new(AccountAt::Everyday).pushed(AccountAt::Advanced(account.clone()));
    });
}

/// Back to the account's page from Advanced.
pub fn back(mut shell: Signal<Shell>) {
    let popped = shell.peek().account_pane.popped();
    shell.write().account_pane = popped;
}

/// Settings' Account page: the account Settings is on.
#[component]
pub fn Account(shell: Signal<Shell>) -> Element {
    // Held here and not by the account's own page, which goes as another account's is shown.
    let contacts = use_work(use_signal(|| 0_u64));
    let on = super::tiles::on(shell, &use_account_rows().read());
    rsx! {
        // A list of the one, so that another account's pane is a new one: turned to from Advanced,
        // it neither slides back from it nor puts the keyboard on the row that opens it.
        for on in [on] {
            AccountStack { key: "{on:?}", shell, on, contacts }
        }
    }
}

/// The pane of `on`: its page, or its Advanced over it.
#[component]
fn AccountStack(shell: Signal<Shell>, on: Option<AccountId>, contacts: Work) -> Element {
    let path = shell.read().account_pane.clone();
    let path = match path.current() {
        AccountAt::Advanced(of) if Some(of) != on.as_ref() => PanePath::new(AccountAt::Everyday),
        AccountAt::Advanced(_) | AccountAt::Everyday => path,
    };
    let everyday =
        use_callback(move |row: AccountRow| rsx! { AccountPage { shell, row, contacts } });
    let advanced = use_callback(move |row: AccountRow| rsx! { advanced::Advanced { row } });
    let title = use_callback(|at: AccountAt| match at {
        AccountAt::Everyday => copy::titles::ACCOUNT.to_owned(),
        AccountAt::Advanced(_) => copy::controls::ADVANCED.to_owned(),
    });
    let page = use_callback(move |at: AccountAt| {
        let draw = match at {
            AccountAt::Everyday => everyday,
            AccountAt::Advanced(_) => advanced,
        };
        rsx! { super::tiles::OfAccount { shell, draw } }
    });
    let opener = use_callback(|at: AccountAt| match at {
        AccountAt::Everyday => None,
        AccountAt::Advanced(_) => Some(ADVANCED_ROW.to_owned()),
    });
    rsx! {
        PaneStack::<AccountAt> {
            path,
            title,
            page,
            opener: Some(opener),
            on_back: move |()| back(shell),
            common: Common { id: Some(PANE.to_owned()), ..Common::default() },
        }
    }
}

/// An account's settings, under the pane's header.
#[component]
fn AccountPage(shell: Signal<Shell>, row: AccountRow, contacts: Work) -> Element {
    let account = row.id.clone();
    // Whether the account waits for the person: the first window knows, and says so to this one.
    let waiting = use_needs();
    let stopped = use_stopped();
    // How many messages the account holds offline, and how many drafts not sent, read while the
    // removal is asked for.
    let offline = use_resource({
        let account = account.clone();
        move || {
            let asking = shell.read().account_step == AccountStep::Asking(account.clone());
            let account = account.clone();
            async move {
                if !asking {
                    return (0, 0);
                }
                let Some(client) = mail_ui_kit::live::try_client() else {
                    return (0, 0);
                };
                let unsent = client
                    .stored()
                    .unsent(account.clone())
                    .await
                    // A count that cannot be read is none held.
                    .unwrap_or_default();
                let held = client
                    .stored()
                    .offline(account)
                    .await
                    // Likewise.
                    .ok()
                    .map_or(0, |offline| {
                        usize::try_from(offline.messages).unwrap_or(usize::MAX)
                    });
                (held, unsent)
            }
        }
    });
    let step = shell.read().account_step.clone();
    let name = row.shown();
    let need = waiting
        .read()
        .iter()
        .find(|(id, _)| *id == account)
        .map(|(_, need)| *need);
    // Whether it is stopped at all, for a sign-in or for good, and why.
    let halted = stopped
        .read()
        .iter()
        .find(|(id, _)| *id == account)
        .map(|(_, why)| why.clone());
    let why = halted.clone().flatten();
    let in_browser = matches!(row.plan.auth, AuthPlan::OAuth { .. });
    // A quiet one, for an account whose sign-in is not what stopped it, or that runs: signing in
    // in the browser again can grant what was not granted.
    let sign_in_again = in_browser.then(|| {
        let (address, account) = (row.address.clone(), account.clone());
        rsx! {
            Button {
                label: copy::controls::SIGN_IN_AGAIN,
                size: ControlSize::Small,
                bezel: Bezel::Inline,
                common: Common { aria_label: Some(copy::aria::sign_in_again_to(&name)), ..Common::default() },
                onclick: on_primary(move || sign_in(&address, &account, Need::SignIn)),
            }
        }
    });
    // A removal is this page's only when it is of this account.
    let refused = match &step {
        AccountStep::Refused(of, why) if *of == account => Some(why.clone()),
        _ => None,
    };
    let asking = (step == AccountStep::Asking(account.clone())).then(|| {
        // Not read yet is none, until it is.
        let (held, unsent) = (*offline.read()).unwrap_or((0, 0));
        // Read as asked: the rows above change it. No config directory is the default.
        let remove = try_consume_context::<mail_ui_kit::appearance::WindowDirs>()
            .map(|dirs| mail_core::client::offline::load(&dirs.config).remove_of(&row.id))
            .unwrap_or_default();
        words::asking(&row.address, held, unsent, &row.plan.incoming, remove)
    });
    let removing = if matches!(&step, AccountStep::Removing(_)) {
        Availability::Busy
    } else {
        Availability::Enabled
    };
    rsx! {
        Form {
            if need.is_some() || halted.is_some() {
                FormSection {
                    FieldRow { label: copy::fields::STATUS,
                        div { class: css::doctor_acts,
                            span { title: why,
                                Label {
                                    text: match need {
                                        Some(_) => words::WAITING,
                                        None => copy::status::CANNOT_FETCH,
                                    },
                                }
                            }
                            if let Some(need) = need {
                                Button {
                                    label: SIGN_IN,
                                    size: ControlSize::Small,
                                    common: Common { aria_label: Some(format!("{SIGN_IN} to {name}")), ..Common::default() },
                                    onclick: on_primary({
                                        let (address, account) = (row.address.clone(), account.clone());
                                        move || sign_in(&address, &account, need)
                                    }),
                                }
                            } else {
                                {sign_in_again}
                            }
                        }
                    }
                }
            } else if let Some(button) = sign_in_again {
                FormSection {
                    FieldRow { label: copy::headers::SIGN_IN, {button} }
                }
            }
            if !row.is_local() {
                edit::About { row: row.clone() }
                FormSection {
                    Notified { row: row.clone() }
                    super::syncing::Syncing { row: row.clone() }
                    super::offline::DownloadAll { row: row.clone() }
                    Assisted { row: row.clone() }
                }
                AccountContacts { account: account.clone(), work: contacts }
                sends_as::SendsAs { account: account.clone() }
                mail_ui_kit::pgp::keys::KeysPage { whose: Whose::Account(row.address.clone()) }
            }
            FormSection {
                KeyList {
                    label: copy::controls::ADVANCED,
                    items: vec![super::rows::link_row(
                        ADVANCED_ROW,
                        copy::controls::ADVANCED,
                        RowLeading::None,
                        {
                            let account = account.clone();
                            move |_| open_advanced(shell, account.clone())
                        },
                        Common {
                            id: Some(ADVANCED_ROW.to_owned()),
                            aria_label: Some(copy::controls::ADVANCED.to_owned()),
                            ..Common::default()
                        },
                    )],
                    onpick: {
                        let account = account.clone();
                        move |_: String| open_advanced(shell, account.clone())
                    },
                }
            }
            // Removing is the page's last part, alone and outside any group, as System Settings
            // puts it: it cannot be undone, so it asks first.
            div { class: css::acct_actions,
                Button {
                    label: ASK,
                    destructive: true,
                    common: Common { aria_label: Some(format!("Remove {name}")), ..Common::default() },
                    availability: removing,
                    onclick: on_primary({
                        let account = account.clone();
                        move || to(shell, AccountStep::Asking(account.clone()))
                    }),
                }
            }
        }
        if let Some(why) = refused {
            Problem { title: copy::titles::NOT_REMOVED, why, onclose: move |()| to(shell, AccountStep::Showing) }
        }
        if let Some(asked) = asking {
            Alert {
                title: asked.title.clone(),
                message: Some(TextLine::from(asked.body.clone())),
                style: AlertStyle::Critical,
                buttons: vec![
                    AlertButton::new(asked.confirm, AlertRole::Destructive, EventHandler::new({
                        let (account, address) = (account.clone(), row.address.clone());
                        move |()| confirm(shell, account.clone(), address.clone())
                    })),
                    AlertButton::new(
                        copy::controls::CANCEL,
                        AlertRole::Cancel,
                        EventHandler::new(move |()| to(shell, AccountStep::Showing)),
                    ),
                ],
            }
        }
    }
}

/// Whether the person's AI assistant may use the account (`assistants.accounts`).
#[component]
fn Assisted(row: AccountRow) -> Element {
    let mut failed = use_signal(|| None::<String>);
    let address = row.address.clone();
    let now = mail_ui_kit::prefs::current().assistants.of(&address);
    rsx! {
        FieldRow { label: copy::fields::OPEN_TO_ASSISTANTS,
            Toggle {
                label: copy::fields::OPEN_TO_ASSISTANTS,
                value: if now == Assisting::Open { Check::On } else { Check::Off },
                onchange: move |next| {
                    let address = address.clone();
                    let to = if next == Check::On { Assisting::Open } else { Assisting::Closed };
                    let changed = mail_ui_kit::prefs::change(move |settings| {
                        settings.assistants.set(&address, to);
                    });
                    failed.set(changed.err());
                },
            }
        }
        if let Some(why) = failed() {
            Problem { title: copy::titles::NOT_SAVED, why, onclose: move |()| failed.set(None) }
        }
    }
}

/// Whether the account's new mail is announced: off adds its address to
/// `notifications.muted_accounts`, in lowercase, and on takes it out.
#[component]
fn Notified(row: AccountRow) -> Element {
    let mut failed = use_signal(|| None::<String>);
    let address = row.address.to_lowercase();
    let muted = mail_ui_kit::prefs::current()
        .notifications
        .muted_accounts
        .contains(&address);
    rsx! {
        FieldRow { label: copy::fields::NOTIFY_OF_NEW_MAIL,
            Toggle {
                label: copy::fields::NOTIFY_OF_NEW_MAIL,
                value: if muted { Check::Off } else { Check::On },
                onchange: move |next| {
                    let address = address.clone();
                    let changed = mail_ui_kit::prefs::change(move |settings| {
                        let list = &mut settings.notifications.muted_accounts;
                        list.retain(|kept| *kept != address);
                        if next == Check::Off {
                            list.push(address);
                        }
                    });
                    failed.set(changed.err());
                },
            }
        }
        if let Some(why) = failed() {
            Problem { title: copy::titles::NOT_SAVED, why, onclose: move |()| failed.set(None) }
        }
    }
}
