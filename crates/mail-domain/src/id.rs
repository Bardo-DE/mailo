//! Locally-assigned identifiers. Every id in this crate is local; the mapping to a remote
//! server's notion of identity is [`crate::RemoteRef`], and it is many-to-one.

use serde::{Deserialize, Serialize};
use std::fmt;
use uuid::Uuid;

/// The longest account id, in bytes.
const ACCOUNT_ID_MAX_LEN: usize = 64;

/// One mail account, named by the text the accounts service gives it.
///
/// The text is a slug: a lowercase letter or digit first, then lowercase letters, digits, `.`,
/// `_` or `-`, at most 64 bytes. That is safe in a file name, a keyring attribute and a bus
/// object path, and a UUID in its hyphenated lowercase form is one. [`AccountId::parse`] is the
/// only way in, and the serde form is the text, so a malformed id does not deserialize.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct AccountId(String);

impl AccountId {
    /// The id written as `text`, or why it is not one.
    pub fn parse(text: &str) -> Result<Self, AccountIdError> {
        if is_account_id(text) {
            Ok(Self(text.to_owned()))
        } else {
            Err(AccountIdError {
                text: text.to_owned(),
            })
        }
    }

    /// The text as written.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for AccountId {
    type Error = AccountIdError;

    fn try_from(text: String) -> Result<Self, AccountIdError> {
        Self::parse(&text)
    }
}

impl From<AccountId> for String {
    fn from(id: AccountId) -> String {
        id.0
    }
}

impl fmt::Display for AccountId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Text that is not an account id.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("malformed account id: {text:?}")]
pub struct AccountIdError {
    text: String,
}

impl AccountIdError {
    /// The text refused.
    pub fn text(&self) -> &str {
        &self.text
    }
}

fn is_account_id(text: &str) -> bool {
    let mut bytes = text.bytes();
    let first_ok = bytes
        .next()
        .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    first_ok
        && text.len() <= ACCOUNT_ID_MAX_LEN
        && bytes.all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        })
}

/// A fresh account id: a random UUID, which is a valid [`AccountId`] in its hyphenated lowercase
/// form.
pub fn new_account_id() -> AccountId {
    account_id_from_uuid(Uuid::new_v4())
}

/// The account id that is this UUID's hyphenated lowercase text.
pub fn account_id_from_uuid(uuid: Uuid) -> AccountId {
    // Hyphenated lowercase is 36 bytes of lowercase hex and `-`, which the grammar accepts.
    AccountId::parse(&uuid.to_string()).expect("a UUID's text is a valid account id")
}

macro_rules! uuid_id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(Uuid);

        impl $name {
            /// A fresh, random identifier.
            ///
            /// Named `generate` rather than `new` so that no `Default` impl is implied: a
            /// derived default would silently mint a new id inside `..Default::default()`,
            /// which is never what the caller meant.
            pub fn generate() -> Self {
                Self(Uuid::new_v4())
            }

            /// Wrap an existing UUID, e.g. one read back from the store.
            pub const fn from_uuid(uuid: Uuid) -> Self {
                Self(uuid)
            }

            /// The underlying UUID, for storage and logging.
            pub const fn as_uuid(&self) -> &Uuid {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Display::fmt(&self.0, f)
            }
        }

        impl std::str::FromStr for $name {
            type Err = uuid::Error;

            /// The id written as a UUID, as [`fmt::Display`] writes it.
            fn from_str(text: &str) -> Result<Self, uuid::Error> {
                text.parse().map(Self)
            }
        }
    };
}

uuid_id!(
    /// One conversation, scoped to an account. Threads are not merged across accounts in v1.
    ThreadId
);
uuid_id!(
    /// One message. Distinct from [`crate::MessageKey`], which is how we recognise the *same*
    /// message arriving under a different [`crate::RemoteRef`].
    MessageId
);
uuid_id!(
    /// One draft, local-first and persisted before it is ever sent.
    DraftId
);
uuid_id!(
    /// One template: a message kept to start new ones from. Local only, never on a server.
    TemplateId
);
uuid_id!(
    /// One rule: a filter and what to do with the mail it matches. Local, and compiled to a
    /// server's Sieve script where the server takes one.
    RuleId
);
uuid_id!(
    /// One flat label. Provider folders and Gmail categories become labels too; see
    /// [`crate::LabelOrigin`].
    LabelId
);
uuid_id!(
    /// One saved view. Views are local rows and never go on the wire.
    ViewId
);
uuid_id!(
    /// Content-addressed bytes on disk: raw `.eml`, unsanitized HTML, attachment parts.
    BlobId
);
uuid_id!(
    /// One send-as identity belonging to an account.
    IdentityId
);
uuid_id!(
    /// One signature of an identity's. Local only, never on a server.
    SignatureId
);
uuid_id!(
    /// One applied [`crate::Patch`]. Recorded so a pending local change can be re-layered on
    /// top of server truth, or undone if its remote counterpart fails permanently.
    ChangeId
);

/// A queued unit of remote work. Store-assigned and monotonic, because the outbox drains in
/// insertion order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct OutboxId(i64);

impl OutboxId {
    /// Wrap a store-assigned rowid.
    pub const fn from_i64(raw: i64) -> Self {
        Self(raw)
    }

    /// The underlying rowid.
    pub const fn as_i64(&self) -> i64 {
        self.0
    }
}

impl fmt::Display for OutboxId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}
