//! Which accounts the lists of accounts hold, and what each list does with an account's
//! preferences. The accounts are one value read once (`gather::accounts`); what each list
//! of them holds was pinned before that, from `sync::configured` read one store call at a time.

use crate::support::{caps, now};
use mail_core::Store;
use mail_core::account::AccountError;
use mail_core::fixtures::{in_write, seed as seeding};
use mail_core::sync::{self, due, live};
use mail_domain::AccountId;
use mail_domain::id::account_id_from_uuid;
use mail_domain::*;
use mail_logic::accounts::{Accounts, Settings};
use mail_logic::offline::{Every, Keep, Kept, Remove, Window};
use mail_store::account::{self, NewAccount, Syncing};
use std::time::Duration;
use tempfile::TempDir;

fn id(n: u128) -> AccountId {
    account_id_from_uuid(uuid::Uuid::from_u128(0x4000_8000_0000_0000_0000 + n))
}

fn plan(address: &str, incoming: Incoming) -> AccountPlan {
    AccountPlan {
        address: address.to_owned(),
        incoming,
        outgoing: Outgoing::Smtp(Endpoint {
            host: "127.0.0.1".to_owned(),
            port: 1,
            tls: Tls::Plaintext,
        }),
        auth: AuthPlan::Password {
            username: Username::SameAsAddress,
            sasl: vec![SaslMech::Plain],
        },
        identities: Vec::new(),
    }
}

fn imap() -> Incoming {
    Incoming::Imap(Endpoint {
        host: "127.0.0.1".to_owned(),
        port: 1,
        tls: Tls::Plaintext,
    })
}

async fn seed(
    store: &Store,
    n: u128,
    address: &str,
    incoming: Incoming,
    caps: Option<AccountCaps>,
) {
    let at = now() + jiff::SignedDuration::from_secs(n as i64);
    in_write!(store, |write| account::put(
        &mut write,
        &NewAccount {
            id: &id(n),
            plan: &plan(address, incoming),
            caps: caps.as_ref(),
            at,
        },
    )
    .await
    .unwrap());
}

fn idle() -> AccountCaps {
    AccountCaps {
        watch: WatchMode::Idle,
        ..caps()
    }
}

/// 1 polls, 2 idles, 3 keeps its mail here, 4 has never connected.
async fn four() -> (TempDir, Store) {
    let (dir, store) = seeding::open().await;
    seed(&store, 1, "one@example.test", imap(), Some(caps())).await;
    seed(&store, 2, "two@example.test", imap(), Some(idle())).await;
    seed(
        &store,
        3,
        "three@example.test",
        Incoming::Local,
        Some(caps()),
    )
    .await;
    seed(&store, 4, "four@example.test", imap(), None).await;
    (dir, store)
}

/// Sets `id` to `syncing`.
async fn set_syncing(store: &Store, id: AccountId, syncing: Syncing) {
    in_write!(store, |write| account::set_syncing(
        &mut write, &id, syncing
    )
    .await
    .unwrap());
}

async fn read(store: &Store, kept: Kept) -> Accounts {
    let settings = Settings {
        kept,
        ..Settings::default()
    };
    mail_core::gather::accounts(store, &settings).await.unwrap()
}

#[tokio::test]
async fn an_account_that_never_connected_has_no_caps() {
    let (_dir, store) = four().await;
    let accounts = read(&store, Kept::default()).await;
    let addresses: Vec<String> = accounts.addresses().into_iter().map(|(_, a)| a).collect();
    assert_eq!(
        addresses,
        [
            "one@example.test",
            "two@example.test",
            "three@example.test",
            "four@example.test"
        ]
    );
    assert_eq!(accounts.local(), [id(3)]);
    assert!(accounts.caps_of(&id(4)).is_none());
    assert!(accounts.caps_of(&id(1)).is_some());
    assert!(matches!(
        accounts.auth_of(&id(1)),
        Some(AuthPlan::Password { .. })
    ));
}

#[tokio::test]
async fn only_accounts_with_a_server_are_given_an_interval_and_the_person_s_choice_is_used() {
    let (_dir, store) = four().await;
    let secs = Duration::from_secs;
    assert_eq!(
        due::intervals(&read(&store, Kept::default()).await),
        [(id(1), secs(300)), (id(2), mail_logic::accounts::IDLE)]
    );
    let kept = Kept::default()
        .with_every(id(1), Every::Minutes(15))
        .with_every(id(2), Every::Manually);
    assert_eq!(
        due::intervals(&read(&store, kept).await),
        [(id(1), secs(900)), (id(2), due::MANUALLY)]
    );
}

#[tokio::test]
async fn a_paused_account_is_in_every_list_of_accounts_but_none_of_what_to_sync() {
    let (_dir, store) = four().await;
    set_syncing(&store, id(1), Syncing::Paused).await;
    let accounts = read(&store, Kept::default()).await;
    assert!(accounts.get(&id(1)).unwrap().paused);
    assert_eq!(accounts.addresses().len(), 4);
    assert_eq!(
        due::intervals(&accounts),
        [(id(2), mail_logic::accounts::IDLE)]
    );
    // The shortest interval of those that remain.
    assert_eq!(sync::poll_interval(&accounts), mail_logic::accounts::IDLE);
}

#[tokio::test]
async fn the_poll_interval_is_the_shortest_any_unpaused_account_asks_for() {
    let (_dir, store) = four().await;
    assert_eq!(
        sync::poll_interval(&read(&store, Kept::default()).await),
        Duration::from_secs(300)
    );
    let (_empty_dir, empty) = seeding::open().await;
    assert_eq!(
        sync::poll_interval(&read(&empty, Kept::default()).await),
        Duration::from_secs(300)
    );
}

#[tokio::test]
async fn an_idling_account_is_waited_on_unless_the_person_chose_an_interval_or_paused_it() {
    let (_dir, store) = four().await;
    let pushing = async |kept| live::pushing(&store, &read(&store, kept).await).await;
    assert_eq!(pushing(Kept::default()).await, [id(2)]);
    assert!(
        pushing(Kept::default().with_every(id(2), Every::Minutes(5)))
            .await
            .is_empty()
    );
    set_syncing(&store, id(2), Syncing::Paused).await;
    assert!(pushing(Kept::default()).await.is_empty());
}

#[tokio::test]
async fn the_person_s_choices_are_on_each_account_not_overlaid_later() {
    let (_dir, store) = four().await;
    let kept = Kept::default()
        .with(id(1), Keep::Everything)
        .with_window(id(1), Window::Days(30))
        .with_remove(id(2), Remove::WhenDeleted);
    let accounts = read(&store, kept).await;
    let one = accounts.get(&id(1)).unwrap().prefs;
    assert_eq!(
        (one.keep, one.window, one.remove),
        (Keep::Everything, Window::Days(30), Remove::Never)
    );
    assert_eq!(
        accounts.get(&id(2)).unwrap().prefs.remove,
        Remove::WhenDeleted
    );
    // What a pass is run with is what the value says: a folder opened on demand fetches
    // attachments for an account the person keeps in full.
    assert_eq!(
        mail_logic::accounts::Configured::of(accounts.get(&id(1)).unwrap())
            .unwrap()
            .keep,
        Keep::Everything
    );
}

#[tokio::test]
async fn removing_an_account_drops_its_syncing_choices_from_the_file() {
    let dir = tempfile::tempdir().unwrap();
    mail_core::offline::change(dir.path(), |kept| {
        kept.with(id(1), Keep::Everything)
            .with_every(id(1), Every::Manually)
    })
    .unwrap();
    let (_store_dir, store) = four().await;
    let mail = mail_core::Mail::new(
        std::sync::Arc::new(store),
        tokio::runtime::Handle::current(),
    )
    .with_vault(mail_auth::Vault::in_memory())
    .with_config(Some(dir.path().to_path_buf()));
    mail.accounts().remove(id(1)).await.unwrap();
    let after = mail_core::offline::load(dir.path());
    assert_eq!(after, Kept::default(), "{after:?}");
}

#[tokio::test]
async fn an_account_that_never_connected_is_still_told_how_to_sign_in() {
    use mail_logic::remedy::{Remedy, SignInWith};
    let (_dir, store) = four().await;
    let accounts = read(&store, Kept::default()).await;
    let Remedy::SignIn { with, .. } = sync::sign_in_remedy(&accounts, "four@example.test") else {
        panic!("a sign-in remedy was expected");
    };
    assert_ne!(with, SignInWith::Unknown);
    // An address nothing knows is asked to sign in without saying how.
    let Remedy::SignIn { with, .. } = sync::sign_in_remedy(&accounts, "nobody@example.test") else {
        panic!("a sign-in remedy was expected");
    };
    assert_eq!(with, SignInWith::Unknown);
}

/// A call for an account nothing has connected for, and one nobody stored, are gone.
#[tokio::test]
async fn a_call_for_an_account_not_connected_or_not_stored_is_gone() {
    let (_dir, store) = four().await;
    let mail = mail_core::Mail::new(
        std::sync::Arc::new(store),
        tokio::runtime::Handle::current(),
    )
    .with_vault(mail_auth::Vault::in_memory());
    let sync = mail.sync();
    for other in [id(4), id(9)] {
        let gone = sync.quota(other).await;
        assert!(
            matches!(gone, Err(mail_core::CoreError::Account(AccountError::Gone))),
            "{gone:?}"
        );
    }
}

/// Whatever would connect for a paused account is refused, and says so by its address.
#[tokio::test]
async fn nothing_connects_for_a_paused_account() {
    use mail_core::account::AccountError;
    use mail_core::error::CoreError;
    let (_dir, store) = four().await;
    set_syncing(&store, id(1), Syncing::Paused).await;
    let mail = mail_core::Mail::new(
        std::sync::Arc::new(store),
        tokio::runtime::Handle::current(),
    );
    let paused = |done: Result<(), CoreError>| {
        assert!(
            matches!(done, Err(CoreError::Account(AccountError::Paused { .. }))),
            "{done:?}"
        );
    };
    let sync = mail.sync();
    paused(
        sync.folder_now(id(1), "Lists", Default::default())
            .await
            .map(drop),
    );
    paused(sync.drain(id(1)).await.map(drop));
}
