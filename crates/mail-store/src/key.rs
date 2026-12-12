//! Keys: OpenPGP public keys, the Autocrypt state of the people who send them, and S/MIME
//! certificates. The tables are `pgp_key` with its address, id and user-id children,
//! `autocrypt_peer`, and `smime_cert` with its address and chain children.
//!
//! An address or a key id is found through an index on its child table. A list the child tables
//! keep (a key's addresses, its ids) comes back in the order it was written in: a row is
//! rewritten whole, so insertion order is list order.

pub mod autocrypt;
pub mod pgp;
pub mod smime;

use mail_domain::{PgpKey, SmimeCert, Taught};
use mail_logic::keys;

use crate::{Reads, StoreError, Write};

#[cfg(test)]
mod tests;

/// What the owner carries across before the old store goes: the rows of the keys whose secret
/// half the keyring holds, and every certificate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Export {
    pub secret_keys: Vec<PgpKey>,
    pub certs: Vec<SmimeCert>,
}

/// The keys held with a secret half, and every certificate, each by fingerprint.
pub async fn export(reads: &mut impl Reads) -> Result<Export, StoreError> {
    Ok(Export {
        secret_keys: pgp::with_secret(reads).await?,
        certs: smime::list(reads).await?,
    })
}

/// Keeps what an arriving message taught about a key, in the caller's transaction, under the
/// rules of [`mail_logic::keys`]: the key is read and written, then the peer. Whether that
/// changed the keys or certificates held.
pub async fn learn(write: &mut Write, taught: &Taught) -> Result<bool, StoreError> {
    match taught {
        Taught::Autocrypt { sighting, key } => {
            let before = autocrypt::get(write, &sighting.address).await?;
            let lesson = keys::autocrypt(before.as_ref(), sighting, key.as_ref());
            let mut changed = false;
            if let Some(key) = lesson.key {
                let was = pgp::get(write, key.fingerprint).await?;
                let now = pgp::put(write, key).await?;
                changed = keys::key_changed(was.as_ref(), &now);
            }
            if let Some(peer) = lesson.peer {
                autocrypt::put(write, &peer).await?;
            }
            Ok(changed)
        }
        Taught::Signer(cert) => {
            let was = smime::get(write, cert.fingerprint).await?;
            let now = smime::put(write, cert.clone()).await?;
            Ok(keys::cert_changed(was.as_ref(), &now))
        }
    }
}

/// The addresses as the child table keeps them: trimmed, lower-cased, each once, in order.
fn lowered(addresses: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(addresses.len());
    for address in addresses {
        let address = crate::codec::address_key(address);
        if !out.contains(&address) {
            out.push(address);
        }
    }
    out
}

/// One text column of the rows `sql` selects for `bind`.
async fn texts(
    reads: &mut impl Reads,
    sql: &'static str,
    bind: &str,
) -> Result<Vec<String>, StoreError> {
    Ok(sqlx::query_scalar(sql)
        .bind(bind)
        .fetch_all(reads.connection())
        .await?)
}

/// One blob column of the rows `sql` selects for `bind`.
async fn blobs(
    reads: &mut impl Reads,
    sql: &'static str,
    bind: &str,
) -> Result<Vec<Vec<u8>>, StoreError> {
    Ok(sqlx::query_scalar(sql)
        .bind(bind)
        .fetch_all(reads.connection())
        .await?)
}

/// The child rows read for the key `fingerprint`, taken out of `by_key`. A key with no rows of a
/// kind is in no entry: that is an empty list, not a missing one.
fn rows_of<T>(by_key: &mut std::collections::HashMap<String, Vec<T>>, fingerprint: &str) -> Vec<T> {
    // No entry is no rows (see above).
    by_key.remove(fingerprint).unwrap_or_default()
}
