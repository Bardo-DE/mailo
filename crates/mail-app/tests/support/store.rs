//! The store every native test starts from: one account with its identity and capabilities, and
//! an inbox of mail the test names.
//!
//! Each test file would otherwise spell this out for itself, and the copies differ only in the
//! Message-ID prefix and the inbox they held. A test that asserts a message id keeps its prefix
//! through [`Seed::prefix`]; the rest is written here once.

use mail_core::fixtures::seed;
use mail_core::{Arrival, Store, absorb};
use mail_domain::AccountId;
use mail_domain::id::account_id_from_uuid;
use mail_domain::*;
use std::path::Path;
use std::sync::Arc;

/// The account every native test's store holds.
pub fn acct_account() -> AccountId {
    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000a1"))
}

/// What was observed against a label server: archiving drops the inbox label.
pub fn gmail_caps() -> AccountCaps {
    AccountCaps {
        labels: ServerLabels::Supported,
        threads: ServerThreads::Jwz,
        watch: WatchMode::Idle,
        archive: ArchiveMeans::DropInbox,
        folders: FolderRoles::default(),
        condstore: Condstore::Supported,
        move_ext: MoveExt::Supported,
        expunge: ExpungeMeans::Forbidden,
        top: Supported::Absent,
        pipelining: Supported::Yes,
        connections: ConnectionBudget::default(),
        observed_at: jiff::Timestamp::now(),
    }
}

/// What [`seeded_with`] writes. The defaults are the common store: `me@example.test` with
/// capabilities, and an empty inbox.
pub struct Seed<'a> {
    /// The account's id.
    pub account: AccountId,
    /// The account's own address.
    pub address: &'a str,
    /// The capabilities `account add` writes. `None` is a store without them.
    pub caps: Option<AccountCaps>,
    /// Newest first: (sender, subject). Each is an hour older than the one before it.
    pub inbox: &'a [(&'a str, &'a str)],
    /// How each message's Message-ID and UIDL begin: `{prefix}{n}`.
    pub prefix: &'a str,
}

impl Default for Seed<'_> {
    fn default() -> Self {
        Seed {
            account: acct_account(),
            address: "me@example.test",
            caps: Some(gmail_caps()),
            inbox: &[],
            prefix: "seed",
        }
    }
}

/// An empty store under `dir` with `account`, its identity and, if given, its capabilities.
///
/// The capabilities are written because `account add` always writes them, and a store without
/// them is a state the application cannot reach (only the tests that do not archive go without).
pub async fn account(
    dir: &Path,
    account: AccountId,
    address: &str,
    caps: Option<&AccountCaps>,
) -> Store {
    let store = Store::open(&dir.join("mail.db"))
        .await
        .expect("the store opens");
    seed::add_planned(&store, &account, &seed::plan(address), caps).await;
    seed::add_identity(&store, &account, address, IsDefault::Default).await;
    store
}

/// Deliver `raw` into `account`'s Inbox as POP3 does, `uidl` naming it.
pub async fn deliver(store: &Store, account: AccountId, uidl: &str, raw: String) {
    absorb(
        store,
        account.clone(),
        MailboxRef {
            account,
            path: "INBOX".to_owned(),
        },
        Some(SyncCursor::Pop),
        vec![Arrival {
            remote: RemoteRef::Pop {
                uidl: uidl.to_owned(),
            },
            raw: raw.into_bytes(),
        }],
        false,
        jiff::Timestamp::now(),
    )
    .await
    .expect("the message is absorbed");
}

/// A store in `dir` holding what `seed` says.
pub async fn seeded_with(dir: &Path, seed: Seed<'_>) -> Arc<Store> {
    let store = account(dir, seed.account.clone(), seed.address, seed.caps.as_ref()).await;
    let now = jiff::Timestamp::now();
    for (n, (from, subject)) in seed.inbox.iter().enumerate() {
        let date = jiff::fmt::rfc2822::to_string(
            &(now - jiff::SignedDuration::from_hours(n as i64 + 1))
                .to_zoned(jiff::tz::TimeZone::UTC),
        )
        .expect("a date");
        let prefix = seed.prefix;
        // So a test can tell the letters apart by their text.
        let text = format!("The body of {subject}.");
        let raw = format!(
            "From: {from}\r\nTo: {}\r\nSubject: {subject}\r\n\
             Date: {date}\r\nMessage-ID: <{prefix}{n}@example.test>\r\n\r\n{text}\r\n",
            seed.address
        );
        deliver(&store, seed.account.clone(), &format!("{prefix}{n}"), raw).await;
    }
    Arc::new(store)
}
