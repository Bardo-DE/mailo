//! What more than one of these tests starts from: the account, the clock, a store, a server's
//! capabilities and its password.

use mail_core::Store;
use mail_core::fixtures::{in_read, in_write, seed};
use mail_core::secrets::{Credential, SecretText};
use mail_domain::{
    AccountCaps, ArchiveMeans, Condstore, ConnectionBudget, ExpungeMeans, FolderRoles, MoveExt,
    ServerLabels, ServerThreads, Supported, WatchMode,
};
use mail_store::account::{self, NewAccount};
use mail_store::message;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tempfile::TempDir;

pub use mail_domain::testing::{account, now};

/// A store in a temporary folder holding [`account`] at `me@example.test`, with no identity and no
/// capabilities, and nothing else. Keep the folder as long as the store.
pub async fn store() -> (TempDir, Store) {
    let (dir, store) = seed::open().await;
    in_write!(store, |write| account::put(
        &mut write,
        &NewAccount {
            id: &account(),
            plan: &seed::plan("me@example.test"),
            caps: None,
            at: now(),
        },
    )
    .await
    .unwrap());
    (dir, store)
}

/// Every account in `store`, with the person's choices at the defaults.
pub async fn accounts(store: &Store) -> mail_logic::accounts::Accounts {
    mail_core::gather::accounts(store, &Default::default())
        .await
        .expect("the accounts read")
}

/// Every message of `store` that `edit` changes and says so of, rewritten as `edit` left it:
/// headers, addresses, references and parts, and the body when it is whole.
pub async fn edit_messages(store: &Store, mut edit: impl FnMut(&mut message::Record) -> bool) {
    for account in seed::account_ids(store).await {
        for id in seed::message_ids(store, &account).await {
            let mut record = in_read!(store, |read| message::get(&mut read, id)
                .await
                .unwrap()
                .expect("a stored message reads")
                .record);
            if !edit(&mut record) {
                continue;
            }
            in_write!(store, |write| {
                if let Some(raw) = record.body.raw() {
                    seed::blob(&mut write, raw).await;
                }
                message::rewrite(&mut write, &record).await.unwrap()
            });
        }
    }
}

/// A plain IMAP server's capabilities: no labels, threads, extensions or pipelining, one
/// connection, polled every five minutes. Read at [`now`], so a pass at [`now`] finds them fresh
/// and does not ask the server again.
pub fn caps() -> AccountCaps {
    AccountCaps {
        labels: ServerLabels::LocalOnly,
        threads: ServerThreads::Jwz,
        watch: WatchMode::Poll {
            every: Duration::from_secs(300),
        },
        archive: ArchiveMeans::LocalOnly,
        folders: FolderRoles(Vec::new()),
        condstore: Condstore::Absent,
        move_ext: MoveExt::Absent,
        expunge: ExpungeMeans::Forbidden,
        top: Supported::Absent,
        pipelining: Supported::Absent,
        connections: ConnectionBudget { max: 1 },
        observed_at: now(),
    }
}

/// [`account`]'s incoming password, kept in `secrets`.
pub fn with_password(secrets: &mail_core::secrets::Vault, password: &str) {
    secrets
        .blocking_set(
            &mail_core::secrets::Entry::new(&account(), mail_core::secrets::Slot::IncomingPassword),
            &Credential::Password(SecretText::new(password.to_owned())),
        )
        .unwrap();
}

/// Every source file of the program under `dir`: its tests (a `tests/` directory, `tests.rs`,
/// `*_tests.rs`) left out.
pub fn sources(dir: &Path, into: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_dir() {
            if name != "tests" {
                sources(&path, into);
            }
        } else if name.ends_with(".rs") && name != "tests.rs" && !name.ends_with("_tests.rs") {
            into.push(path);
        }
    }
}
