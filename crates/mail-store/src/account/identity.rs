//! The send-as addresses of an account. Its signature, as an [`Identity`] says it, is the text of
//! its default for new mail: the signature table is the one home of signature text.

use mail_domain::{AccountId, Address, Identity, IdentityId};
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqliteConnection};

use super::signature;
use crate::codec::{self, unreadable};
use crate::transaction::sealed::Sealed;
use crate::{Reads, StoreError, Write, blocked};

const GET: &str = include_str!("../../sql/account/identity_get.sql");
const LIST: &str = include_str!("../../sql/account/identities.sql");
const FOR_ADDRESS: &str = include_str!("../../sql/account/identity_for_address.sql");
const ADDRESSES: &str = include_str!("../../sql/account/identity_addresses.sql");
const INSERT: &str = include_str!("../../sql/account/identity_insert.sql");
const TAKEN: &str = include_str!("../../sql/account/identity_taken.sql");
const UPDATE: &str = include_str!("../../sql/account/identity_update.sql");
const OWNER: &str = include_str!("../../sql/account/identity_owner.sql");
const HEIR: &str = include_str!("../../sql/account/identity_heir.sql");
const REDRAFT: &str = include_str!("../../sql/account/identity_redraft.sql");
const RETEMPLATE: &str = include_str!("../../sql/account/identity_retemplate.sql");
const REMOVE: &str = include_str!("../../sql/account/identity_remove.sql");
const CLEAR_DEFAULT: &str = include_str!("../../sql/account/identity_clear_default.sql");
const SET_DEFAULT: &str = include_str!("../../sql/account/identity_set_default.sql");

/// The account's identities, the default first and then by id, so the same one comes first every
/// time.
pub async fn identities(
    reads: &mut impl Reads,
    account: &AccountId,
) -> Result<Vec<Identity>, StoreError> {
    let rows = sqlx::query(LIST)
        .bind(account.as_str())
        .fetch_all(reads.connection())
        .await?;
    rows.iter().map(identity_of).collect()
}

/// The identity with this id, if there is one.
pub async fn identity(
    reads: &mut impl Reads,
    id: IdentityId,
) -> Result<Option<Identity>, StoreError> {
    let row = sqlx::query(GET)
        .bind(codec::id_blob(id.as_uuid()))
        .fetch_optional(reads.connection())
        .await?;
    row.as_ref().map(identity_of).transpose()
}

/// The identity of the user's with this address, on any account, ignoring case: the default one
/// when an address is on several.
pub async fn identity_for_address(
    reads: &mut impl Reads,
    address: &str,
) -> Result<Option<Identity>, StoreError> {
    let row = sqlx::query(FOR_ADDRESS)
        .bind(address.trim())
        .fetch_optional(reads.connection())
        .await?;
    row.as_ref().map(identity_of).transpose()
}

/// Every address the user sends from on any account, as the identities have them.
pub async fn identity_addresses(reads: &mut impl Reads) -> Result<Vec<String>, StoreError> {
    Ok(sqlx::query_scalar::<_, String>(ADDRESSES)
        .fetch_all(reads.connection())
        .await?)
}

/// Adds an identity to its account: an alias the account also sends as. A signature it arrives
/// with is its first, the default for both uses. [`StoreError::NotFound`] when the account is not
/// here; [`StoreError::Conflict`] when one of its identities already has the address, whatever
/// its case, when the id is taken, or when it is a second default.
pub async fn insert_identity(write: &mut Write, identity: &Identity) -> Result<(), StoreError> {
    if !super::exists(write, &identity.account).await? {
        return Err(StoreError::NotFound { what: "account" });
    }
    refuse_taken(
        write.connection(),
        &identity.account,
        identity.from.email.as_str(),
        None,
    )
    .await?;
    let before = blocked::footing(write).await?;
    if !insert_stored(write.connection(), &identity.account, identity).await? {
        return Err(StoreError::Conflict {
            why: format!("identity {} is already stored", identity.id),
        });
    }
    blocked::moved(write, before).await?;
    write.touch_account(identity.account.clone());
    Ok(())
}

/// Changes who an identity says it is: its name and address, and where replies to it go. Its
/// signature, its account and whether it is the default are not this call's.
/// [`StoreError::NotFound`] when there is no such identity; [`StoreError::Conflict`] when another
/// identity of its account has the address.
pub async fn update_identity(
    write: &mut Write,
    id: IdentityId,
    from: &Address,
    reply_to: Option<&Address>,
) -> Result<(), StoreError> {
    let (account, _) = owner(write, id).await?;
    refuse_taken(write.connection(), &account, from.email.as_str(), Some(id)).await?;
    let before = blocked::footing(write).await?;
    sqlx::query(UPDATE)
        .bind(&from.name)
        .bind(from.email.as_str())
        .bind(reply_to.and_then(|reply| reply.name.clone()))
        .bind(reply_to.map(|reply| reply.email.as_str().to_owned()))
        .bind(codec::id_blob(id.as_uuid()))
        .execute(write.connection())
        .await?;
    blocked::moved(write, before).await?;
    write.touch_account(account);
    Ok(())
}

/// Makes the identity the default of its account, taking that from the one that had it.
/// [`StoreError::NotFound`] when there is no such identity.
pub async fn set_default_identity(write: &mut Write, id: IdentityId) -> Result<(), StoreError> {
    let (account, _) = owner(write, id).await?;
    sqlx::query(CLEAR_DEFAULT)
        .bind(account.as_str())
        .bind(codec::id_blob(id.as_uuid()))
        .execute(write.connection())
        .await?;
    sqlx::query(SET_DEFAULT)
        .bind(codec::id_blob(id.as_uuid()))
        .execute(write.connection())
        .await?;
    write.touch_account(account);
    Ok(())
}

/// Removes an identity, handing the drafts and templates that were from it to its account's
/// default (they refer to it, and one whose identity is gone cannot be sent). The default itself
/// is not removed: [`StoreError::Conflict`], since an account without one has nothing to send as.
/// [`StoreError::NotFound`] when there is no such identity.
pub async fn remove_identity(write: &mut Write, id: IdentityId) -> Result<(), StoreError> {
    let (account, default) = owner(write, id).await?;
    if default {
        return Err(StoreError::Conflict {
            why: format!("identity {id} is its account's default"),
        });
    }
    let blob = codec::id_blob(id.as_uuid());
    let heir = sqlx::query_scalar::<_, Vec<u8>>(HEIR)
        .bind(account.as_str())
        .bind(&blob)
        .fetch_optional(write.connection())
        .await?;
    if let Some(heir) = heir {
        let drafts = sqlx::query(REDRAFT)
            .bind(&heir)
            .bind(&blob)
            .execute(write.connection())
            .await?;
        let templates = sqlx::query(RETEMPLATE)
            .bind(&heir)
            .bind(&blob)
            .execute(write.connection())
            .await?;
        if drafts.rows_affected() + templates.rows_affected() > 0 {
            write.touch(crate::Areas::DRAFTS);
        }
    }
    let before = blocked::footing(write).await?;
    sqlx::query(REMOVE)
        .bind(&blob)
        .execute(write.connection())
        .await?;
    blocked::moved(write, before).await?;
    write.touch_account(account);
    Ok(())
}

/// The account an identity is of, and whether it is the default; [`StoreError::NotFound`] when
/// there is no such identity.
pub(super) async fn owner(
    reads: &mut impl Reads,
    id: IdentityId,
) -> Result<(AccountId, bool), StoreError> {
    let row = sqlx::query(OWNER)
        .bind(codec::id_blob(id.as_uuid()))
        .fetch_optional(reads.connection())
        .await?
        .ok_or(StoreError::NotFound { what: "identity" })?;
    let account = codec::account_from(&row.try_get::<String, _>("account")?)
        .map_err(unreadable("identity account"))?;
    Ok((account, row.try_get("is_default")?))
}

/// Writes an identity under `account` unless its id is stored, with the signature it arrives
/// with. Whether it was written.
pub(super) async fn insert_stored(
    conn: &mut SqliteConnection,
    account: &AccountId,
    identity: &Identity,
) -> Result<bool, StoreError> {
    let added = sqlx::query(INSERT)
        .bind(codec::id_blob(identity.id.as_uuid()))
        .bind(account.as_str())
        .bind(&identity.from.name)
        .bind(identity.from.email.as_str())
        .bind(
            identity
                .reply_to
                .as_ref()
                .and_then(|reply| reply.name.clone()),
        )
        .bind(
            identity
                .reply_to
                .as_ref()
                .map(|reply| reply.email.as_str().to_owned()),
        )
        .bind(codec::is_default(identity.default))
        .execute(&mut *conn)
        .await?
        .rows_affected()
        > 0;
    if added
        && let Some(text) = identity
            .signature
            .as_deref()
            .filter(|text| !text.trim().is_empty())
    {
        signature::insert_unnamed(conn, identity.id, text).await?;
    }
    Ok(added)
}

/// [`StoreError::Conflict`] when an identity of `account` other than `except` already sends as
/// `email`, compared as the lookups compare it: without case.
async fn refuse_taken(
    conn: &mut SqliteConnection,
    account: &AccountId,
    email: &str,
    except: Option<IdentityId>,
) -> Result<(), StoreError> {
    let taken = sqlx::query_scalar::<_, i64>(TAKEN)
        .bind(account.as_str())
        .bind(email.trim())
        .bind(except.map(|id| codec::id_blob(id.as_uuid())))
        .fetch_optional(conn)
        .await?;
    match taken {
        Some(_) => Err(StoreError::Conflict {
            why: format!(
                "an identity of the account already sends as {}",
                email.trim()
            ),
        }),
        None => Ok(()),
    }
}

/// An identity out of a row of the identity statements.
fn identity_of(row: &SqliteRow) -> Result<Identity, StoreError> {
    let what = "identity";
    let id = codec::id_from(&row.try_get::<Vec<u8>, _>("id")?).map_err(unreadable(what))?;
    let account =
        codec::account_from(&row.try_get::<String, _>("account")?).map_err(unreadable(what))?;
    let from = codec::address_from(row.try_get("name")?, &row.try_get::<String, _>("email")?)
        .map_err(unreadable(what))?;
    let reply_to = row
        .try_get::<Option<String>, _>("reply_email")?
        .map(|email| {
            codec::address_from(row.try_get("reply_name")?, &email).map_err(unreadable(what))
        })
        .transpose()?;
    Ok(Identity {
        id: IdentityId::from_uuid(id),
        account,
        from,
        reply_to,
        signature: row.try_get("signature")?,
        default: codec::default_of(row.try_get("is_default")?),
    })
}
