//! What a front end's tests arrange a client's world with: the store a test builds and reads, the
//! rows it seeds, the keyrings and OAuth clients it swaps in, and the operations on a store that
//! set a scene up (a draft made, a key imported, a message filed) before the window under test
//! is drawn.
//!
//! Behind the `testing` feature, which a crate enables for its tests and the program never does.
//! A window's own code does not reach any of this: it goes through the [`crate::client::Client`].

mod runtimes;

pub use crate::Store;
pub use mail_auth::testing::*;
/// Seeding a store without writing SQL.
pub use mail_store::testing as seed;
pub use runtimes::{PausedRuntime, paused_runtime, shared_runtime};

/// The core's operations on a store, for a test to do what the program would have done before the
/// window was opened. A window never names these: its calls are the client's.
pub mod core {
    pub use crate::{
        Arrival, ClientRegistry, Environment, Pushed, RuleOps, SyncOps, account, act, assemble,
        attach, compose, contacts, discover, erase, export, fetch, folder, formats, history,
        html_document, identity, import, invite, mail, message, notify, offline, pgp, profile,
        query, read, receipt, rules, schedule, search, signature, single, smime, snooze, sync,
        template, unsubscribe, vip, write,
    };
}

/// A read or write transaction on a test's store, for the scene the core's operations above set.
pub use mail_store::{in_read, in_write};

/// What `account`'s server not taking its `copy` for `why` leaves kept, as a send that failed
/// keeps it, not to be tried again by itself.
///
/// # Panics
///
/// When nothing of `copy` was ever changed here, or the store refuses the write.
pub async fn server_refused(
    store: &Store,
    account: &mail_domain::AccountId,
    copy: mail_logic::rules::server::ServerCopy,
    why: mail_logic::rules::server::Refusal,
) {
    use mail_logic::rules::server::Again;
    mail_store::in_write!(store, |write| {
        let change = mail_store::owed::change(&mut write, account, copy)
            .await
            .expect("what is owed is read")
            .expect("something was changed here");
        mail_store::owed::refused(&mut write, account, copy, change, &why, Again::Never)
            .await
            .expect("the refusal is written");
    });
}

/// What a fetch of the server's Drafts does with a draft changed on another device: `newer` is
/// stored and takes the place of `old`, which goes.
///
/// # Panics
///
/// When the store refuses the write.
pub async fn draft_replaced(store: &Store, old: mail_domain::DraftId, newer: &mail_domain::Draft) {
    use mail_domain::{Change, ChangeId, Patch};
    mail_store::in_write!(store, |write| {
        crate::write::apply(
            &mut write,
            &newer.account,
            &Patch {
                id: ChangeId::generate(),
                changes: vec![
                    Change::DraftUpsert(Box::new(newer.clone())),
                    Change::DraftDelete(old),
                ],
            },
            newer.updated,
        )
        .await
        .expect("the newer draft is written");
        mail_store::draft::replaced(&mut write, old, newer.id)
            .await
            .expect("the old draft is recorded as replaced");
    });
}

/// What the runtime below the core keeps, read back by a test that checks it was written.
pub mod runtime {
    pub use crate::runtime::{pass, pgp};
}

/// A Google account at `address`, added to `store`, its browser sign-in in `vault` already
/// granting what `granted` names; and the OAuth clients to reach it with.
pub async fn google_signed_in(
    store: &Store,
    vault: &mail_auth::Vault,
    address: &str,
    granted: &[&str],
) -> (mail_domain::AccountId, mail_auth::ClientRegistry) {
    let providers = mail_domain::providers::Providers::default();
    let issuer = mail_domain::OAuthIssuer::Google;
    let preset = providers
        .by_issuer(&issuer)
        .and_then(|provider| {
            mail_domain::presets::in_the_browser(provider, address, jiff::Timestamp::UNIX_EPOCH)
        })
        .expect("Google is built in");
    let id = mail_domain::id::new_account_id();
    let mut write = store.write().await.expect("a test store is written to");
    mail_store::account::put(
        &mut write,
        &mail_store::account::NewAccount {
            id: &id,
            plan: &preset.plan,
            caps: Some(&crate::account::unobserved(&preset.expected_caps)),
            at: jiff::Timestamp::UNIX_EPOCH,
        },
    )
    .await
    .expect("the account is stored");
    write.commit().await.expect("the account is committed");
    let signed = mail_auth::Credential::OAuth {
        access: mail_auth::SecretText::new("access".to_owned()),
        refresh: mail_auth::SecretText::new("refresh".to_owned()),
        expires_at: jiff::Timestamp::MAX,
        granted: Some(granted.iter().map(|&scope| scope.to_owned()).collect()),
    };
    vault
        .set(
            &mail_auth::Entry::new(&id, mail_auth::Slot::IncomingPassword),
            &signed,
        )
        .await
        .expect("a test vault takes a secret");
    let client = mail_auth::clients::entry(&issuer, "client-id", None).expect("Google's endpoints");
    (id, mail_auth::clients::registry_of(vec![client]))
}

/// A source of mail at `path` in the format `archive`, as a window is handed one after looking.
pub fn source(
    archive: &'static dyn core::formats::Archive,
    path: std::path::PathBuf,
) -> crate::client::files::Source {
    crate::client::files::Source(core::import::Source::new(archive, path))
}
