//! What is known of each correspondent's Autocrypt key: the table `autocrypt_peer`, which points
//! at the keys of `pgp_key` by fingerprint.

use email_crypto::openpgp::autocrypt::PreferEncrypt;
use mail_domain::AutocryptPeer;
use sqlx::Row;
use sqlx::sqlite::SqliteRow;

use crate::codec::{self, Word, unreadable};
use crate::transaction::sealed::Sealed;
use crate::{Areas, Reads, StoreError, Write};

const GET: &str = include_str!("../../sql/key/autocrypt_get.sql");
const PUT: &str = include_str!("../../sql/key/autocrypt_put.sql");

const WHAT: &str = "autocrypt peer";

/// The state kept for `address`, compared without regard to case.
pub async fn get(
    reads: &mut impl Reads,
    address: &str,
) -> Result<Option<AutocryptPeer>, StoreError> {
    let row = sqlx::query(GET)
        .bind(codec::address_key(address))
        .fetch_optional(reads.connection())
        .await?;
    row.as_ref().map(peer_of).transpose()
}

/// Replaces the state kept for the peer's address. A key the store does not hold is not
/// pointed at: the peer is kept with none, and a key put later is not linked to it.
pub async fn put(write: &mut Write, peer: &AutocryptPeer) -> Result<(), StoreError> {
    sqlx::query(PUT)
        .bind(codec::address_key(&peer.address))
        .bind(peer.last_seen.map(codec::millis))
        .bind(peer.autocrypt_timestamp.map(codec::millis))
        .bind(peer.key.map(codec::pgp_fingerprint_text))
        .bind(peer.prefer_encrypt.word())
        .bind(peer.gossip_timestamp.map(codec::millis))
        .bind(peer.gossip_key.map(codec::pgp_fingerprint_text))
        .execute(write.connection())
        .await?;
    write.touch(Areas::KEYS);
    Ok(())
}

fn peer_of(row: &SqliteRow) -> Result<AutocryptPeer, StoreError> {
    let instant = |column: &str| -> Result<_, StoreError> {
        codec::instant_opt(row.try_get(column)?).map_err(unreadable(WHAT))
    };
    let key = |column: &str| -> Result<_, StoreError> {
        row.try_get::<Option<String>, _>(column)?
            .map(|text| codec::pgp_fingerprint_from(&text))
            .transpose()
            .map_err(unreadable(WHAT))
    };
    Ok(AutocryptPeer {
        address: row.try_get("address")?,
        last_seen: instant("last_seen")?,
        autocrypt_timestamp: instant("autocrypt_timestamp")?,
        key: key("key")?,
        prefer_encrypt: PreferEncrypt::from_word(&row.try_get::<String, _>("prefer_encrypt")?)
            .map_err(unreadable("prefer-encrypt"))?,
        gossip_timestamp: instant("gossip_timestamp")?,
        gossip_key: key("gossip_key")?,
    })
}
