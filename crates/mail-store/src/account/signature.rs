//! Signatures: several to an identity, in the order they were made. An identity has at most one
//! default for new mail and one for replies (the table's unique indexes), so a write that makes
//! one the default takes the flag off the one that had it.

use mail_domain::{IdentityId, IsDefault, Signature, SignatureId, SignatureUse, UNNAMED_SIGNATURE};
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqliteConnection};

use super::identity;
use crate::codec::{self, unreadable};
use crate::transaction::sealed::Sealed;
use crate::{Reads, StoreError, Write};

const LIST: &str = include_str!("../../sql/account/signatures.sql");
const GET: &str = include_str!("../../sql/account/signature_get.sql");
const DEFAULT_NEW: &str = include_str!("../../sql/account/signature_default_new.sql");
const DEFAULT_REPLIES: &str = include_str!("../../sql/account/signature_default_replies.sql");
const INSERT: &str = include_str!("../../sql/account/signature_insert.sql");
const UPSERT: &str = include_str!("../../sql/account/signature_upsert.sql");
const CLEAR_NEW: &str = include_str!("../../sql/account/signature_clear_new.sql");
const CLEAR_REPLIES: &str = include_str!("../../sql/account/signature_clear_replies.sql");
const REMOVE: &str = include_str!("../../sql/account/signature_remove.sql");

/// The identity's signatures, oldest first.
pub async fn signatures(
    reads: &mut impl Reads,
    identity: IdentityId,
) -> Result<Vec<Signature>, StoreError> {
    let rows = sqlx::query(LIST)
        .bind(codec::id_blob(identity.as_uuid()))
        .fetch_all(reads.connection())
        .await?;
    rows.iter().map(signature_of).collect()
}

/// The signature with this id, if there is one.
pub async fn signature(
    reads: &mut impl Reads,
    id: SignatureId,
) -> Result<Option<Signature>, StoreError> {
    let row = sqlx::query(GET)
        .bind(codec::id_blob(id.as_uuid()))
        .fetch_optional(reads.connection())
        .await?;
    row.as_ref().map(signature_of).transpose()
}

/// The identity's default for `purpose`, if it has one.
pub async fn default_signature(
    reads: &mut impl Reads,
    identity: IdentityId,
    purpose: SignatureUse,
) -> Result<Option<Signature>, StoreError> {
    let statement = match purpose {
        SignatureUse::NewMail => DEFAULT_NEW,
        SignatureUse::Replies => DEFAULT_REPLIES,
    };
    let row = sqlx::query(statement)
        .bind(codec::id_blob(identity.as_uuid()))
        .fetch_optional(reads.connection())
        .await?;
    row.as_ref().map(signature_of).transpose()
}

/// Writes a signature, a new one or over the one with its id, which keeps its place in the list.
/// A default it is made takes that flag off the identity's other signatures.
/// [`StoreError::NotFound`] when the identity is not here.
pub async fn put_signature(write: &mut Write, signature: &Signature) -> Result<(), StoreError> {
    let (account, _) = identity::owner(write, signature.identity).await?;
    let identity = codec::id_blob(signature.identity.as_uuid());
    let id = codec::id_blob(signature.id.as_uuid());
    for (purpose, clear) in [
        (SignatureUse::NewMail, CLEAR_NEW),
        (SignatureUse::Replies, CLEAR_REPLIES),
    ] {
        if signature.default_for(purpose) == IsDefault::Default {
            sqlx::query(clear)
                .bind(&identity)
                .bind(&id)
                .execute(write.connection())
                .await?;
        }
    }
    sqlx::query(UPSERT)
        .bind(&id)
        .bind(&identity)
        .bind(&signature.name)
        .bind(&signature.html)
        .bind(&signature.text)
        .bind(codec::is_default(signature.new_mail))
        .bind(codec::is_default(signature.replies))
        .execute(write.connection())
        .await?;
    write.touch_account(account);
    Ok(())
}

/// Removes a signature. [`StoreError::NotFound`] when there was none.
pub async fn remove_signature(write: &mut Write, id: SignatureId) -> Result<(), StoreError> {
    let Some(had) = signature(write, id).await? else {
        return Err(StoreError::NotFound { what: "signature" });
    };
    let (account, _) = identity::owner(write, had.identity).await?;
    sqlx::query(REMOVE)
        .bind(codec::id_blob(id.as_uuid()))
        .execute(write.connection())
        .await?;
    write.touch_account(account);
    Ok(())
}

/// Sets the text of an identity's default signature for new mail, or removes that signature with
/// `None`: the one signature `mailo signature` speaks of.
///
/// Set, it replaces the default's words and drops any HTML it had, which said something else;
/// with no default yet, it is a new signature, the default for new mail and, when no other is,
/// for replies. [`StoreError::NotFound`] when the identity is not here.
pub async fn set_signature(
    write: &mut Write,
    identity: IdentityId,
    text: Option<&str>,
) -> Result<(), StoreError> {
    let had = default_signature(write, identity, SignatureUse::NewMail).await?;
    let replies = default_signature(write, identity, SignatureUse::Replies).await?;
    match (text, had) {
        (Some(text), Some(had)) => {
            put_signature(
                write,
                &Signature {
                    html: None,
                    text: text.to_owned(),
                    ..had
                },
            )
            .await
        }
        (Some(text), None) => {
            put_signature(
                write,
                &Signature {
                    id: SignatureId::generate(),
                    identity,
                    name: UNNAMED_SIGNATURE.to_owned(),
                    html: None,
                    text: text.to_owned(),
                    new_mail: IsDefault::Default,
                    replies: codec::default_of(replies.is_none()),
                },
            )
            .await
        }
        (None, Some(had)) => remove_signature(write, had.id).await,
        (None, None) => identity::owner(write, identity).await.map(|_| ()),
    }
}

/// Writes the first signature of an identity: unnamed, the default for both uses.
pub(super) async fn insert_unnamed(
    conn: &mut SqliteConnection,
    identity: IdentityId,
    text: &str,
) -> Result<(), StoreError> {
    sqlx::query(INSERT)
        .bind(codec::id_blob(SignatureId::generate().as_uuid()))
        .bind(codec::id_blob(identity.as_uuid()))
        .bind(UNNAMED_SIGNATURE)
        .bind(None::<String>)
        .bind(text)
        .bind(true)
        .bind(true)
        .execute(conn)
        .await?;
    Ok(())
}

/// A signature out of a row of the signature statements.
fn signature_of(row: &SqliteRow) -> Result<Signature, StoreError> {
    let what = "signature";
    Ok(Signature {
        id: SignatureId::from_uuid(
            codec::id_from(&row.try_get::<Vec<u8>, _>("id")?).map_err(unreadable(what))?,
        ),
        identity: IdentityId::from_uuid(
            codec::id_from(&row.try_get::<Vec<u8>, _>("identity")?).map_err(unreadable(what))?,
        ),
        name: row.try_get("name")?,
        html: row.try_get("body_html")?,
        text: row.try_get("body_text")?,
        new_mail: codec::default_of(row.try_get("for_new")?),
        replies: codec::default_of(row.try_get("for_replies")?),
    })
}
