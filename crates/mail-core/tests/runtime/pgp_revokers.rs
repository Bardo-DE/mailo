//! A key revoked by its designated revoker (RFC 4880 section 5.2.3.15): the revocation is only
//! known once the revoker's key checks it, and the message names the signer, not the revoker.
//!
//! The fixtures were made with email-crypto's own test keys: Ann's key names Rex as its revoker
//! and carries Rex's hard revocation (key compromised); the message was signed by Ann before it.

use crate::fixture::store;
use email_crypto::openpgp::Fingerprint;
use jiff::Timestamp;
use mail_core::pgp;
use mail_domain::*;

const REVOKED: &[u8] = include_bytes!("../fixtures/designated-revoker/revoked-by-revoker.pgp");
const REVOKER: &[u8] = include_bytes!("../fixtures/designated-revoker/revoker.pgp");
const SIGNED: &[u8] = include_bytes!("../fixtures/designated-revoker/signed-before.eml");

/// Twenty hours after the keys were made, when the revocation (hour 10) has been made.
fn now() -> Timestamp {
    Timestamp::from_second(1_790_072_000).unwrap()
}

async fn verdict(held: &[&[u8]]) -> Verification {
    let (_dir, store) = store().await;
    let secrets = mail_core::secrets::Vault::in_memory();
    for key in held {
        pgp::keys::import(&store, &secrets, key, now())
            .await
            .unwrap();
    }
    let ask: &dyn Fn(Fingerprint) -> Option<String> = &|_| None;
    pgp::open_bytes(&store, &secrets, SIGNED, ask, now())
        .await
        .unwrap()
        .expect("a signed message")
        .verification
}

#[tokio::test]
async fn without_the_revokers_key_the_revocation_cannot_be_checked_and_is_said() {
    let found = verdict(&[REVOKED]).await;
    assert!(
        matches!(found, Verification::RevocationUnverified { .. }),
        "{found:?}"
    );
}

#[tokio::test]
async fn with_the_revokers_key_held_the_revocation_counts() {
    // The message does not name Rex: the reader finds his key among those held.
    let found = verdict(&[REVOKED, REVOKER]).await;
    assert!(
        matches!(
            found,
            Verification::Invalid {
                problem: SignatureProblem::KeyRevoked,
                ..
            }
        ),
        "{found:?}"
    );
}
