//! The account, identity and clock most tests here start from.

use jiff::Timestamp;
use mail_core::Store;
use mail_core::fixtures::{in_write, seed};
use mail_core::runtime::pop3::ServerCopies;
use mail_core::runtime::{Pop3Engine, SyncReport};
use mail_core::secrets::TokenSource;
use mail_domain::id::account_id_from_uuid;
use mail_domain::*;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

/// The one account a test syncs, unless it says otherwise.
pub fn acct_account() -> AccountId {
    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000a1"))
}

/// That account's inbox.
pub fn inbox() -> MailboxRef {
    MailboxRef {
        account: acct_account(),
        path: "INBOX".to_owned(),
    }
}

/// The identity that account sends as.
pub const IDENTITY: IdentityId =
    IdentityId::from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000b1"));

/// A fixed moment, so nothing a test stores depends on when it ran.
pub fn now() -> Timestamp {
    Timestamp::from_second(1_700_000_000).unwrap()
}

/// What `crate::imap_fake` supports, as an account that signed in to it before believes: `IDLE`, and
/// nothing besides.
pub fn idle_only(observed_at: Timestamp) -> AccountCaps {
    AccountCaps {
        labels: ServerLabels::LocalOnly,
        threads: ServerThreads::Jwz,
        watch: WatchMode::Idle,
        archive: ArchiveMeans::LocalOnly,
        folders: FolderRoles::default(),
        condstore: Condstore::Absent,
        move_ext: MoveExt::Absent,
        expunge: ExpungeMeans::Forbidden,
        top: Supported::Absent,
        pipelining: Supported::Absent,
        connections: ConnectionBudget { max: 1 },
        observed_at,
    }
}

/// Gives that account the identity [`IDENTITY`], sending as `me@example.test` and the default.
pub async fn seed_identity(store: &Store) {
    let identity = Identity {
        id: IDENTITY,
        ..seed::identity(&acct_account(), "me@example.test", IsDefault::Default)
    };
    in_write!(store, |write| mail_store::account::insert_identity(
        &mut write, &identity
    )
    .await
    .unwrap());
}

/// An engine for that account's maildrop, whose server keeps its copies.
pub fn pop3_engine(
    plan: AccountPlan,
    caps: AccountCaps,
    store: &Arc<Store>,
    tokens: Arc<dyn TokenSource>,
) -> Pop3Engine {
    let copies = ServerCopies::Kept;
    Pop3Engine::new(acct_account(), plan, caps, copies, store.clone(), tokens).unwrap()
}

/// One look at the maildrop, at [`now`]: what it brought.
pub async fn pop3_sync(engine: &mut Pop3Engine) -> SyncReport {
    let mut report = SyncReport::default();
    engine
        .sync(&CancellationToken::new(), now(), 50, &mut report)
        .await
        .expect("a sync should succeed");
    report
}

/// The bodies that look left to fetch, at [`now`].
pub async fn pop3_bodies(engine: &Pop3Engine) -> SyncReport {
    let mut report = SyncReport::default();
    engine
        .fetch_bodies(&CancellationToken::new(), now(), 50, &mut report)
        .await
        .expect("fetching bodies should succeed");
    report
}
