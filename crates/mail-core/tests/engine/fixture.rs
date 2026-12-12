//! The account, identity and clock most tests here start from.

use jiff::Timestamp;
use mail_core::Store;
use mail_core::fixtures::{in_write, seed};
use mail_domain::AccountId;
use mail_domain::id::account_id_from_uuid;
use mail_domain::{Identity, IdentityId, IsDefault, MailboxRef};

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
