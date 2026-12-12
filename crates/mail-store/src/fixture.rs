//! What the table modules' tests start from: a temporary store and the smallest valid rows.

use std::time::Duration;

use jiff::Timestamp;
use mail_domain::{
    AccountCaps, AccountId, AccountPlan, Address, ArchiveMeans, AuthPlan, Condstore,
    ConnectionBudget, Endpoint, ExpungeMeans, Folder, FolderRoles, Holds, Identity, IdentityId,
    Incoming, IsDefault, MoveExt, Outgoing, SaslMech, ServerLabels, ServerThreads, SpecialUse,
    Subscription, Supported, Tls, Username, WatchMode,
};
use tempfile::TempDir;

use crate::Store;
use crate::account::{self, NewAccount};

/// Runs a write on `$store`, binding it as `$w` in `$body`, and commits it: the body's value and
/// the topics the commit said.
macro_rules! committed {
    ($store:expr, $w:ident => $body:expr) => {{
        let mut $w = $store.write().await.unwrap();
        let out = $body;
        (out, $w.commit().await.unwrap())
    }};
}
pub(crate) use committed;

pub(crate) async fn open() -> (TempDir, Store) {
    let folder = tempfile::tempdir().unwrap();
    let store = Store::open(&folder.path().join("mail.db")).await.unwrap();
    (folder, store)
}

pub(crate) fn id(text: &str) -> AccountId {
    AccountId::parse(text).unwrap()
}

/// The instant `ms` milliseconds after the epoch.
pub(crate) fn at(ms: i64) -> Timestamp {
    Timestamp::from_millisecond(ms).unwrap()
}

fn endpoint(host: &str, port: u16) -> Endpoint {
    Endpoint {
        host: host.to_owned(),
        port,
        tls: Tls::Implicit,
    }
}

pub(crate) fn plan(address: &str) -> AccountPlan {
    AccountPlan {
        address: address.to_owned(),
        incoming: Incoming::Imap(endpoint("imap.example.test", 993)),
        outgoing: Outgoing::Smtp(endpoint("smtp.example.test", 465)),
        auth: AuthPlan::Password {
            username: Username::SameAsAddress,
            sasl: vec![SaslMech::Plain],
        },
        identities: Vec::new(),
    }
}

pub(crate) fn caps() -> AccountCaps {
    AccountCaps {
        labels: ServerLabels::LocalOnly,
        threads: ServerThreads::Jwz,
        watch: WatchMode::Poll {
            every: Duration::from_secs(300),
        },
        archive: ArchiveMeans::LocalOnly,
        folders: FolderRoles::default(),
        condstore: Condstore::Absent,
        move_ext: MoveExt::Absent,
        expunge: ExpungeMeans::Forbidden,
        top: Supported::Absent,
        pipelining: Supported::Absent,
        connections: ConnectionBudget::default(),
        observed_at: at(1_000),
    }
}

pub(crate) fn identity(account: &AccountId, email: &str, default: IsDefault) -> Identity {
    Identity {
        id: IdentityId::generate(),
        account: account.clone(),
        from: Address::new(email.parse().unwrap()),
        reply_to: None,
        signature: None,
        default,
    }
}

/// Writes and commits an account at `address`, with no identity, and its caps.
pub(crate) async fn add(store: &Store, account: &AccountId, address: &str) {
    let plan = plan(address);
    let caps = caps();
    committed!(store, w => account::put(
        &mut w,
        &NewAccount { id: account, plan: &plan, caps: Some(&caps), at: at(1) },
    )
    .await
    .unwrap());
}

pub(crate) fn folder(account: &AccountId, path: &str, special: Option<SpecialUse>) -> Folder {
    Folder {
        account: account.clone(),
        path: path.to_owned(),
        delimiter: Some('/'),
        special,
        subscription: Subscription::Subscribed,
        holds: Holds::Mail,
    }
}

/// Writes and commits a thread of `account` with nothing in it, for the tables that name a thread.
pub(crate) async fn bare_thread(store: &Store, account: &AccountId) -> mail_domain::ThreadId {
    use crate::transaction::sealed::Sealed;
    let thread = mail_domain::ThreadId::generate();
    committed!(store, w => {
        sqlx::query(include_str!("../sql/fixture/bare_thread.sql"))
            .bind(crate::codec::id_blob(thread.as_uuid()))
            .bind(account.as_str())
            .execute(w.connection())
            .await
            .unwrap();
    });
    thread
}

/// Writes and commits a message of `account` in `thread` with nothing in it, for the tables that
/// name a message.
pub(crate) async fn bare_message(
    store: &Store,
    account: &AccountId,
    thread: mail_domain::ThreadId,
) -> mail_domain::MessageId {
    use crate::transaction::sealed::Sealed;
    let message = mail_domain::MessageId::generate();
    committed!(store, w => {
        sqlx::query(include_str!("../sql/fixture/bare_message.sql"))
            .bind(crate::codec::id_blob(message.as_uuid()))
            .bind(account.as_str())
            .bind(crate::codec::id_blob(thread.as_uuid()))
            .execute(w.connection())
            .await
            .unwrap();
    });
    message
}
