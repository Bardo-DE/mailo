use email_crypto::openpgp::autocrypt::PreferEncrypt;
use email_crypto::openpgp::{Fingerprint, KeyId};
use mail_domain::{
    AutocryptPeer, CertSource, KeySource, KeyTrust, PgpKey, SecretHeld, Sighting, SmimeCert, Taught,
};

use super::*;
use crate::codec::Word;
use crate::fixture::{at, committed, open};
use crate::{Areas, Store};

fn fp(byte: u8) -> Fingerprint {
    Fingerprint::V4([byte; 20])
}

fn cfp(byte: u8) -> email_crypto::smime::Fingerprint {
    email_crypto::smime::Fingerprint::from([byte; 32])
}

fn key(byte: u8, email: &str, source: KeySource, seen: i64) -> PgpKey {
    PgpKey {
        fingerprint: fp(byte),
        key_ids: vec![fp(byte).key_id(), KeyId::from([byte ^ 0xFF; 8])],
        user_ids: vec![
            format!("Someone <{email}>"),
            format!("Second <{byte}@x.test>"),
        ],
        emails: vec![email.to_ascii_lowercase()],
        key: vec![0x98, byte, byte],
        source,
        first_seen: at(seen),
        last_seen: at(seen),
        trust: KeyTrust::Unverified,
        secret: SecretHeld::Absent,
        created: Some(at(seen - 1_000)),
        expires: (byte % 2 == 1).then(|| at(90_000)),
    }
}

fn cert(byte: u8, email: &str, source: CertSource, seen: i64, expires: i64) -> SmimeCert {
    SmimeCert {
        fingerprint: cfp(byte),
        subject: format!("CN=Someone {byte}"),
        issuer: "CN=Issuer".to_owned(),
        serial: format!("{byte:02X}"),
        emails: vec![email.to_ascii_lowercase()],
        not_before: at(0),
        not_after: at(expires),
        der: vec![0x30, byte],
        chain: vec![vec![0x30, 0xA0, byte], vec![0x30, 0xB0, byte]],
        source,
        first_seen: at(seen),
        last_seen: at(seen),
        trust: KeyTrust::Unverified,
        secret: SecretHeld::Absent,
    }
}

async fn put_keys(store: &Store, keys: &[PgpKey]) {
    committed!(store, w => for key in keys {
        pgp::put(&mut w, key.clone()).await.unwrap();
    });
}

async fn plan(store: &Store, sql: &'static str) -> String {
    use crate::transaction::sealed::Sealed;
    let mut read = store.read().await.unwrap();
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!("EXPLAIN QUERY PLAN {sql}")))
        .bind("x")
        .fetch_all(read.connection())
        .await
        .unwrap();
    rows.iter()
        .map(|row| sqlx::Row::get::<String, _>(row, "detail"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[tokio::test]
async fn a_key_round_trips_and_is_found_by_address_and_by_any_of_its_ids() {
    let (_dir, store) = open().await;
    let kept = key(1, "Peer@Example.TEST", KeySource::Imported, 0);
    let ((), topics) = committed!(store, w => {
        let stored = pgp::put(&mut w, kept.clone()).await.unwrap();
        assert_eq!(stored.emails, vec!["peer@example.test"], "addresses are kept lower-cased");
    });
    assert!(topics.areas.contains(Areas::KEYS));
    let kept = PgpKey {
        emails: vec!["peer@example.test".to_owned()],
        ..kept
    };

    let mut read = store.read().await.unwrap();
    assert_eq!(
        pgp::get(&mut read, fp(1)).await.unwrap(),
        Some(kept.clone())
    );
    assert_eq!(pgp::list(&mut read).await.unwrap(), vec![kept.clone()]);
    assert_eq!(
        pgp::for_address(&mut read, " PEER@example.test ")
            .await
            .unwrap(),
        vec![kept.clone()]
    );
    assert!(
        pgp::for_address(&mut read, "xpeer@example.test")
            .await
            .unwrap()
            .is_empty(),
        "an address that only contains the key's is someone else"
    );
    for id in &kept.key_ids {
        assert_eq!(
            pgp::for_key_id(&mut read, *id).await.unwrap(),
            vec![kept.clone()]
        );
    }
    assert!(
        pgp::for_key_id(&mut read, KeyId::from([9; 8]))
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(pgp::get(&mut read, fp(2)).await.unwrap(), None);
}

#[tokio::test]
async fn keeping_a_key_again_merges_it_with_what_is_held() {
    let (_dir, store) = open().await;
    let mine = PgpKey {
        secret: SecretHeld::Held,
        ..key(1, "me@example.test", KeySource::Generated, 0)
    };
    put_keys(&store, std::slice::from_ref(&mine)).await;
    committed!(store, w => pgp::set_trust(&mut w, fp(1), KeyTrust::Verified).await.unwrap());

    // The same key seen again in someone's gossip, later, with another address on it.
    let again = PgpKey {
        key: vec![0x98, 0xEE],
        ..key(1, "alias@example.test", KeySource::Gossip, 50)
    };
    let (merged, _) = committed!(store, w => pgp::put(&mut w, again).await.unwrap());
    assert_eq!(
        merged.key, mine.key,
        "a gossiped copy never replaces the owner's"
    );
    assert_eq!(merged.source, KeySource::Generated);
    assert_eq!(merged.first_seen, at(0));
    assert_eq!(merged.last_seen, at(50));
    assert_eq!(merged.trust, KeyTrust::Verified);
    assert_eq!(merged.secret, SecretHeld::Held);
    assert_eq!(merged.emails, vec!["me@example.test", "alias@example.test"]);
    let mut read = store.read().await.unwrap();
    assert_eq!(pgp::get(&mut read, fp(1)).await.unwrap(), Some(merged));
    assert_eq!(
        pgp::for_address(&mut read, "alias@example.test")
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn keeping_a_key_that_is_held_byte_for_byte_writes_and_says_nothing() {
    let (_dir, store) = open().await;
    let kept = key(1, "a@example.test", KeySource::Wkd, 5);
    put_keys(&store, std::slice::from_ref(&kept)).await;
    let (_, topics) = committed!(store, w => pgp::put(&mut w, kept).await.unwrap());
    assert!(topics.is_empty(), "{topics:?}");
}

#[tokio::test]
async fn an_addresss_keys_come_verified_first_then_by_source_then_newest() {
    let (_dir, store) = open().await;
    let address = "peer@example.test";
    put_keys(
        &store,
        &[
            key(1, address, KeySource::Gossip, 90),
            key(2, address, KeySource::Autocrypt, 10),
            key(3, address, KeySource::Autocrypt, 20),
            key(4, address, KeySource::Gossip, 0),
        ],
    )
    .await;
    committed!(store, w => pgp::set_trust(&mut w, fp(4), KeyTrust::Verified).await.unwrap());
    let mut read = store.read().await.unwrap();
    let order: Vec<_> = pgp::for_address(&mut read, address)
        .await
        .unwrap()
        .into_iter()
        .map(|key| key.fingerprint)
        .collect();
    assert_eq!(order, vec![fp(4), fp(3), fp(2), fp(1)]);
}

#[tokio::test]
async fn trust_on_a_missing_key_is_not_found_and_remove_says_whether_there_was_one() {
    let (_dir, store) = open().await;
    let mut write = store.write().await.unwrap();
    let missing = pgp::set_trust(&mut write, fp(7), KeyTrust::Verified).await;
    assert!(
        matches!(missing, Err(StoreError::NotFound { .. })),
        "{missing:?}"
    );
    drop(write);

    put_keys(&store, &[key(7, "a@example.test", KeySource::Wkd, 0)]).await;
    let (gone, topics) = committed!(store, w => pgp::remove(&mut w, fp(7)).await.unwrap());
    assert!(gone);
    assert!(topics.areas.contains(Areas::KEYS));
    let (again, topics) = committed!(store, w => pgp::remove(&mut w, fp(7)).await.unwrap());
    assert!(!again);
    assert!(topics.is_empty());
    let mut read = store.read().await.unwrap();
    assert!(pgp::list(&mut read).await.unwrap().is_empty());
    assert!(
        pgp::for_address(&mut read, "a@example.test")
            .await
            .unwrap()
            .is_empty(),
        "a key's addresses go with it"
    );
}

#[tokio::test]
async fn the_secret_keys_and_the_certificates_are_exported() {
    let (_dir, store) = open().await;
    let mine = PgpKey {
        secret: SecretHeld::Held,
        ..key(1, "me@example.test", KeySource::Generated, 0)
    };
    put_keys(
        &store,
        &[key(2, "you@example.test", KeySource::Wkd, 0), mine.clone()],
    )
    .await;
    let own = SmimeCert {
        secret: SecretHeld::Held,
        ..cert(5, "me@example.test", CertSource::Identity, 0, 10)
    };
    let theirs = cert(6, "you@example.test", CertSource::Received, 0, 10);
    committed!(store, w => {
        smime::put(&mut w, theirs.clone()).await.unwrap();
        smime::put(&mut w, own.clone()).await.unwrap();
    });
    let mut read = store.read().await.unwrap();
    let export = export(&mut read).await.unwrap();
    assert_eq!(export.secret_keys, vec![mine]);
    assert_eq!(export.certs, vec![own.clone(), theirs]);
    assert_eq!(smime::with_secret(&mut read).await.unwrap(), vec![own]);
}

#[tokio::test]
async fn an_autocrypt_peer_round_trips_by_address_in_any_case_and_is_replaced_not_merged() {
    let (_dir, store) = open().await;
    put_keys(
        &store,
        &[
            key(3, "peer@example.test", KeySource::Autocrypt, 1),
            key(4, "peer@example.test", KeySource::Autocrypt, 2),
            key(8, "peer@example.test", KeySource::Gossip, 3),
            key(9, "other@example.test", KeySource::Gossip, 3),
        ],
    )
    .await;
    let peer = AutocryptPeer {
        address: "peer@example.test".to_owned(),
        last_seen: Some(at(5)),
        autocrypt_timestamp: Some(at(4)),
        key: Some(fp(3)),
        prefer_encrypt: PreferEncrypt::Mutual,
        gossip_timestamp: Some(at(6)),
        gossip_key: Some(fp(8)),
    };
    let gossip_only = AutocryptPeer {
        address: "other@example.test".to_owned(),
        last_seen: None,
        autocrypt_timestamp: None,
        key: None,
        prefer_encrypt: PreferEncrypt::NoPreference,
        gossip_timestamp: Some(at(1)),
        gossip_key: Some(fp(9)),
    };
    let replaced = AutocryptPeer {
        key: Some(fp(4)),
        ..peer.clone()
    };
    let mut read = store.read().await.unwrap();
    assert_eq!(
        autocrypt::get(&mut read, "peer@example.test")
            .await
            .unwrap(),
        None
    );
    drop(read);
    let (_, topics) = committed!(store, w => {
        autocrypt::put(&mut w, &peer).await.unwrap();
        autocrypt::put(&mut w, &gossip_only).await.unwrap();
    });
    assert!(topics.areas.contains(Areas::KEYS));
    let mut read = store.read().await.unwrap();
    assert_eq!(
        autocrypt::get(&mut read, "Peer@Example.TEST")
            .await
            .unwrap(),
        Some(peer)
    );
    assert_eq!(
        autocrypt::get(&mut read, "other@example.test")
            .await
            .unwrap(),
        Some(gossip_only)
    );
    drop(read);
    committed!(store, w => autocrypt::put(&mut w, &replaced).await.unwrap());
    let mut read = store.read().await.unwrap();
    assert_eq!(
        autocrypt::get(&mut read, "peer@example.test")
            .await
            .unwrap(),
        Some(replaced)
    );
}

#[tokio::test]
async fn a_peer_does_not_point_at_a_key_that_is_not_held_and_forgets_one_that_goes() {
    let (_dir, store) = open().await;
    let peer = AutocryptPeer {
        address: "peer@example.test".to_owned(),
        last_seen: Some(at(5)),
        autocrypt_timestamp: Some(at(4)),
        key: Some(fp(3)),
        prefer_encrypt: PreferEncrypt::NoPreference,
        gossip_timestamp: None,
        gossip_key: None,
    };
    committed!(store, w => autocrypt::put(&mut w, &peer).await.unwrap());
    let mut read = store.read().await.unwrap();
    let got = autocrypt::get(&mut read, "peer@example.test")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got.key, None);
    drop(read);

    put_keys(
        &store,
        &[key(3, "peer@example.test", KeySource::Autocrypt, 1)],
    )
    .await;
    committed!(store, w => autocrypt::put(&mut w, &peer).await.unwrap());
    committed!(store, w => pgp::remove(&mut w, fp(3)).await.unwrap());
    let mut read = store.read().await.unwrap();
    let got = autocrypt::get(&mut read, "peer@example.test")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        got.key, None,
        "removing a key leaves the peer, pointing at none"
    );
    assert_eq!(got.autocrypt_timestamp, Some(at(4)));
}

#[tokio::test]
async fn a_certificate_round_trips_with_its_chain_and_is_found_by_its_address_whole() {
    let (_dir, store) = open().await;
    let kept = cert(1, "Peer@Example.TEST", CertSource::Imported, 0, 100);
    let (stored, topics) = committed!(store, w => smime::put(&mut w, kept.clone()).await.unwrap());
    assert!(topics.areas.contains(Areas::KEYS));
    assert_eq!(stored.emails, vec!["peer@example.test"]);
    let mut read = store.read().await.unwrap();
    assert_eq!(
        smime::get(&mut read, cfp(1)).await.unwrap(),
        Some(stored.clone())
    );
    assert_eq!(smime::list(&mut read).await.unwrap(), vec![stored.clone()]);
    assert_eq!(
        smime::for_address(&mut read, "PEER@example.test")
            .await
            .unwrap(),
        vec![stored.clone()]
    );
    assert_eq!(stored.chain, kept.chain, "the chain keeps its order");
    assert!(
        smime::for_address(&mut read, "xpeer@example.test")
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(smime::get(&mut read, cfp(2)).await.unwrap(), None);
}

#[tokio::test]
async fn keeping_a_certificate_again_merges_it_with_what_is_held() {
    let (_dir, store) = open().await;
    let mine = SmimeCert {
        secret: SecretHeld::Held,
        ..cert(1, "me@example.test", CertSource::Identity, 0, 100)
    };
    committed!(store, w => {
        smime::put(&mut w, mine.clone()).await.unwrap();
        smime::set_trust(&mut w, cfp(1), KeyTrust::Verified).await.unwrap();
    });
    let again = SmimeCert {
        chain: vec![vec![0x30, 0xC0]],
        ..cert(1, "alias@example.test", CertSource::Received, 50, 100)
    };
    let (merged, _) = committed!(store, w => smime::put(&mut w, again).await.unwrap());
    assert_eq!(merged.source, CertSource::Identity);
    assert_eq!(merged.first_seen, at(0));
    assert_eq!(merged.last_seen, at(50));
    assert_eq!(merged.trust, KeyTrust::Verified);
    assert_eq!(merged.secret, SecretHeld::Held);
    assert_eq!(merged.emails, vec!["me@example.test", "alias@example.test"]);
    assert_eq!(merged.chain.len(), 3);
    let mut read = store.read().await.unwrap();
    assert_eq!(smime::get(&mut read, cfp(1)).await.unwrap(), Some(merged));
}

#[tokio::test]
async fn an_addresss_certificates_come_trusted_first_then_by_source_then_longest_valid() {
    let (_dir, store) = open().await;
    let address = "peer@example.test";
    committed!(store, w => for c in [
        cert(1, address, CertSource::Received, 90, 999),
        cert(2, address, CertSource::Imported, 10, 50),
        cert(3, address, CertSource::Imported, 20, 80),
        cert(4, address, CertSource::Received, 0, 10),
    ] {
        smime::put(&mut w, c).await.unwrap();
    });
    committed!(store, w => smime::set_trust(&mut w, cfp(4), KeyTrust::Verified).await.unwrap());
    let mut read = store.read().await.unwrap();
    let order: Vec<_> = smime::for_address(&mut read, address)
        .await
        .unwrap()
        .into_iter()
        .map(|c| c.fingerprint)
        .collect();
    assert_eq!(order, vec![cfp(4), cfp(3), cfp(2), cfp(1)]);
}

#[tokio::test]
async fn trust_on_a_missing_certificate_is_not_found_and_remove_says_whether_there_was_one() {
    let (_dir, store) = open().await;
    let mut write = store.write().await.unwrap();
    let missing = smime::set_trust(&mut write, cfp(7), KeyTrust::Verified).await;
    assert!(
        matches!(missing, Err(StoreError::NotFound { .. })),
        "{missing:?}"
    );
    drop(write);
    committed!(store, w => smime::put(&mut w, cert(7, "a@example.test", CertSource::Received, 0, 1)).await.unwrap());
    let (gone, _) = committed!(store, w => smime::remove(&mut w, cfp(7)).await.unwrap());
    let (again, _) = committed!(store, w => smime::remove(&mut w, cfp(7)).await.unwrap());
    assert!(gone && !again);
    let mut read = store.read().await.unwrap();
    assert!(smime::list(&mut read).await.unwrap().is_empty());
    assert!(
        smime::for_address(&mut read, "a@example.test")
            .await
            .unwrap()
            .is_empty()
    );
}

fn sighting(byte: Option<u8>, day: i64) -> Taught {
    Taught::Autocrypt {
        sighting: Sighting {
            address: "peer@example.test".to_owned(),
            at: at(day),
            header: byte.map(|b| (fp(b), PreferEncrypt::Mutual)),
        },
        key: byte.map(|b| key(b, "peer@example.test", KeySource::Autocrypt, day)),
    }
}

#[tokio::test]
async fn key_lessons_are_kept_by_the_rules_and_say_whether_the_keys_changed() {
    let (_dir, store) = open().await;
    // A newer header, then an older one the rules refuse, then a message with none.
    let lessons = [
        sighting(Some(1), 10),
        sighting(Some(2), 5),
        sighting(None, 12),
    ];
    let (changed, topics) = committed!(store, w => {
        let mut changed = Vec::new();
        for lesson in &lessons {
            changed.push(learn(&mut w, lesson).await.unwrap());
        }
        changed
    });
    assert_eq!(changed, vec![true, false, false]);
    assert!(topics.areas.contains(Areas::KEYS));

    let (again, _) = committed!(store, w => {
        let mut changed = false;
        for lesson in &lessons {
            changed |= learn(&mut w, lesson).await.unwrap();
        }
        changed
    });
    assert!(
        !again,
        "the same lessons again change nothing about the keys"
    );

    let mut read = store.read().await.unwrap();
    assert!(pgp::get(&mut read, fp(1)).await.unwrap().is_some());
    assert_eq!(
        pgp::get(&mut read, fp(2)).await.unwrap(),
        None,
        "the older header is not kept"
    );
    let peer = autocrypt::get(&mut read, "peer@example.test")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(peer.key, Some(fp(1)));
    assert_eq!(peer.last_seen, Some(at(12)));
}

#[tokio::test]
async fn a_stranger_who_sent_no_header_leaves_no_state() {
    let (_dir, store) = open().await;
    let (changed, topics) =
        committed!(store, w => learn(&mut w, &sighting(None, 3)).await.unwrap());
    assert!(!changed);
    assert!(topics.is_empty());
    let mut read = store.read().await.unwrap();
    assert_eq!(
        autocrypt::get(&mut read, "peer@example.test")
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn a_signing_certificate_is_kept_and_the_same_one_again_changes_nothing() {
    let (_dir, store) = open().await;
    let signer = Taught::Signer(cert(1, "peer@example.test", CertSource::Received, 5, 100));
    let (first, _) = committed!(store, w => learn(&mut w, &signer).await.unwrap());
    let (again, _) = committed!(store, w => learn(&mut w, &signer).await.unwrap());
    assert!(first);
    assert!(!again);
    let mut read = store.read().await.unwrap();
    assert_eq!(
        smime::for_address(&mut read, "peer@example.test")
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn a_lookup_by_address_or_id_is_an_index_lookup() {
    let (_dir, store) = open().await;
    for (name, sql, index) in [
        (
            "pgp by address",
            include_str!("../../sql/key/pgp_by_email.sql"),
            "pgp_key_email_by_email",
        ),
        (
            "pgp by id",
            include_str!("../../sql/key/pgp_by_id.sql"),
            "pgp_key_id_by_id",
        ),
        (
            "smime by address",
            include_str!("../../sql/key/smime_by_email.sql"),
            "smime_cert_email_by_email",
        ),
    ] {
        let plan = plan(&store, sql).await;
        assert!(plan.contains(index), "{name}: {plan}");
        assert!(!plan.contains("SCAN"), "{name}: {plan}");
    }
}

#[test]
fn every_key_word_is_one_of_the_schemas() {
    fn round_trips<T: Word + std::fmt::Debug>(all: &[T]) {
        let schema = include_str!("../../migrations/0001_baseline.sql");
        for value in all {
            assert_eq!(T::from_word(value.word()), Ok(*value));
            assert!(schema.contains(&format!("'{}'", value.word())), "{value:?}");
        }
        assert!(T::from_word("no such word").is_err());
    }
    round_trips(&[
        KeySource::Generated,
        KeySource::Imported,
        KeySource::Wkd,
        KeySource::Autocrypt,
        KeySource::Gossip,
    ]);
    round_trips(&[
        CertSource::Identity,
        CertSource::Imported,
        CertSource::Received,
    ]);
    round_trips(&[KeyTrust::Unverified, KeyTrust::Verified]);
    round_trips(&[SecretHeld::Absent, SecretHeld::Held]);
    round_trips(&[PreferEncrypt::NoPreference, PreferEncrypt::Mutual]);
}
