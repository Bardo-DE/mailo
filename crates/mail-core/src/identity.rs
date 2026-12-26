//! Who an account sends as: its own address under the name the person gives it, and the aliases
//! they add beside it, each with its own name and, if they want one, its own Reply-To.
//!
//! The rows are the `identity` table's, which is what a draft names ([`crate::compose`] reads
//! the same side) and what the account's plan lists (`AccountPlan.identities`), which the vacation
//! reply and the "is this mine" test read.
//!
//! What the person typed comes in as text and is read here, once, so the Settings page and any
//! later caller refuse the same things: an alias needs an address, a Reply-To that is given must
//! be one, and a blank name is no name.

use crate::compose::DraftError;
use mail_domain::account::Typed;

use crate::error::CoreError;
use mail_domain::AccountId;
use mail_domain::{Address, Identity, IdentityId, IsDefault};
use mail_store::{Reads, Store, StoreError, account};

/// The `From` that `typed` says: the name trimmed, and none when it is blank, which goes out as
/// the bare address rather than as an empty quoted name.
fn from_of(typed: &Typed) -> Result<Address, CoreError> {
    // Read as an entry of a recipient box, so a `Name <a@b.test>` typed here still gives the
    // address inside.
    let entry: Address = typed.email.trim().parse()?;
    Ok(Address {
        name: name(&typed.name),
        email: entry.email,
    })
}

/// The Reply-To that `typed` says: none when the field is blank.
fn reply_to_of(typed: &Typed) -> Result<Option<Address>, CoreError> {
    let text = typed.reply_to.trim();
    if text.is_empty() {
        return Ok(None);
    }
    Ok(Some(text.parse()?))
}

/// A typed name as it is kept: trimmed, and none when nothing is left.
fn name(typed: &str) -> Option<String> {
    let trimmed = typed.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// The account's identities, its own address first and then its aliases, as the table holds
/// them.
pub async fn of_account(store: &Store, account: AccountId) -> Result<Vec<Identity>, CoreError> {
    let mut read = store.read().await?;
    Ok(account::identities(&mut read, &account).await?)
}

/// Give the account's own address the name its mail goes out under, or take it away with a
/// blank one. The address, Reply-To and signature are left as they are.
pub async fn set_name(
    store: &Store,
    account: AccountId,
    typed: &str,
) -> Result<Identity, CoreError> {
    let mut write = store.write().await?;
    let own = crate::compose::identity_of(&mut write, account, None).await?;
    let from = Address {
        name: name(typed),
        email: own.from.email.clone(),
    };
    account::update_identity(&mut write, own.id, &from, own.reply_to.as_ref()).await?;
    write.commit().await?;
    Ok(Identity { from, ..own })
}

/// Add an alias to `account`: another address it sends as, with its own name and Reply-To.
///
/// Refused, with nothing written, when the address is not one, when the account already sends
/// as it, and when the account has no identity of its own yet: an alias beside nothing would
/// become the default by being the only row.
pub async fn add_alias(
    store: &Store,
    account: AccountId,
    typed: &Typed,
) -> Result<Identity, CoreError> {
    let mut write = store.write().await?;
    crate::compose::identity_of(&mut write, account.clone(), None).await?;
    let alias = Identity {
        id: IdentityId::generate(),
        account,
        from: from_of(typed)?,
        reply_to: reply_to_of(typed)?,
        signature: None,
        default: IsDefault::Alternate,
    };
    refuse_taken(&mut write, &alias.account, &alias.from, None).await?;
    account::insert_identity(&mut write, &alias).await?;
    write.commit().await?;
    Ok(alias)
}

/// Change an identity to what was typed. The account's own address keeps its address, which is
/// the one it signs in as: [`DraftError::OwnAddressStays`] when another was typed for it.
pub async fn edit(store: &Store, id: IdentityId, typed: &Typed) -> Result<Identity, CoreError> {
    let mut write = store.write().await?;
    let had = held(&mut write, id).await?;
    let from = from_of(typed)?;
    if had.default == IsDefault::Default && from.email != had.from.email {
        return Err(CoreError::from(DraftError::OwnAddressStays));
    }
    let reply_to = reply_to_of(typed)?;
    refuse_taken(&mut write, &had.account, &from, Some(id)).await?;
    account::update_identity(&mut write, id, &from, reply_to.as_ref()).await?;
    write.commit().await?;
    Ok(Identity {
        from,
        reply_to,
        ..had
    })
}

/// Remove an alias. Drafts written as it go to the account's own address (the store moves
/// them); the account's own address is not removed ([`DraftError::OwnAddressStays`]).
pub async fn remove_alias(store: &Store, id: IdentityId) -> Result<(), CoreError> {
    let mut write = store.write().await?;
    let had = held(&mut write, id).await?;
    if had.default == IsDefault::Default {
        return Err(CoreError::from(DraftError::OwnAddressStays));
    }
    account::remove_identity(&mut write, id).await?;
    write.commit().await?;
    Ok(())
}

/// [`DraftError::AlreadySendsAs`] when an identity of `account` other than `except` has the
/// address of `from`.
async fn refuse_taken(
    reads: &mut impl Reads,
    account: &AccountId,
    from: &Address,
    except: Option<IdentityId>,
) -> Result<(), CoreError> {
    let all = account::identities(reads, account).await?;
    if all
        .iter()
        .any(|one| Some(one.id) != except && one.from.email == from.email)
    {
        return Err(CoreError::from(DraftError::AlreadySendsAs {
            address: from.email.to_string(),
        }));
    }
    Ok(())
}

/// The identity `id`, which must be there.
async fn held(reads: &mut impl Reads, id: IdentityId) -> Result<Identity, CoreError> {
    account::identity(reads, id)
        .await?
        .ok_or(StoreError::NotFound { what: "identity" })
        .map_err(CoreError::from)
}
