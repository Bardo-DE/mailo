//! S/MIME in the reader: every verdict said in words, the certificate problems each named in
//! amber, a changed or forged signature on the danger ground, and an encrypted message shown
//! decrypted with what it has attached.
//!
//! Against a real store, the keyring a [`mail_core::client::Vault`], and every certificate made by the
//! throwaway authority the data side's tests use.

use email_crypto::Coverage;
use email_crypto::smime::{Certificate, Fingerprint, Identity, Options};
use mail_core::client::testing::Store;
use mail_domain::*;

use super::pgp_tests::{ME, arrive, lines, reader, reader_looking, seals, shows, until};
use crate::ui::fixtures::seeded;
use crate::ui::fixtures::smime_support::{Person, identity, pki, rng, stranger_pki};
use mail_logic::protection::smime::Protected;
use mail_ui_kit::pgp::{Said, Tone, doubt, said_smime};

const BEA: &str = "bea@example.test";
pub(super) const PASSWORD: &str = "p12 password";

pub(super) fn me() -> Identity {
    identity(pki(), &Person::new("Me", &[ME], 20, 2001))
}

fn bea() -> Identity {
    identity(pki(), &Person::new("Bea", &[BEA], 21, 2002))
}

/// The user's identity as a PKCS#12 file, locked with [`PASSWORD`].
pub(super) fn identity_file() -> Vec<u8> {
    me().to_pkcs12(PASSWORD, &mut rng(1)).unwrap()
}

/// The user's identity imported, its private key in `secrets`.
pub(super) async fn with_identity(store: &Store, secrets: &mail_core::client::Vault) -> SmimeCert {
    let given = || Some(PASSWORD.to_owned());
    mail_core::client::testing::core::smime::certs::import(
        store,
        secrets,
        &identity_file(),
        &given,
        jiff::Timestamp::now(),
    )
    .await
    .unwrap()
    .remove(0)
    .cert
}

/// The test authority's root, imported and trusted, as a user of it would have it.
pub(super) async fn trust_root(store: &Store, secrets: &mail_core::client::Vault) {
    mail_core::client::testing::core::smime::certs::import(
        store,
        secrets,
        pki().root.cert.to_pem().unwrap().as_bytes(),
        &|| None,
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    mail_core::client::testing::core::smime::certs::trust(
        store,
        pki().root.cert.fingerprint(),
        KeyTrust::Verified,
    )
    .await
    .unwrap();
}

/// A message from bea saying `text`, with `map.bin` attached, unique by `word`.
fn letter(word: &str, text: &str) -> String {
    format!(
        "From: Bea <bea@example.test>\r\nTo: me@example.test\r\nSubject: {word} plans\r\n\
         Date: Thu, 24 Sep 2026 10:00:00 +0000\r\nMessage-ID: <{word}-{}@example.test>\r\n\
         MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n\
         --b\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{text}\r\n\
         --b\r\nContent-Type: application/octet-stream; name=\"map.bin\"\r\n\
         Content-Disposition: attachment; filename=\"map.bin\"\r\n\
         Content-Transfer-Encoding: base64\r\n\r\nAAECAwQFBgc=\r\n--b--\r\n",
        uuid::Uuid::new_v4()
    )
}

/// What `sealed` does to a message.
#[derive(Debug, Clone, Copy)]
enum Operation {
    Sign,
    SignAndEncrypt,
}

/// `raw` sealed by `signer`'s client as `operation`, to `to`.
fn sealed(raw: &str, operation: Operation, signer: &Identity, to: &[Certificate]) -> Vec<u8> {
    let options = Options::default().with_boundary_prefix("mailo");
    let now = std::time::SystemTime::now();
    match operation {
        Operation::Sign => {
            email_crypto::smime::sign(raw.as_bytes(), signer, now, &options, &mut rng(9))
        }
        Operation::SignAndEncrypt => email_crypto::smime::sign_and_encrypt(
            raw.as_bytes(),
            signer,
            to,
            now,
            &options,
            &mut rng(9),
        ),
    }
    .unwrap()
}

fn at(y: i16, m: i8, d: i8) -> jiff::Timestamp {
    jiff::Timestamp::try_from(crate::ui::fixtures::smime_support::at(y, m, d)).unwrap()
}

fn signer() -> SmimeCert {
    SmimeCert {
        fingerprint: Fingerprint::from([0xAB; 32]),
        subject: "CN=Bea".to_owned(),
        issuer: "CN=Example Test Mail CA,O=Example".to_owned(),
        serial: "15".to_owned(),
        emails: vec![BEA.to_owned()],
        not_before: at(2026, 1, 1),
        not_after: at(2028, 1, 1),
        der: Vec::new(),
        chain: Vec::new(),
        source: CertSource::Received,
        first_seen: at(2026, 9, 1),
        last_seen: at(2026, 9, 1),
        trust: KeyTrust::Unverified,
        secret: SecretHeld::Absent,
    }
}

fn protected(encryption: SmimeEncryption, verification: SmimeVerification) -> Protected {
    Protected {
        encryption,
        verification,
        signer: Some(signer()),
        shown: None,
        raw: None,
    }
}

fn line(tone: Tone, text: &str) -> Said {
    Said {
        tone,
        text: text.to_owned(),
    }
}

const DETAIL: &str = "Certificate of CN=Bea · bea@example.test · issued by CN=Example Test Mail \
                      CA,O=Example · valid 2026-01-01 to 2028-01-01";

#[test]
fn every_smime_verdict_is_said_in_words_and_a_changed_or_forged_one_is_unmissable() {
    let whole = Coverage::Whole;
    let bad = |why| SmimeVerification::Bad {
        why,
        coverage: whole,
    };
    let cases = [
        (
            "good",
            protected(
                SmimeEncryption::NotEncrypted,
                SmimeVerification::Good {
                    signer: signer().fingerprint,
                    coverage: whole,
                },
            ),
            vec![
                line(Tone::Plain, "Not encrypted"),
                line(
                    Tone::Good,
                    "Good S/MIME signature by bea@example.test, from a certificate you trust",
                ),
                line(Tone::Detail, DETAIL),
            ],
        ),
        (
            "altered",
            protected(
                SmimeEncryption::DecryptedAuthenticated,
                bad(BadSignature::Altered),
            ),
            vec![
                line(
                    Tone::Good,
                    "Encrypted with S/MIME, and decrypted for reading",
                ),
                line(Tone::Bad, "Bad S/MIME signature: changed after signing"),
                line(Tone::Detail, DETAIL),
            ],
        ),
        (
            "forged",
            protected(SmimeEncryption::NotEncrypted, bad(BadSignature::Forged)),
            vec![
                line(Tone::Plain, "Not encrypted"),
                line(
                    Tone::Bad,
                    "Bad S/MIME signature: does not match its certificate",
                ),
                line(Tone::Detail, DETAIL),
            ],
        ),
        (
            "weak",
            protected(
                SmimeEncryption::NotEncrypted,
                bad(BadSignature::Weak {
                    algorithm: "SHA-1".to_owned(),
                }),
            ),
            vec![
                line(Tone::Plain, "Not encrypted"),
                line(
                    Tone::Warn,
                    "S/MIME signature made with SHA-1, which is too weak",
                ),
                line(Tone::Detail, DETAIL),
            ],
        ),
        (
            "unsupported",
            protected(
                SmimeEncryption::NotEncrypted,
                bad(BadSignature::Unsupported {
                    algorithm: "Ed448".to_owned(),
                }),
            ),
            vec![
                line(Tone::Plain, "Not encrypted"),
                line(
                    Tone::Unknown,
                    "S/MIME signature made with Ed448, which isn’t checked",
                ),
                line(Tone::Detail, DETAIL),
            ],
        ),
        (
            "malformed",
            protected(
                SmimeEncryption::NotEncrypted,
                bad(BadSignature::Malformed {
                    why: "no digest".to_owned(),
                }),
            ),
            vec![
                line(Tone::Plain, "Not encrypted"),
                line(Tone::Warn, "S/MIME signature that can’t be read: no digest"),
                line(Tone::Detail, DETAIL),
            ],
        ),
        (
            "unknown signer, part signed",
            Protected {
                signer: None,
                ..protected(
                    SmimeEncryption::NotEncrypted,
                    SmimeVerification::UnknownSigner {
                        coverage: Coverage::Part,
                    },
                )
            },
            vec![
                line(Tone::Plain, "Not encrypted"),
                line(
                    Tone::Unknown,
                    "Signed with S/MIME by a certificate that isn’t in the message and that you don’t hold, so it can’t be checked",
                ),
                line(Tone::Unknown, "Only part of this message is signed"),
            ],
        ),
        (
            "encrypted to someone else",
            Protected {
                signer: None,
                ..protected(
                    SmimeEncryption::CannotDecrypt {
                        to: vec!["CN=Cara, serial 07".to_owned()],
                    },
                    SmimeVerification::NoSignature,
                )
            },
            vec![
                line(
                    Tone::Unknown,
                    "Encrypted with S/MIME to certificates you hold no key for (CN=Cara, serial \
                     07), so it can’t be read here",
                ),
                line(Tone::Plain, "Not signed"),
            ],
        ),
        (
            "unreadable",
            protected(
                SmimeEncryption::Unreadable {
                    why: "tampered".to_owned(),
                },
                SmimeVerification::NoSignature,
            ),
            vec![
                line(
                    Tone::Bad,
                    "Encrypted with S/MIME, and couldn’t be read: tampered",
                ),
                line(Tone::Plain, "Not signed"),
            ],
        ),
    ];
    for (case, given, want) in cases {
        assert_eq!(said_smime(&given), want, "{case}");
    }
}

#[test]
fn each_certificate_problem_is_named_in_amber_and_says_what_it_means() {
    let cases = [
        (
            CertProblem::Untrusted,
            "Untrusted: no authority you trust issued its certificate, so anyone could have \
             made it. Trust it in Other Keys (Settings › Accounts) only after checking with \
             its owner",
        ),
        (
            CertProblem::Expired {
                not_after: at(2025, 1, 1),
            },
            "Expired: a certificate in its chain stopped being valid on 2025-01-01, before the \
             message was signed",
        ),
        (
            CertProblem::NotYetValid {
                not_before: at(2027, 1, 1),
            },
            "Not yet valid: a certificate in its chain wasn’t valid until 2027-01-01, after \
             the message was signed",
        ),
        (
            CertProblem::NotForEmail,
            "Not for mail: its certificate wasn’t issued for signing mail",
        ),
        (
            CertProblem::NotFrom {
                from: "mallory@example.test".to_owned(),
            },
            "Signed with a certificate for someone else’s address, not mallory@example.test",
        ),
        (
            CertProblem::NotFrom {
                from: String::new(),
            },
            "No sender to check the certificate against",
        ),
    ];
    for (problem, words) in cases {
        assert_eq!(doubt(&problem), words);
        let said = said_smime(&protected(
            SmimeEncryption::NotEncrypted,
            SmimeVerification::Doubtful {
                signer: signer().fingerprint,
                problems: vec![problem.clone()],
                coverage: Coverage::Whole,
            },
        ));
        assert_eq!(
            said,
            vec![
                line(Tone::Plain, "Not encrypted"),
                line(
                    Tone::Warn,
                    "S/MIME signature by bea@example.test: the message is unchanged, \
                     but the certificate doesn’t vouch for the sender",
                ),
                line(Tone::Warn, words),
                line(Tone::Detail, DETAIL),
            ],
            "{problem:?}"
        );
    }
}

#[tokio::test]
async fn a_good_smime_signature_says_who_signed_and_their_certificate() {
    let (store, _dir) = seeded().await;
    let secrets = mail_core::client::Vault::in_memory();
    trust_root(&store, &secrets).await;
    let raw = letter("owl", "the owl note is signed");
    let message = arrive(&store, sealed(&raw, Operation::Sign, &bea(), &[])).await;
    let (mut dom, mut seen) = reader(store, secrets, message.thread).await;
    let page = until(&mut dom, &mut seen, |page| {
        // The signature's own row leaves once the seal is read, fading out before it is gone.
        super::pgp_tests::mark(page).is_some()
            && page.contains("the owl note is signed")
            && page.contains("map.bin")
            && !super::pgp_tests::without_leaving(page).contains("smime.p7s")
    })
    .await;
    assert_eq!(
        super::pgp_tests::mark(&page).as_deref(),
        Some("signed"),
        "{page}"
    );
    assert!(lines(&page).is_empty(), "nothing is wrong: {page}");
    let said = super::pgp_tests::trust_lines(&mut dom, &seen);
    assert_eq!(
        said[0],
        (
            "seal-line good".to_owned(),
            "Good S/MIME signature by bea@example.test, from a certificate you trust".to_owned()
        )
    );
    assert_eq!(said[1].0, "seal-line detail");
    assert!(
        said[1].1.starts_with(
            "Certificate of CN=Bea · bea@example.test · issued by CN=Example Test Mail CA"
        ),
        "{said:?}"
    );
    assert!(page.contains("the owl note is signed"), "{page}");
    // What was signed is listed; the signature itself is not an attachment.
    assert!(page.contains("map.bin"), "{page}");
    assert!(
        !super::pgp_tests::without_leaving(&page).contains("smime.p7s"),
        "{page}"
    );
}

#[tokio::test]
async fn a_changed_smime_message_is_said_on_the_danger_ground() {
    let (store, _dir) = seeded().await;
    let secrets = mail_core::client::Vault::in_memory();
    trust_root(&store, &secrets).await;
    let raw = letter("heron", "pay the heron invoice");
    let signed = String::from_utf8(sealed(&raw, Operation::Sign, &bea(), &[])).unwrap();
    assert!(signed.contains("pay the heron invoice"));
    let tampered = signed.replace("pay the heron invoice", "pay the forged invoice");
    let message = arrive(&store, tampered.into_bytes()).await;
    let (mut dom, mut seen) = reader(store, secrets, message.thread).await;
    let page = until(&mut dom, &mut seen, |page| shows(page, "seal-line bad")).await;
    let said = lines(&page);
    assert_eq!(
        said[0],
        (
            "seal-line bad".to_owned(),
            "Bad S/MIME signature: changed after signing".to_owned()
        )
    );
    assert!(!shows(&page, "seal-line good"), "{page}");
}

/// `signed` with one byte of its RSA signature value changed: the content and the certificate
/// are as they were, and the signature no longer matches.
fn forged(signed: &str) -> String {
    use base64::Engine as _;
    let engine = base64::engine::general_purpose::STANDARD;
    // The last naming: the first is the outer header's `protocol` parameter.
    let part = signed.rfind("application/pkcs7-signature").unwrap();
    let start = signed[part..].find("\r\n\r\n").unwrap() + part + 4;
    let end = signed[start..].find("\r\n--").unwrap() + start;
    let joined: String = signed[start..end].split_whitespace().collect();
    let mut der = engine.decode(joined).unwrap();
    // An OCTET STRING of 256 bytes, the last in the structure: a 2048-bit RSA signature.
    let at = der
        .windows(4)
        .rposition(|w| w == [0x04, 0x82, 0x01, 0x00])
        .unwrap();
    der[at + 4 + 100] ^= 0x01;
    let encoded = engine.encode(&der);
    let lines: Vec<&str> = encoded
        .as_bytes()
        .chunks(76)
        .map(|c| std::str::from_utf8(c).unwrap())
        .collect();
    format!(
        "{}{}{}",
        &signed[..start],
        lines.join("\r\n"),
        &signed[end..]
    )
}

#[tokio::test]
async fn a_forged_smime_signature_is_said_on_the_danger_ground() {
    let (store, _dir) = seeded().await;
    let secrets = mail_core::client::Vault::in_memory();
    trust_root(&store, &secrets).await;
    let raw = letter("lynx", "the lynx is signed by bea");
    let signed = String::from_utf8(sealed(&raw, Operation::Sign, &bea(), &[])).unwrap();
    let message = arrive(&store, forged(&signed).into_bytes()).await;
    let (mut dom, mut seen) = reader(store, secrets, message.thread).await;
    let page = until(&mut dom, &mut seen, |page| shows(page, "seal-line bad")).await;
    let said = lines(&page);
    assert_eq!(
        said[0],
        (
            "seal-line bad".to_owned(),
            "Bad S/MIME signature: does not match its certificate".to_owned()
        ),
        "{said:?}"
    );
}

#[tokio::test]
async fn a_signature_from_an_authority_nobody_trusts_is_amber_and_says_why() {
    let (store, _dir) = seeded().await;
    let secrets = mail_core::client::Vault::in_memory();
    trust_root(&store, &secrets).await;
    let stranger = identity(stranger_pki(), &Person::new("Carol", &[BEA], 13, 1003));
    let raw = letter("crane", "the crane is signed by a stranger");
    let message = arrive(&store, sealed(&raw, Operation::Sign, &stranger, &[])).await;
    let (mut dom, mut seen) = reader(store, secrets, message.thread).await;
    let page = until(&mut dom, &mut seen, |page| {
        shows(page, "seal-line warn")
            && super::pgp_tests::mark(page).is_some()
            && page.contains("the crane is signed by a stranger")
    })
    .await;
    let said = lines(&page);
    assert_eq!(said[0].0, "seal-line warn", "{said:?}");
    assert_eq!(
        said[1],
        (
            "seal-line warn".to_owned(),
            doubt(&CertProblem::Untrusted).replace('\'', "&#39;")
        )
    );
    assert!(!shows(&page, "seal-line good"), "{page}");
    assert!(page.contains("the crane is signed by a stranger"), "{page}");
    // The certificate's details are the popover's, with what is not wrong.
    let drawn = seals(&page);
    assert!(!shows(&drawn, "seal-line detail"), "{drawn}");
    let listed = super::pgp_tests::trust_lines(&mut dom, &seen);
    assert!(
        listed.iter().any(|(look, _)| look == "seal-line detail"),
        "{listed:?}"
    );
    let offences = crate::ui::style::tests::markup_offences(&drawn);
    assert!(offences.is_empty(), "the markup lint: {offences:#?}");
}

#[tokio::test]
async fn an_encrypted_smime_message_shows_its_body_and_lists_what_is_attached_inside() {
    let (store, dir) = seeded().await;
    let secrets = mail_core::client::Vault::in_memory();
    trust_root(&store, &secrets).await;
    with_identity(&store, &secrets).await;
    let raw = letter("zebra", "the zebra is under the mat");
    let message = arrive(
        &store,
        sealed(
            &raw,
            Operation::SignAndEncrypt,
            &bea(),
            &[me().cert().clone()],
        ),
    )
    .await;
    assert!(!message.body.text().unwrap_or_default().contains("zebra"));
    let (mut dom, mut seen, looks) = reader_looking(store, secrets, message.thread).await;
    let page = until(&mut dom, &mut seen, |page| {
        page.contains("the zebra is under the mat") && super::pgp_tests::mark(page).is_some()
    })
    .await;
    assert_eq!(
        super::pgp_tests::mark(&page).as_deref(),
        Some("encrypted"),
        "{page}"
    );
    let said = super::pgp_tests::trust_lines(&mut dom, &seen);
    // Sealed as mailo seals, with CBC: decrypted, and said to be unauthenticated.
    assert_eq!(said[0].0, "seal-line unknown", "{said:?}");
    assert_eq!(said[1].0, "seal-line good", "{said:?}");
    assert!(
        page.contains("zebra plans"),
        "the subject from inside: {page}"
    );
    // The attachment inside is listed, and the ciphertext is not.
    assert!(page.contains("map.bin"), "{page}");
    assert!(!page.contains("smime.p7m"), "{page}");

    // Saved, it is the bytes that were attached.
    let saved = mail_ui_kit::pgp::save_attachment(
        &looks,
        message.id,
        message.body.raw(),
        0,
        &dir.path().join("out"),
    )
    .unwrap();
    assert_eq!(saved.file_name().unwrap(), "map.bin");
    assert_eq!(std::fs::read(saved).unwrap(), [0, 1, 2, 3, 4, 5, 6, 7]);
    assert!(
        mail_ui_kit::pgp::save_attachment(&looks, message.id, message.body.raw(), 1, dir.path())
            .is_err(),
        "there is one attachment"
    );
}
