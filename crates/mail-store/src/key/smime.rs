//! S/MIME certificates: the table `smime_cert`, and its addresses and issuer chain. The private
//! key is not here: `secret` says only whether the keyring holds it.

use std::collections::HashMap;

use email_crypto::smime::Fingerprint;
use mail_domain::{CertSource, KeyTrust, SecretHeld, SmimeCert};
use mail_logic::keys;
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use super::{blobs, lowered, texts};
use crate::codec::{self, Word, unreadable};
use crate::transaction::sealed::Sealed;
use crate::{Areas, Reads, StoreError, Write, account};

const GET: &str = include_str!("../../sql/key/smime_get.sql");
const LIST: &str = include_str!("../../sql/key/smime_list.sql");
const SECRET: &str = include_str!("../../sql/key/smime_secret.sql");
const BY_EMAIL: &str = include_str!("../../sql/key/smime_by_email.sql");
const EMAILS: &str = include_str!("../../sql/key/smime_emails.sql");
const CHAIN: &str = include_str!("../../sql/key/smime_chain.sql");
const ALL_EMAILS: &str = include_str!("../../sql/key/smime_all_emails.sql");
const ALL_CHAINS: &str = include_str!("../../sql/key/smime_all_chains.sql");
const UPSERT: &str = include_str!("../../sql/key/smime_upsert.sql");
const CLEAR_EMAILS: &str = include_str!("../../sql/key/smime_clear_emails.sql");
const CLEAR_CHAIN: &str = include_str!("../../sql/key/smime_clear_chain.sql");
const INSERT_EMAIL: &str = include_str!("../../sql/key/smime_insert_email.sql");
const INSERT_CHAIN: &str = include_str!("../../sql/key/smime_insert_chain.sql");
const SET_TRUST: &str = include_str!("../../sql/key/smime_set_trust.sql");
const REMOVE: &str = include_str!("../../sql/key/smime_remove.sql");

const WHAT: &str = "smime cert";

/// Every certificate held, by fingerprint.
pub async fn list(reads: &mut impl Reads) -> Result<Vec<SmimeCert>, StoreError> {
    let rows = sqlx::query(LIST).fetch_all(reads.connection()).await?;
    let mut emails: HashMap<String, Vec<String>> = HashMap::new();
    for row in &sqlx::query(ALL_EMAILS)
        .fetch_all(reads.connection())
        .await?
    {
        emails
            .entry(row.try_get(0)?)
            .or_default()
            .push(row.try_get(1)?);
    }
    let mut chains: HashMap<String, Vec<Vec<u8>>> = HashMap::new();
    for row in &sqlx::query(ALL_CHAINS)
        .fetch_all(reads.connection())
        .await?
    {
        chains
            .entry(row.try_get(0)?)
            .or_default()
            .push(row.try_get(1)?);
    }
    rows.iter()
        .map(|row| {
            let fingerprint: String = row.try_get("fingerprint")?;
            // A certificate with no address or no issuer sent with it has no child rows: an empty
            // list loses nothing.
            cert_of(
                row,
                super::rows_of(&mut emails, &fingerprint),
                super::rows_of(&mut chains, &fingerprint),
            )
        })
        .collect()
}

/// The certificate with this fingerprint, if one is held.
pub async fn get(
    reads: &mut impl Reads,
    fingerprint: Fingerprint,
) -> Result<Option<SmimeCert>, StoreError> {
    let text = codec::cert_fingerprint_text(fingerprint);
    let Some(row) = sqlx::query(GET)
        .bind(&text)
        .fetch_optional(reads.connection())
        .await?
    else {
        return Ok(None);
    };
    let emails = texts(reads, EMAILS, &text).await?;
    let chain = blobs(reads, CHAIN, &text).await?;
    cert_of(&row, emails, chain).map(Some)
}

/// The certificates for `address`, compared whole and without regard to case, best first
/// ([`mail_logic::keys::preferred_certs`]).
pub async fn for_address(
    reads: &mut impl Reads,
    address: &str,
) -> Result<Vec<SmimeCert>, StoreError> {
    let found = texts(reads, BY_EMAIL, &codec::address_key(address)).await?;
    Ok(keys::preferred_certs(load(reads, &found).await?))
}

/// The certificates whose private key the keyring holds, by fingerprint.
pub async fn with_secret(reads: &mut impl Reads) -> Result<Vec<SmimeCert>, StoreError> {
    let found: Vec<String> = sqlx::query_scalar(SECRET)
        .fetch_all(reads.connection())
        .await?;
    load(reads, &found).await
}

/// Keeps a certificate, folded into the record of the same certificate if there is one
/// ([`SmimeCert::merged`]), and returns what is now stored. Writes nothing, and says nothing,
/// when that is what was held.
pub async fn put(write: &mut Write, cert: SmimeCert) -> Result<SmimeCert, StoreError> {
    let cert = SmimeCert {
        emails: lowered(&cert.emails),
        ..cert
    };
    let held = get(write, cert.fingerprint).await?;
    let merged = match &held {
        Some(held) => held.clone().merged(cert),
        None => cert,
    };
    if held.as_ref() == Some(&merged) {
        return Ok(merged);
    }
    write_cert(write, &merged).await?;
    write.touch(Areas::KEYS);
    Ok(merged)
}

/// Marks a certificate trusted by the user, or takes that back. [`StoreError::NotFound`] when
/// there is no such certificate.
pub async fn set_trust(
    write: &mut Write,
    fingerprint: Fingerprint,
    trust: KeyTrust,
) -> Result<(), StoreError> {
    let done = sqlx::query(SET_TRUST)
        .bind(trust.word())
        .bind(codec::cert_fingerprint_text(fingerprint))
        .execute(write.connection())
        .await?;
    account::changed(done, WHAT)?;
    write.touch(Areas::KEYS);
    Ok(())
}

/// Forgets a certificate. Whether there was one.
pub async fn remove(write: &mut Write, fingerprint: Fingerprint) -> Result<bool, StoreError> {
    let done = sqlx::query(REMOVE)
        .bind(codec::cert_fingerprint_text(fingerprint))
        .execute(write.connection())
        .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    write.touch(Areas::KEYS);
    Ok(true)
}

async fn write_cert(write: &mut Write, cert: &SmimeCert) -> Result<(), StoreError> {
    let fingerprint = codec::cert_fingerprint_text(cert.fingerprint);
    sqlx::query(UPSERT)
        .bind(&fingerprint)
        .bind(&cert.subject)
        .bind(&cert.issuer)
        .bind(&cert.serial)
        .bind(codec::millis(cert.not_before))
        .bind(codec::millis(cert.not_after))
        .bind(cert.der.as_slice())
        .bind(cert.source.word())
        .bind(cert.trust.word())
        .bind(cert.secret.word())
        .bind(codec::millis(cert.first_seen))
        .bind(codec::millis(cert.last_seen))
        .execute(write.connection())
        .await?;
    for clear in [CLEAR_EMAILS, CLEAR_CHAIN] {
        sqlx::query(clear)
            .bind(&fingerprint)
            .execute(write.connection())
            .await?;
    }
    for email in &cert.emails {
        sqlx::query(INSERT_EMAIL)
            .bind(&fingerprint)
            .bind(email)
            .execute(write.connection())
            .await?;
    }
    for (position, der) in (0_i64..).zip(&cert.chain) {
        sqlx::query(INSERT_CHAIN)
            .bind(&fingerprint)
            .bind(position)
            .bind(der.as_slice())
            .execute(write.connection())
            .await?;
    }
    Ok(())
}

/// The certificates at these fingerprints, in the order given.
async fn load(
    reads: &mut impl Reads,
    fingerprints: &[String],
) -> Result<Vec<SmimeCert>, StoreError> {
    let mut certs = Vec::with_capacity(fingerprints.len());
    for text in fingerprints {
        let fingerprint = codec::cert_fingerprint_from(text).map_err(unreadable(WHAT))?;
        certs.extend(get(reads, fingerprint).await?);
    }
    Ok(certs)
}

fn cert_of(
    row: &SqliteRow,
    emails: Vec<String>,
    chain: Vec<Vec<u8>>,
) -> Result<SmimeCert, StoreError> {
    let instant = |column: &str| -> Result<_, StoreError> {
        codec::instant_from(row.try_get(column)?).map_err(unreadable(WHAT))
    };
    Ok(SmimeCert {
        fingerprint: codec::cert_fingerprint_from(&row.try_get::<String, _>("fingerprint")?)
            .map_err(unreadable(WHAT))?,
        subject: row.try_get("subject")?,
        issuer: row.try_get("issuer")?,
        serial: row.try_get("serial")?,
        emails,
        not_before: instant("not_before")?,
        not_after: instant("not_after")?,
        der: row.try_get("der")?,
        chain,
        source: CertSource::from_word(&row.try_get::<String, _>("source")?)
            .map_err(unreadable("certificate source"))?,
        first_seen: instant("first_seen")?,
        last_seen: instant("last_seen")?,
        trust: KeyTrust::from_word(&row.try_get::<String, _>("trust")?)
            .map_err(unreadable("key trust"))?,
        secret: SecretHeld::from_word(&row.try_get::<String, _>("secret")?)
            .map_err(unreadable("key secret"))?,
    })
}
