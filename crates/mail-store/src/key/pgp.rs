//! OpenPGP public keys: the table `pgp_key`, and its addresses, ids and user ids. The secret
//! half is not here: `secret` says only whether the keyring holds it.

use std::collections::HashMap;

use email_crypto::openpgp::{Fingerprint, KeyId};
use mail_domain::{KeySource, KeyTrust, PgpKey, SecretHeld};
use mail_logic::keys;
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use super::{lowered, texts};
use crate::codec::{self, Word, unreadable};
use crate::transaction::sealed::Sealed;
use crate::{Areas, Reads, StoreError, Write, account};

const GET: &str = include_str!("../../sql/key/pgp_get.sql");
const LIST: &str = include_str!("../../sql/key/pgp_list.sql");
const SECRET: &str = include_str!("../../sql/key/pgp_secret.sql");
const BY_EMAIL: &str = include_str!("../../sql/key/pgp_by_email.sql");
const BY_ID: &str = include_str!("../../sql/key/pgp_by_id.sql");
const EMAILS: &str = include_str!("../../sql/key/pgp_emails.sql");
const IDS: &str = include_str!("../../sql/key/pgp_ids.sql");
const UIDS: &str = include_str!("../../sql/key/pgp_uids.sql");
const ALL_EMAILS: &str = include_str!("../../sql/key/pgp_all_emails.sql");
const ALL_IDS: &str = include_str!("../../sql/key/pgp_all_ids.sql");
const ALL_UIDS: &str = include_str!("../../sql/key/pgp_all_uids.sql");
const UPSERT: &str = include_str!("../../sql/key/pgp_upsert.sql");
const CLEAR_EMAILS: &str = include_str!("../../sql/key/pgp_clear_emails.sql");
const CLEAR_IDS: &str = include_str!("../../sql/key/pgp_clear_ids.sql");
const CLEAR_UIDS: &str = include_str!("../../sql/key/pgp_clear_uids.sql");
const INSERT_EMAIL: &str = include_str!("../../sql/key/pgp_insert_email.sql");
const INSERT_ID: &str = include_str!("../../sql/key/pgp_insert_id.sql");
const INSERT_UID: &str = include_str!("../../sql/key/pgp_insert_uid.sql");
const SET_TRUST: &str = include_str!("../../sql/key/pgp_set_trust.sql");
const REMOVE: &str = include_str!("../../sql/key/pgp_remove.sql");

const WHAT: &str = "pgp key";

/// Every key held, by fingerprint.
pub async fn list(reads: &mut impl Reads) -> Result<Vec<PgpKey>, StoreError> {
    let rows = sqlx::query(LIST).fetch_all(reads.connection()).await?;
    let mut emails = grouped(reads, ALL_EMAILS).await?;
    let mut ids = grouped(reads, ALL_IDS).await?;
    let mut uids = grouped(reads, ALL_UIDS).await?;
    rows.iter()
        .map(|row| {
            let fingerprint: String = row.try_get("fingerprint")?;
            // A key with no address, id or user id has no child rows: an empty list loses nothing.
            key_of(
                row,
                super::rows_of(&mut emails, &fingerprint),
                super::rows_of(&mut ids, &fingerprint),
                super::rows_of(&mut uids, &fingerprint),
            )
        })
        .collect()
}

/// The key with this fingerprint, if one is held.
pub async fn get(
    reads: &mut impl Reads,
    fingerprint: Fingerprint,
) -> Result<Option<PgpKey>, StoreError> {
    let text = codec::pgp_fingerprint_text(fingerprint);
    let Some(row) = sqlx::query(GET)
        .bind(&text)
        .fetch_optional(reads.connection())
        .await?
    else {
        return Ok(None);
    };
    let emails = texts(reads, EMAILS, &text).await?;
    let ids = texts(reads, IDS, &text).await?;
    let uids = texts(reads, UIDS, &text).await?;
    key_of(&row, emails, ids, uids).map(Some)
}

/// The keys for `address`, compared whole and without regard to case, best first
/// ([`mail_logic::keys::preferred_keys`]).
pub async fn for_address(reads: &mut impl Reads, address: &str) -> Result<Vec<PgpKey>, StoreError> {
    let found = texts(reads, BY_EMAIL, &codec::address_key(address)).await?;
    Ok(keys::preferred_keys(load(reads, &found).await?))
}

/// The keys a message could mean by `id`, a primary key's id or a subkey's, best first as
/// [`for_address`] orders them.
pub async fn for_key_id(reads: &mut impl Reads, id: KeyId) -> Result<Vec<PgpKey>, StoreError> {
    let found = texts(reads, BY_ID, &codec::key_id_text(id)).await?;
    Ok(keys::preferred_keys(load(reads, &found).await?))
}

/// The keys whose secret half the keyring holds, by fingerprint.
pub async fn with_secret(reads: &mut impl Reads) -> Result<Vec<PgpKey>, StoreError> {
    let found: Vec<String> = sqlx::query_scalar(SECRET)
        .fetch_all(reads.connection())
        .await?;
    load(reads, &found).await
}

/// Keeps a key, folded into the record of the same key if there is one ([`PgpKey::merged`]), and
/// returns what is now stored. Writes nothing, and says nothing, when that is what was held.
pub async fn put(write: &mut Write, key: PgpKey) -> Result<PgpKey, StoreError> {
    let key = PgpKey {
        emails: lowered(&key.emails),
        ..key
    };
    let held = get(write, key.fingerprint).await?;
    let merged = match &held {
        Some(held) => held.clone().merged(key),
        None => key,
    };
    if held.as_ref() == Some(&merged) {
        return Ok(merged);
    }
    write_key(write, &merged).await?;
    write.touch(Areas::KEYS);
    Ok(merged)
}

/// Marks a key verified by the user, or takes that back. [`StoreError::NotFound`] when there is
/// no such key.
pub async fn set_trust(
    write: &mut Write,
    fingerprint: Fingerprint,
    trust: KeyTrust,
) -> Result<(), StoreError> {
    let done = sqlx::query(SET_TRUST)
        .bind(trust.word())
        .bind(codec::pgp_fingerprint_text(fingerprint))
        .execute(write.connection())
        .await?;
    account::changed(done, WHAT)?;
    write.touch(Areas::KEYS);
    Ok(())
}

/// Forgets a key; a peer that pointed at it is left pointing at none. Whether there was one.
pub async fn remove(write: &mut Write, fingerprint: Fingerprint) -> Result<bool, StoreError> {
    let done = sqlx::query(REMOVE)
        .bind(codec::pgp_fingerprint_text(fingerprint))
        .execute(write.connection())
        .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    write.touch(Areas::KEYS);
    Ok(true)
}

async fn write_key(write: &mut Write, key: &PgpKey) -> Result<(), StoreError> {
    let fingerprint = codec::pgp_fingerprint_text(key.fingerprint);
    sqlx::query(UPSERT)
        .bind(&fingerprint)
        .bind(key.key.as_slice())
        .bind(key.source.word())
        .bind(key.trust.word())
        .bind(key.secret.word())
        .bind(codec::millis(key.first_seen))
        .bind(codec::millis(key.last_seen))
        .bind(key.created.map(codec::millis))
        .bind(key.expires.map(codec::millis))
        .execute(write.connection())
        .await?;
    for clear in [CLEAR_EMAILS, CLEAR_IDS, CLEAR_UIDS] {
        sqlx::query(clear)
            .bind(&fingerprint)
            .execute(write.connection())
            .await?;
    }
    for email in &key.emails {
        sqlx::query(INSERT_EMAIL)
            .bind(&fingerprint)
            .bind(email)
            .execute(write.connection())
            .await?;
    }
    for id in &key.key_ids {
        sqlx::query(INSERT_ID)
            .bind(&fingerprint)
            .bind(codec::key_id_text(*id))
            .execute(write.connection())
            .await?;
    }
    for (position, uid) in (0_i64..).zip(&key.user_ids) {
        sqlx::query(INSERT_UID)
            .bind(&fingerprint)
            .bind(position)
            .bind(uid)
            .execute(write.connection())
            .await?;
    }
    Ok(())
}

/// The keys at these fingerprints, in the order given; one that is gone is left out.
async fn load(reads: &mut impl Reads, fingerprints: &[String]) -> Result<Vec<PgpKey>, StoreError> {
    let mut keys = Vec::with_capacity(fingerprints.len());
    for text in fingerprints {
        let fingerprint = codec::pgp_fingerprint_from(text).map_err(unreadable(WHAT))?;
        keys.extend(get(reads, fingerprint).await?);
    }
    Ok(keys)
}

/// The (key, text) pairs `sql` selects, grouped by key, in row order.
async fn grouped(
    reads: &mut impl Reads,
    sql: &'static str,
) -> Result<HashMap<String, Vec<String>>, StoreError> {
    let rows = sqlx::query(sql).fetch_all(reads.connection()).await?;
    let mut by_key: HashMap<String, Vec<String>> = HashMap::new();
    for row in &rows {
        by_key
            .entry(row.try_get(0)?)
            .or_default()
            .push(row.try_get(1)?);
    }
    Ok(by_key)
}

fn key_of(
    row: &SqliteRow,
    emails: Vec<String>,
    ids: Vec<String>,
    user_ids: Vec<String>,
) -> Result<PgpKey, StoreError> {
    let instant = |column: &str| -> Result<_, StoreError> {
        codec::instant_from(row.try_get(column)?).map_err(unreadable(WHAT))
    };
    let optional = |column: &str| -> Result<_, StoreError> {
        codec::instant_opt(row.try_get(column)?).map_err(unreadable(WHAT))
    };
    Ok(PgpKey {
        fingerprint: codec::pgp_fingerprint_from(&row.try_get::<String, _>("fingerprint")?)
            .map_err(unreadable(WHAT))?,
        key_ids: ids
            .iter()
            .map(|id| codec::key_id_from(id))
            .collect::<Result<_, _>>()
            .map_err(unreadable("pgp key id"))?,
        user_ids,
        emails,
        key: row.try_get("key")?,
        source: KeySource::from_word(&row.try_get::<String, _>("source")?)
            .map_err(unreadable("key source"))?,
        first_seen: instant("first_seen")?,
        last_seen: instant("last_seen")?,
        trust: KeyTrust::from_word(&row.try_get::<String, _>("trust")?)
            .map_err(unreadable("key trust"))?,
        secret: SecretHeld::from_word(&row.try_get::<String, _>("secret")?)
            .map_err(unreadable("key secret"))?,
        created: optional("created")?,
        expires: optional("expires")?,
    })
}
