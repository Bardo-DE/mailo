//! Keys learnt from arriving mail, and secret keys in and out of the keyring.
//!
//! Autocrypt headers are read as mail is assembled, from the header alone: a sync never
//! decrypts. The keyring here is [`mail_auth::Vault`], never the user's.

use crate::fixture::{acct_account, store};
use email_crypto::openpgp::autocrypt::{Header, PreferEncrypt};
use email_crypto::openpgp::{self, SecretKey};
use jiff::Timestamp;
use mail_core::Store;
use mail_core::fixtures::{in_read, in_write};
use mail_core::runtime::crypto::to_domain;
use mail_core::runtime::{Arrival, assemble, pgp};
use mail_domain::id::new_account_id;
use mail_domain::*;
use rand::SeedableRng;

/// The keys held for `address`.
async fn keys_for(store: &Store, address: &str) -> Vec<PgpKey> {
    in_read!(store, |read| mail_store::key::pgp::for_address(
        &mut read, address
    )
    .await
    .unwrap())
}

/// The Autocrypt state kept for `address`.
async fn autocrypt_peer(store: &Store, address: &str) -> Option<AutocryptPeer> {
    in_read!(store, |read| mail_store::key::autocrypt::get(
        &mut read, address
    )
    .await
    .unwrap())
}

/// Every key held.
async fn all_keys(store: &Store) -> Vec<PgpKey> {
    in_read!(store, |read| mail_store::key::pgp::list(&mut read)
        .await
        .unwrap())
}

/// The key with `fingerprint`, if one is held.
async fn held(store: &Store, fingerprint: openpgp::Fingerprint) -> Option<PgpKey> {
    in_read!(store, |read| mail_store::key::pgp::get(
        &mut read,
        fingerprint
    )
    .await
    .unwrap())
}

fn day(n: i8) -> Timestamp {
    jiff::civil::date(2026, 9, n)
        .at(12, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp()
}

fn key_for(address: &str, seed: u64) -> SecretKey {
    openpgp::generate(
        &format!("Peer <{address}>"),
        day(1).into(),
        &mut rand::rngs::StdRng::seed_from_u64(seed),
    )
    .unwrap()
}

/// A message from `from`, dated `date`, with an Autocrypt header for `key` when there is one.
fn message(from: &str, date: Timestamp, key: Option<&SecretKey>, id: &str) -> Vec<u8> {
    let raw = format!(
        "From: {from}\r\nTo: me@example.test\r\nSubject: hi\r\nMessage-ID: <{id}@example.test>\r\n\
         Date: {}\r\nContent-Type: text/plain\r\n\r\nhello\r\n",
        jiff::fmt::rfc2822::to_string(&date.to_zoned(jiff::tz::TimeZone::UTC)).unwrap()
    )
    .into_bytes();
    match key {
        Some(key) => [
            Header::new(from, PreferEncrypt::Mutual, key.public())
                .to_field()
                .unwrap(),
            raw,
        ]
        .concat(),
        None => raw,
    }
}

async fn arrive(store: &Store, role: MailboxRole, raw: Vec<u8>, uidl: &str, now: Timestamp) {
    let assembly = assemble(
        store,
        acct_account(),
        MailboxRef {
            account: acct_account(),
            path: "INBOX".to_owned(),
        },
        role,
        None,
        vec![Arrival {
            remote: RemoteRef::Pop {
                uidl: uidl.to_owned(),
            },
            raw,
        }],
        now,
    )
    .await
    .unwrap();
    assert_eq!(
        assembly.ingest.messages.len(),
        1,
        "the message itself still arrives"
    );
    // What it taught is kept in the transaction the message is written in.
    assembly.write(store, &acct_account(), now).await.unwrap();
}

#[tokio::test]
async fn an_autocrypt_header_on_arriving_mail_keeps_the_senders_key() {
    let (_dir, store) = store().await;
    let peer = key_for("peer@example.test", 1);
    assert!(keys_for(&store, "peer@example.test").await.is_empty());

    arrive(
        &store,
        MailboxRole::Inbox,
        message("peer@example.test", day(5), Some(&peer), "a"),
        "a",
        day(5),
    )
    .await;

    let keys = keys_for(&store, "peer@example.test").await;
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0].fingerprint, peer.fingerprint());
    assert_eq!(keys[0].source, KeySource::Autocrypt);
    assert_eq!(keys[0].trust, KeyTrust::Unverified);
    let state = autocrypt_peer(&store, "peer@example.test").await.unwrap();
    assert_eq!(state.key, Some(peer.fingerprint()));
    assert_eq!(state.autocrypt_timestamp, Some(day(5)));
    assert_eq!(state.prefer_encrypt, PreferEncrypt::Mutual);
}

#[tokio::test]
async fn the_peer_state_follows_the_specs_order_rules_through_a_sync() {
    let (_dir, store) = store().await;
    let (first, second) = (
        key_for("peer@example.test", 2),
        key_for("peer@example.test", 3),
    );
    arrive(
        &store,
        MailboxRole::Inbox,
        message("peer@example.test", day(5), Some(&first), "a"),
        "a",
        day(5),
    )
    .await;

    // Delivered late: dated before the header already recorded, so it changes nothing.
    arrive(
        &store,
        MailboxRole::Inbox,
        message("peer@example.test", day(4), Some(&second), "b"),
        "b",
        day(6),
    )
    .await;
    let state = autocrypt_peer(&store, "peer@example.test").await.unwrap();
    assert_eq!(state.key, Some(first.fingerprint()));
    assert!(
        held(&store, second.fingerprint()).await.is_none(),
        "the stale key is not kept"
    );

    // A later message without a header moves last_seen and leaves the key.
    arrive(
        &store,
        MailboxRole::Inbox,
        message("peer@example.test", day(8), None, "c"),
        "c",
        day(8),
    )
    .await;
    let state = autocrypt_peer(&store, "peer@example.test").await.unwrap();
    assert_eq!(state.last_seen, Some(day(8)));
    assert_eq!(state.key, Some(first.fingerprint()));

    // A newer header replaces the key.
    arrive(
        &store,
        MailboxRole::Inbox,
        message("peer@example.test", day(9), Some(&second), "d"),
        "d",
        day(9),
    )
    .await;
    let state = autocrypt_peer(&store, "peer@example.test").await.unwrap();
    assert_eq!(state.key, Some(second.fingerprint()));

    // A date in the future counts as the moment it arrived.
    let third = key_for("peer@example.test", 4);
    arrive(
        &store,
        MailboxRole::Inbox,
        message("peer@example.test", day(30), Some(&third), "e"),
        "e",
        day(10),
    )
    .await;
    let state = autocrypt_peer(&store, "peer@example.test").await.unwrap();
    assert_eq!(state.autocrypt_timestamp, Some(day(10)));
}

#[tokio::test]
async fn our_own_sent_copies_teach_nothing_and_strangers_leave_no_state() {
    let (_dir, store) = store().await;
    let mine = key_for("me@example.test", 5);
    arrive(
        &store,
        MailboxRole::Sent,
        message("me@example.test", day(5), Some(&mine), "s"),
        "s",
        day(5),
    )
    .await;
    assert!(all_keys(&store).await.is_empty());
    arrive(
        &store,
        MailboxRole::Inbox,
        message("news@example.test", day(5), None, "n"),
        "n",
        day(5),
    )
    .await;
    assert_eq!(autocrypt_peer(&store, "news@example.test").await, None);
}

#[tokio::test]
async fn gossip_is_kept_only_for_the_messages_own_recipients() {
    let (_dir, store) = store().await;
    let (bea, eve) = (
        key_for("bea@example.test", 6),
        key_for("eve@example.test", 7),
    );
    let gossip = [
        Header::new(
            "bea@example.test",
            PreferEncrypt::NoPreference,
            bea.public(),
        ),
        Header::new(
            "eve@example.test",
            PreferEncrypt::NoPreference,
            eve.public(),
        ),
    ];
    pgp::learn_gossip(
        &store,
        &gossip,
        &["me@example.test".to_owned(), "Bea@Example.TEST".to_owned()],
        Some(day(5)),
        day(5),
    )
    .await
    .unwrap();
    let kept = keys_for(&store, "bea@example.test").await;
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].source, KeySource::Gossip);
    let state = autocrypt_peer(&store, "bea@example.test").await.unwrap();
    assert_eq!(state.gossip_key, Some(bea.fingerprint()));
    assert_eq!(state.key, None, "gossip is not the peer's own header");
    assert!(
        keys_for(&store, "eve@example.test").await.is_empty(),
        "not a recipient"
    );
}

#[tokio::test]
async fn a_secret_key_goes_into_the_keyring_whole_and_comes_back_out() {
    let secrets = mail_auth::Vault::in_memory();
    let mine = key_for("me@example.test", 8);
    pgp::keep_secret_key(&secrets, acct_account(), &mine)
        .await
        .unwrap();
    // A secret key has no `==` (comparing secrets is not offered); the same key is the same
    // fingerprint and the same armored text.
    let back = pgp::secret_key(&secrets, acct_account(), mine.fingerprint())
        .await
        .unwrap();
    assert_eq!(
        back.to_armored_string().unwrap(),
        mine.to_armored_string().unwrap()
    );
    // Named by the key, not the account: another account's identity with the same key finds it.
    let other = new_account_id();
    let found = pgp::secret_key(&secrets, other, mine.fingerprint())
        .await
        .unwrap();
    assert_eq!(found.public().fingerprint(), mine.public().fingerprint());
    pgp::forget_secret_key(&secrets, acct_account(), mine.fingerprint())
        .await
        .unwrap();
    assert!(
        pgp::secret_key(&secrets, acct_account(), mine.fingerprint())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn keys_kept_without_their_dates_are_dated_from_their_bytes_once() {
    let (_dir, store) = store().await;
    let key = key_for("peer@example.test", 40).public();
    let record = to_domain::pgp_key(&key, KeySource::Imported, day(3), &[]).unwrap();
    assert_eq!(
        record.created,
        Some(day(1)),
        "a new record carries the key's own date"
    );
    in_write!(store, |write| mail_store::key::pgp::put(
        &mut write,
        PgpKey {
            created: None,
            expires: None,
            ..record.clone()
        }
    )
    .await
    .unwrap());
    assert_eq!(pgp::date_keys(&store).await.unwrap(), 1);
    let dated = held(&store, record.fingerprint).await.unwrap();
    assert_eq!(
        (dated.created, dated.expires),
        (record.created, record.expires)
    );
    assert_eq!(
        pgp::date_keys(&store).await.unwrap(),
        0,
        "nothing left to do"
    );
}
