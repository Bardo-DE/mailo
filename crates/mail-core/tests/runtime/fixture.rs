//! The account, identity, clock and store most tests here start from.

use jiff::Timestamp;
use mail_core::Store;
use mail_domain::AccountId;
use mail_domain::MailboxRef;
use mail_domain::id::account_id_from_uuid;
use tempfile::TempDir;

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

/// A fixed moment, so nothing a test stores depends on when it ran.
pub fn now() -> Timestamp {
    Timestamp::from_second(1_700_000_000).unwrap()
}

/// A store in a directory of its own, holding [`acct_account`] as `me@example.test`. The
/// directory lives as long as the first half does.
pub async fn store() -> (TempDir, Store) {
    let (dir, store) = mail_core::fixtures::seed::open().await;
    mail_core::fixtures::seed::add(&store, &acct_account(), "me@example.test").await;
    (dir, store)
}
