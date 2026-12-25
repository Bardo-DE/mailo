//! What is kept in step with a contacts server ([`Source`]), when it was last tried and how that
//! went. Its address books name it ([`super::AddressBook::source`]).

use jiff::Timestamp;
use mail_domain::AccountId;
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::codec::{self, unreadable};
use crate::transaction::sealed::Sealed;
use crate::{Areas, Reads, StoreError, Write};

const LIST: &str = include_str!("../../sql/contact/source_list.sql");
const GET: &str = include_str!("../../sql/contact/source_get.sql");
const UPSERT: &str = include_str!("../../sql/contact/source_upsert.sql");
const REMOVE: &str = include_str!("../../sql/contact/source_remove.sql");
const CLAIM: &str = include_str!("../../sql/contact/source_claim.sql");
const RAN: &str = include_str!("../../sql/contact/source_ran.sql");
const FORGIVE: &str = include_str!("../../sql/contact/source_forgive.sql");

/// Where a source's contacts are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceKind {
    /// The contacts of an account's own provider, asked with the account's sign-in.
    Account(AccountId),
    /// A CardDAV server at an address the person gave.
    Server {
        url: String,
        /// The account it was added under, whose sign-in or keyring entry it uses. `None` for
        /// one added on its own, whose password is kept under the source's id.
        account: Option<AccountId>,
        /// The login its password goes with. `None` presents the account's own sign-in.
        login: Option<String>,
    },
}

/// Why the last try did not work, as far as what a person can do about it goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// The sign-in or password was not accepted.
    SignIn,
    /// The sign-in does not allow contacts to be read.
    Permission,
    /// The server could not be reached, or was busy.
    Unreachable,
    /// The server answered, and would not do what was asked.
    Refused,
    /// The keyring did not answer.
    Keyring,
    Other,
}

impl Failure {
    const WORDS: [(Failure, &'static str); 6] = [
        (Failure::SignIn, "sign_in"),
        (Failure::Permission, "permission"),
        (Failure::Unreachable, "unreachable"),
        (Failure::Refused, "refused"),
        (Failure::Keyring, "keyring"),
        (Failure::Other, "other"),
    ];

    fn word(self) -> &'static str {
        Self::WORDS
            .iter()
            .find(|(failure, _)| *failure == self)
            // Every variant is in the table.
            .map_or("other", |(_, word)| word)
    }

    fn of(word: &str) -> Self {
        Self::WORDS
            .iter()
            .find(|(_, known)| *known == word)
            // A word a later build wrote says only that the try failed.
            .map_or(Failure::Other, |(failure, _)| *failure)
    }
}

/// One thing kept in step with a contacts server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// A UUID, written without dashes or with them.
    pub id: String,
    pub kind: SourceKind,
    pub enabled: bool,
    /// When it was last tried.
    pub ran_at: Option<Timestamp>,
    /// When it last worked.
    pub done_at: Option<Timestamp>,
    /// Why the last try failed, and in the failure's own words; `None` when it worked.
    pub failure: Option<(Failure, String)>,
    /// Tries that have failed since one worked.
    pub failures: u32,
}

impl Source {
    /// The account it was made under, if any.
    pub fn account(&self) -> Option<&AccountId> {
        match &self.kind {
            SourceKind::Account(account) => Some(account),
            SourceKind::Server { account, .. } => account.as_ref(),
        }
    }
}

/// Every source.
pub async fn sources(reads: &mut impl Reads) -> Result<Vec<Source>, StoreError> {
    let rows = sqlx::query(LIST).fetch_all(reads.connection()).await?;
    rows.iter().map(source_of).collect()
}

/// The source with this id, if there is one.
pub async fn source(reads: &mut impl Reads, id: &str) -> Result<Option<Source>, StoreError> {
    let row = sqlx::query(GET)
        .bind(id)
        .fetch_optional(reads.connection())
        .await?;
    row.as_ref().map(source_of).transpose()
}

/// Adds a source, or replaces where the one with its id is and whether it is on. How its last
/// try went is [`source_ran`]'s to write.
pub async fn put_source(write: &mut Write, source: &Source) -> Result<(), StoreError> {
    let (kind, account, url, login) = match &source.kind {
        SourceKind::Account(account) => ("account", Some(account), None, None),
        SourceKind::Server {
            url,
            account,
            login,
        } => ("server", account.as_ref(), Some(url), login.as_ref()),
    };
    sqlx::query(UPSERT)
        .bind(&source.id)
        .bind(kind)
        .bind(account.map(AccountId::as_str))
        .bind(url)
        .bind(login)
        .bind(source.enabled)
        .execute(write.connection())
        .await?;
    write.touch(Areas::CONTACTS);
    Ok(())
}

/// Forgets a source. Its address books stay, kept in step by nothing. Whether there was one.
pub async fn remove_source(write: &mut Write, id: &str) -> Result<bool, StoreError> {
    let done = sqlx::query(REMOVE)
        .bind(id)
        .execute(write.connection())
        .await?;
    write.touch(Areas::CONTACTS);
    Ok(done.rows_affected() > 0)
}

/// Takes the source for one try until `till`, unless someone else holds it past `now`: what
/// keeps two processes, or two passes, from syncing it at once. Whether it was taken.
pub async fn claim_source(
    write: &mut Write,
    id: &str,
    now: Timestamp,
    till: Timestamp,
) -> Result<bool, StoreError> {
    let done = sqlx::query(CLAIM)
        .bind(codec::millis(till))
        .bind(id)
        .bind(codec::millis(now))
        .execute(write.connection())
        .await?;
    Ok(done.rows_affected() > 0)
}

/// Records how a try made at `at` went, and lets the claim on the source go.
pub async fn source_ran(
    write: &mut Write,
    id: &str,
    at: Timestamp,
    failure: Option<(Failure, &str)>,
) -> Result<(), StoreError> {
    let word = failure.map(|(failure, _)| failure.word());
    sqlx::query(RAN)
        .bind(codec::millis(at))
        .bind(failure.is_none().then(|| codec::millis(at)))
        .bind(word)
        .bind(failure.map(|(_, why)| why))
        .bind(word)
        .bind(id)
        .execute(write.connection())
        .await?;
    write.touch(Areas::CONTACTS);
    Ok(())
}

/// Forgets what went wrong for `account`'s sources, so they are tried again at once: the account
/// has signed in since.
pub async fn forgive_sources(write: &mut Write, account: &AccountId) -> Result<(), StoreError> {
    sqlx::query(FORGIVE)
        .bind(account.as_str())
        .execute(write.connection())
        .await?;
    write.touch(Areas::CONTACTS);
    Ok(())
}

fn source_of(row: &SqliteRow) -> Result<Source, StoreError> {
    let account = row
        .try_get::<Option<String>, _>("account")?
        .map(|text| codec::account_from(&text))
        .transpose()
        .map_err(unreadable("contact source"))?;
    let url: Option<String> = row.try_get("url")?;
    let kind = match (row.try_get::<String, _>("kind")?.as_str(), url, account) {
        ("account", _, Some(account)) => SourceKind::Account(account),
        (_, Some(url), account) => SourceKind::Server {
            url,
            account,
            login: row.try_get("login")?,
        },
        _ => {
            return Err(StoreError::NotFound {
                what: "contact source's address",
            });
        }
    };
    let instant = |column: &str| -> Result<Option<Timestamp>, StoreError> {
        codec::instant_opt(row.try_get(column)?).map_err(unreadable("contact source"))
    };
    let why: Option<String> = row.try_get("why")?;
    Ok(Source {
        id: row.try_get("id")?,
        kind,
        enabled: row.try_get("enabled")?,
        ran_at: instant("ran_at")?,
        done_at: instant("done_at")?,
        failure: row
            .try_get::<Option<String>, _>("failure")?
            // A failure with no words has none to give.
            .map(|word| (Failure::of(&word), why.unwrap_or_default())),
        // A count past what a u32 holds is as good as the largest.
        failures: u32::try_from(row.try_get::<i64, _>("failures")?).unwrap_or(u32::MAX),
    })
}
