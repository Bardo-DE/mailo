//! S/MIME on bytes: messages sealed and opened again, and messages built by
//! hand the way other clients write them — BER, opaque signed-data, triple DES, AES-GCM, SHA-1 —
//! against a throwaway certificate authority made in `email_crypto::testing::smime`.

use cms::content_info::{CmsVersion, ContentInfo};
use cms::enveloped_data::{
    EncryptedContentInfo, EnvelopedData, KeyTransRecipientInfo, RecipientIdentifier, RecipientInfo,
    RecipientInfos,
};
use cms::signed_data::{
    CertificateSet, EncapsulatedContentInfo, SignedData, SignerIdentifier, SignerInfo, SignerInfos,
};
use der::asn1::SetOfVec;
use der::{Any, Decode, Encode};
use email_crypto::smime::{self, Certificate, Identity, Keys, Options};
use email_crypto::smime::{BadSignature, CertProblem, Encryption, UnreadableReason, Verification};
use email_crypto::testing::smime::*;
use email_crypto::{Coverage, ErrorKind};
use jiff::Timestamp;
use spki::AlgorithmIdentifierOwned;

const ALICE: &str = "alice@example.test";
const BOB: &str = "bob@example.test";

fn alice() -> Identity {
    identity(pki(), &Person::new("Alice", &[ALICE], 10, 1001))
}

fn bob() -> Identity {
    identity(pki(), &Person::new("Bob", &[BOB], 11, 1002))
}

fn anchors() -> Vec<Certificate> {
    vec![pki().root.cert.clone()]
}

/// Keys for opening as `me`, trusting the test root and holding no other certificates.
fn opened_by(raw: &[u8], me: &[Identity], anchors: &[Certificate]) -> smime::Opened {
    smime::open(raw, &Keys::new(me, &[], anchors, now())).expect("an S/MIME message")
}

/// What a test asks of the three sending functions.
#[derive(Clone, Copy)]
enum Op {
    Sign,
    Encrypt,
    SignAndEncrypt,
}

fn sealed(op: Op, signer: Option<&Identity>, to: &[Certificate], raw: &[u8]) -> Vec<u8> {
    let options = Options::default().with_boundary_prefix("mailo");
    match (op, signer) {
        (Op::Sign, Some(signer)) => smime::sign(raw, signer, now(), &options, &mut rng(7)),
        (Op::Encrypt, _) => smime::encrypt(raw, to, &mut rng(7)),
        (Op::SignAndEncrypt, Some(signer)) => {
            smime::sign_and_encrypt(raw, signer, to, now(), &options, &mut rng(7))
        }
        (_, None) => panic!("a test asked to sign with no signer"),
    }
    .unwrap()
}

fn signed_by_alice() -> Vec<u8> {
    sealed(Op::Sign, Some(&alice()), &[], &message(ALICE, BOB, DATE))
}

fn text_of(opened: &smime::Opened) -> String {
    crate::read::parse(&opened.message)
        .unwrap()
        .text
        .unwrap_or_default()
        .replace("\r\n", "\n")
}

#[test]
fn a_signed_message_is_good_for_its_sender_through_a_trusted_chain() {
    let raw = signed_by_alice();
    let text = String::from_utf8_lossy(&raw);
    assert!(text.contains("multipart/signed"), "{text}");
    assert!(text.contains("micalg=sha-256"), "{text}");
    let opened = opened_by(&raw, &[], &anchors());
    assert_eq!(
        opened.verification,
        Verification::Good {
            signer: alice().cert().clone().fingerprint(),
            coverage: Coverage::Whole,
        }
    );
    assert_eq!(opened.encryption, Encryption::NotEncrypted);
    let signer = opened.signer.clone().unwrap();
    assert_eq!(signer.cert, alice().cert().clone());
    // The issuers the message carried, for the chain the client keeps beside the certificate.
    assert!(signer.chain.contains(&pki().intermediate.cert));
    assert_eq!(text_of(&opened), "Meet at noon.  \nBring the map. \n");
}

#[test]
fn a_signature_survives_line_ends_turned_to_lf() {
    let lf: Vec<u8> = signed_by_alice()
        .into_iter()
        .filter(|b| *b != b'\r')
        .collect();
    let opened = opened_by(&lf, &[], &anchors());
    assert!(
        matches!(opened.verification, Verification::Good { .. }),
        "{:?}",
        opened.verification
    );
}

/// A changed word, and a space taken off the end of a line: both are changes, and the signature
/// says so.
#[test]
fn a_changed_body_is_bad_and_says_it_was_altered() {
    let signed = String::from_utf8(signed_by_alice()).unwrap();
    for (from, to) in [
        ("Meet at noon.", "Meet at dawn."),
        ("Meet at noon.  \r\n", "Meet at noon.\r\n"),
    ] {
        let raw = signed.replacen(from, to, 1);
        let opened = opened_by(raw.as_bytes(), &[], &anchors());
        assert_eq!(
            opened.verification,
            Verification::Bad {
                why: BadSignature::Altered,
                coverage: Coverage::Whole
            },
            "{to:?}"
        );
    }
}

/// A good signature by a certificate with one thing wrong with it names that thing.
#[test]
fn a_signature_by_a_doubtful_certificate_names_what_is_wrong() {
    let mut expired = Person::new("Old Alice", &[ALICE], 12, 1001);
    expired.valid = (at(2024, 1, 1), at(2025, 1, 1));
    let mut server = Person::new("Server", &[ALICE], 15, 1001);
    server.purposes = Some(vec![SERVER_AUTH]);
    let server = identity(pki(), &server);
    // A certificate not for mail is not one to encrypt to either.
    assert!(!server.cert().can_encrypt());
    let cases = [
        (
            alice(),
            "mallory@example.test",
            CertProblem::NotFrom {
                from: "mallory@example.test".to_owned(),
            },
        ),
        (
            identity(pki(), &expired),
            ALICE,
            CertProblem::Expired {
                not_after: at(2025, 1, 1),
            },
        ),
        (server, ALICE, CertProblem::NotForEmail),
    ];
    for (signer, from, problem) in cases {
        let raw = sealed(Op::Sign, Some(&signer), &[], &message(from, BOB, DATE));
        let opened = opened_by(&raw, &[], &anchors());
        assert_eq!(
            opened.verification,
            Verification::Doubtful {
                signer: signer.cert().fingerprint(),
                problems: vec![problem],
                coverage: Coverage::Whole,
            }
        );
    }
}

#[test]
fn a_chain_to_nothing_trusted_is_untrusted_until_the_user_trusts_a_certificate_in_it() {
    let stranger = identity(stranger_pki(), &Person::new("Carol", &[ALICE], 13, 1003));
    let raw = sealed(Op::Sign, Some(&stranger), &[], &message(ALICE, BOB, DATE));
    let opened = opened_by(&raw, &[], &anchors());
    assert_eq!(
        opened.verification,
        Verification::Doubtful {
            signer: stranger.cert().fingerprint(),
            problems: vec![CertProblem::Untrusted],
            coverage: Coverage::Whole,
        }
    );
    // The user trusts that root: the chain now ends somewhere.
    let opened = opened_by(&raw, &[], &[stranger_pki().root.cert.clone()]);
    assert!(
        matches!(opened.verification, Verification::Good { .. }),
        "{:?}",
        opened.verification
    );
    // Or trusts the certificate itself, which vouches for itself and nothing else.
    let opened = opened_by(&raw, &[], std::slice::from_ref(stranger.cert()));
    assert!(
        matches!(opened.verification, Verification::Good { .. }),
        "{:?}",
        opened.verification
    );
    let other = identity(stranger_pki(), &Person::new("Dan", &[ALICE], 14, 1004));
    let raw = sealed(Op::Sign, Some(&other), &[], &message(ALICE, BOB, DATE));
    let opened = opened_by(&raw, &[], std::slice::from_ref(stranger.cert()));
    assert!(
        matches!(&opened.verification, Verification::Doubtful { problems, .. } if problems == &[CertProblem::Untrusted]),
        "a trusted end-entity certificate vouches for no one else: {:?}",
        opened.verification
    );
}

#[test]
fn an_address_only_in_the_subject_counts_when_there_is_no_alternative_name() {
    // RFC 8550 §3: the subject's emailAddress is read only in the absence of rfc822Names.
    let cert = alice().cert().clone();
    assert_eq!(cert.emails(), vec![ALICE]);
    assert!(cert.is_for("Alice@Example.Test"));
    assert!(!cert.is_for("xalice@example.test"));
}

#[test]
fn an_encrypted_message_opens_for_each_recipient_and_for_the_sender() {
    let raw = sealed(
        Op::Encrypt,
        None,
        &[bob().cert().clone(), alice().cert().clone()],
        &message(ALICE, BOB, DATE),
    );
    let text = String::from_utf8_lossy(&raw);
    assert!(text.contains("smime-type=enveloped-data"), "{text}");
    assert!(
        !text.contains("Meet at noon"),
        "the body is not in the clear"
    );
    assert!(
        text.contains("Subject: The plan"),
        "the header stays outside"
    );
    for me in [bob(), alice()] {
        let opened = opened_by(&raw, std::slice::from_ref(&me), &anchors());
        assert_eq!(opened.encryption, Encryption::Decrypted);
        assert_eq!(opened.verification, Verification::NoSignature);
        assert_eq!(text_of(&opened), "Meet at noon.  \nBring the map. \n");
    }
    let named = smime::recipients(&raw).unwrap();
    assert_eq!(named.len(), 2);
    assert!(named.iter().any(|id| id.identifies(&bob().cert().clone())));
    assert!(
        named
            .iter()
            .any(|id| id.identifies(&alice().cert().clone()))
    );
    assert!(smime::recipients(&message(ALICE, BOB, DATE)).is_none());
}

#[test]
fn signed_then_encrypted_opens_to_a_good_signature() {
    let raw = sealed(
        Op::SignAndEncrypt,
        Some(&alice()),
        &[bob().cert().clone(), alice().cert().clone()],
        &message(ALICE, BOB, DATE),
    );
    let opened = opened_by(&raw, &[bob()], &anchors());
    assert_eq!(opened.encryption, Encryption::Decrypted);
    assert_eq!(
        opened.verification,
        Verification::Good {
            signer: alice().cert().clone().fingerprint(),
            coverage: Coverage::Whole,
        }
    );
    assert_eq!(text_of(&opened), "Meet at noon.  \nBring the map. \n");
}

#[test]
fn a_message_encrypted_to_someone_else_names_who_it_is_for() {
    let raw = sealed(
        Op::Encrypt,
        None,
        &[bob().cert().clone()],
        &message(ALICE, BOB, DATE),
    );
    let opened = opened_by(&raw, &[alice()], &anchors());
    let Encryption::CannotDecrypt { to } = &opened.encryption else {
        panic!("{:?}", opened.encryption);
    };
    assert_eq!(to.len(), 1);
    let named = to[0].to_string();
    assert!(named.contains(&bob().cert().clone().serial()), "{to:?}");
    assert!(named.contains("Example Test Mail CA"), "{to:?}");
    assert_eq!(opened.message, raw, "nothing is shown that was not there");
}

#[test]
fn an_enveloped_message_written_as_streaming_ber_opens() {
    let raw = sealed(
        Op::SignAndEncrypt,
        Some(&alice()),
        &[bob().cert().clone()],
        &message(ALICE, BOB, DATE),
    );
    let der = cms_of(&raw);
    let ber = as_streaming_ber(&der);
    assert_ne!(ber, der);
    assert!(
        ContentInfo::from_der(&ber).is_err(),
        "the der crate alone refuses it"
    );
    let head = format!("From: {ALICE}\r\nTo: {BOB}\r\nSubject: The plan\r\nDate: {DATE}\r\n");
    let raw = pkcs7_message(&head, "enveloped-data", &ber);
    let opened = opened_by(&raw, &[bob()], &anchors());
    assert_eq!(opened.encryption, Encryption::Decrypted);
    assert!(
        matches!(opened.verification, Verification::Good { .. }),
        "{:?}",
        opened.verification
    );
    assert_eq!(smime::recipients(&raw).unwrap().len(), 1);
}

/// SignedData over `content` by `signer`, encapsulating the content when `encapsulate` says, with
/// `digest` and signed attributes stating `signed_at`.
fn signed_data(
    signer: &Identity,
    content: &[u8],
    encapsulate: bool,
    sha1: bool,
    signed_at: Timestamp,
) -> Vec<u8> {
    use sha2::Digest;
    let (digest_oid, hash): (&str, Vec<u8>) = if sha1 {
        ("1.3.14.3.2.26", sha1::Sha1::digest(content).to_vec())
    } else {
        (
            "2.16.840.1.101.3.4.2.1",
            sha2::Sha256::digest(content).to_vec(),
        )
    };
    let signing_time = x509_cert::time::Time::UtcTime(
        der::asn1::UtcTime::from_unix_duration(std::time::Duration::from_secs(
            signed_at.as_second() as u64,
        ))
        .unwrap(),
    );
    let attrs = SetOfVec::try_from(vec![
        attribute(
            "1.2.840.113549.1.9.3",
            &const_oid::ObjectIdentifier::new_unwrap("1.2.840.113549.1.7.1"),
        ),
        attribute("1.2.840.113549.1.9.5", &signing_time),
        attribute("1.2.840.113549.1.9.4", &octets(&hash)),
    ])
    .unwrap();
    let to_sign = attrs.to_der().unwrap();
    use pkcs8::DecodePrivateKey;
    let key = rsa::RsaPrivateKey::from_pkcs8_der(&signer.key().to_pkcs8_der().unwrap())
        .expect("an RSA identity");
    let signature = if sha1 {
        key.sign(
            rsa::Pkcs1v15Sign::new::<sha1::Sha1>(),
            &sha1::Sha1::digest(&to_sign),
        )
    } else {
        key.sign(
            rsa::Pkcs1v15Sign::new::<sha2::Sha256>(),
            &sha2::Sha256::digest(&to_sign),
        )
    }
    .unwrap();
    let digest_alg = AlgorithmIdentifierOwned {
        oid: const_oid::ObjectIdentifier::new_unwrap(digest_oid),
        parameters: None,
    };
    let parsed = x509_cert::Certificate::from_der(signer.cert().as_der()).unwrap();
    let data = SignedData {
        version: CmsVersion::V1,
        digest_algorithms: SetOfVec::try_from(vec![digest_alg.clone()]).unwrap(),
        encap_content_info: EncapsulatedContentInfo {
            econtent_type: const_oid::ObjectIdentifier::new_unwrap("1.2.840.113549.1.7.1"),
            econtent: encapsulate
                .then(|| Any::from_der(&octets(content).to_der().unwrap()).unwrap()),
        },
        certificates: Some(
            CertificateSet::try_from(
                std::iter::once(parsed)
                    .chain(
                        signer
                            .chain()
                            .iter()
                            .map(|c| x509_cert::Certificate::from_der(c.as_der()).unwrap()),
                    )
                    .map(cms::cert::CertificateChoices::Certificate)
                    .collect::<Vec<_>>(),
            )
            .unwrap(),
        ),
        crls: None,
        signer_infos: SignerInfos::try_from(vec![SignerInfo {
            version: CmsVersion::V1,
            sid: SignerIdentifier::IssuerAndSerialNumber(issuer_and_serial(signer.cert())),
            digest_alg,
            signed_attrs: Some(attrs),
            signature_algorithm: AlgorithmIdentifierOwned {
                oid: const_oid::ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.1"),
                parameters: None,
            },
            signature: octets(&signature),
            unsigned_attrs: None,
        }])
        .unwrap(),
    };
    ContentInfo {
        content_type: const_oid::ObjectIdentifier::new_unwrap("1.2.840.113549.1.7.2"),
        content: Any::from_der(&data.to_der().unwrap()).unwrap(),
    }
    .to_der()
    .unwrap()
}

const INNER: &[u8] = b"Content-Type: text/plain; charset=utf-8\r\n\r\nInside the envelope.\r\n";

fn head() -> String {
    format!("From: Alice <{ALICE}>\r\nTo: {BOB}\r\nSubject: Opaque\r\nDate: {DATE}\r\n")
}

#[test]
fn an_opaque_signed_data_message_is_read_and_checked() {
    let der = signed_data(&alice(), INNER, true, false, now());
    let raw = pkcs7_message(&head(), "signed-data", &der);
    let opened = opened_by(&raw, &[], &anchors());
    assert_eq!(
        opened.verification,
        Verification::Good {
            signer: alice().cert().clone().fingerprint(),
            coverage: Coverage::Whole,
        }
    );
    assert_eq!(text_of(&opened), "Inside the envelope.\n");
    assert!(
        String::from_utf8_lossy(&opened.message).contains("Subject: Opaque"),
        "the outer header is kept"
    );
}

#[test]
fn sha1_is_refused_for_a_signature_made_after_2020_and_read_before() {
    let recent = signed_data(&alice(), INNER, true, true, now());
    let opened = opened_by(
        &pkcs7_message(&head(), "signed-data", &recent),
        &[],
        &anchors(),
    );
    let Verification::Bad {
        why: BadSignature::Weak { algorithm },
        coverage: Coverage::Whole,
    } = &opened.verification
    else {
        panic!("{:?}", opened.verification);
    };
    assert_eq!(algorithm.to_string(), "SHA-1");
    assert_eq!(algorithm.as_dotted(), "1.3.14.3.2.26");
    // Signed in 2020 by a certificate valid then: the old signature is still read.
    let mut person = Person::new("Alice 2020", &[ALICE], 16, 1001);
    person.valid = (at(2020, 3, 1), at(2030, 1, 1));
    let then = identity(pki(), &person);
    let old = signed_data(&then, INNER, true, true, at(2020, 6, 1));
    let opened = opened_by(
        &pkcs7_message(&head(), "signed-data", &old),
        &[],
        &anchors(),
    );
    assert!(
        matches!(opened.verification, Verification::Good { .. }),
        "{:?}",
        opened.verification
    );
}

#[test]
fn a_signer_neither_carried_nor_held_is_unknown() {
    let mut der = signed_data(&alice(), INNER, true, false, now());
    // The same SignedData with its certificates taken out.
    let info = ContentInfo::from_der(&der).unwrap();
    let mut data = SignedData::from_der(&info.content.to_der().unwrap()).unwrap();
    data.certificates = None;
    der = ContentInfo {
        content_type: info.content_type,
        content: Any::from_der(&data.to_der().unwrap()).unwrap(),
    }
    .to_der()
    .unwrap();
    let raw = pkcs7_message(&head(), "signed-data", &der);
    let opened = opened_by(&raw, &[], &anchors());
    assert_eq!(
        opened.verification,
        Verification::UnknownSigner {
            coverage: Coverage::Whole
        }
    );
    // Held by the client from an earlier message, it is found.
    let held = smime::open(
        &raw,
        &Keys::new(
            &[],
            &[alice().cert().clone(), pki().intermediate.cert.clone()],
            &anchors(),
            now(),
        ),
    )
    .unwrap();
    assert!(
        matches!(held.verification, Verification::Good { .. }),
        "{:?}",
        held.verification
    );
}

#[test]
fn a_signed_part_beside_unsigned_text_covers_only_part() {
    let signed = signed_by_alice();
    let (head_end, body_at) = {
        let text = String::from_utf8_lossy(&signed);
        let at = text.find("\r\n\r\n").unwrap();
        (at, at + 4)
    };
    let outer: String = String::from_utf8_lossy(&signed[..head_end])
        .lines()
        .filter(|l| !l.starts_with("Content-Type") && !l.starts_with(' ') && !l.starts_with("MIME"))
        .map(|l| format!("{l}\r\n"))
        .collect();
    let content_type = String::from_utf8_lossy(&signed[..head_end])
        .split("Content-Type: ")
        .nth(1)
        .unwrap()
        .to_owned();
    let mut raw = format!(
        "{outer}MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"outer\"\r\n\r\n\
         --outer\r\nContent-Type: {content_type}\r\n\r\n"
    )
    .into_bytes();
    raw.extend_from_slice(&signed[body_at..]);
    raw.extend_from_slice(
        b"\r\n--outer\r\nContent-Type: text/plain\r\n\r\nA footer the list added.\r\n--outer--\r\n",
    );
    let opened = opened_by(&raw, &[], &anchors());
    assert_eq!(
        opened.verification,
        Verification::Good {
            signer: alice().cert().clone().fingerprint(),
            coverage: Coverage::Part,
        }
    );
}

/// EnvelopedData to `to` with the content encrypted in triple DES, built by hand the way an old
/// client wrote it.
fn triple_des_envelope(to: &Certificate, content: &[u8]) -> Vec<u8> {
    use cbc::cipher::{BlockEncryptMut, KeyIvInit, block_padding::Pkcs7};
    let mut rng = rng(99);
    let (key, iv) = ([0x11u8; 24], [0x22u8; 8]);
    let ciphertext = cbc::Encryptor::<des::TdesEde3>::new_from_slices(&key, &iv)
        .unwrap()
        .encrypt_padded_vec_mut::<Pkcs7>(content);
    let public = rsa::RsaPublicKey::from_public_key_der_for_test(to);
    let wrapped = public
        .encrypt(&mut rng, rsa::Pkcs1v15Encrypt, &key)
        .unwrap();
    let data = EnvelopedData {
        version: CmsVersion::V0,
        originator_info: None,
        recip_infos: RecipientInfos(
            SetOfVec::try_from(vec![RecipientInfo::Ktri(KeyTransRecipientInfo {
                version: CmsVersion::V0,
                rid: RecipientIdentifier::IssuerAndSerialNumber(issuer_and_serial(to)),
                key_enc_alg: AlgorithmIdentifierOwned {
                    oid: const_oid::ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.1"),
                    parameters: None,
                },
                enc_key: octets(&wrapped),
            })])
            .unwrap(),
        ),
        encrypted_content: EncryptedContentInfo {
            content_type: const_oid::ObjectIdentifier::new_unwrap("1.2.840.113549.1.7.1"),
            content_enc_alg: AlgorithmIdentifierOwned {
                oid: const_oid::ObjectIdentifier::new_unwrap("1.2.840.113549.3.7"),
                parameters: Some(Any::from_der(&octets(&iv).to_der().unwrap()).unwrap()),
            },
            encrypted_content: Some(octets(&ciphertext)),
        },
        unprotected_attrs: None,
    };
    ContentInfo {
        content_type: const_oid::ObjectIdentifier::new_unwrap("1.2.840.113549.1.7.3"),
        content: Any::from_der(&data.to_der().unwrap()).unwrap(),
    }
    .to_der()
    .unwrap()
}

trait FromCert {
    fn from_public_key_der_for_test(cert: &Certificate) -> Self;
}

impl FromCert for rsa::RsaPublicKey {
    fn from_public_key_der_for_test(cert: &Certificate) -> Self {
        use spki::DecodePublicKey;
        let parsed = x509_cert::Certificate::from_der(cert.as_der()).unwrap();
        let spki = parsed
            .tbs_certificate
            .subject_public_key_info
            .to_der()
            .unwrap();
        rsa::RsaPublicKey::from_public_key_der(&spki).unwrap()
    }
}

#[test]
fn triple_des_is_read_in_old_mail_and_refused_in_new() {
    let der = triple_des_envelope(&bob().cert().clone(), INNER);
    let old_head = format!(
        "From: {ALICE}\r\nTo: {BOB}\r\nSubject: Old\r\nDate: Mon, 3 Mar 2014 09:00:00 +0000\r\n"
    );
    let opened = opened_by(
        &pkcs7_message(&old_head, "enveloped-data", &der),
        &[bob()],
        &[],
    );
    assert_eq!(opened.encryption, Encryption::Decrypted);
    assert_eq!(text_of(&opened), "Inside the envelope.\n");

    let opened = opened_by(
        &pkcs7_message(&head(), "enveloped-data", &der),
        &[bob()],
        &[],
    );
    let Encryption::Unreadable { why } = &opened.encryption else {
        panic!("{:?}", opened.encryption);
    };
    assert_eq!(why, &UnreadableReason::TripleDes);
    assert!(why.to_string().contains("triple DES"), "{why}");
}

/// AuthEnvelopedData with AES-128-GCM (RFC 5083, RFC 5084), built by hand.
fn auth_envelope(to: &Certificate, content: &[u8], tamper: bool) -> Vec<u8> {
    use aes_gcm::aead::{Aead, KeyInit};
    let key = [0x33u8; 16];
    let nonce = [0x44u8; 12];
    let mut sealed = aes_gcm::Aes128Gcm::new_from_slice(&key)
        .unwrap()
        .encrypt(aes_gcm::Nonce::from_slice(&nonce), content)
        .unwrap();
    if tamper {
        sealed[0] ^= 1;
    }
    let (ciphertext, tag) = sealed.split_at(sealed.len() - 16);
    let public = rsa::RsaPublicKey::from_public_key_der_for_test(to);
    let wrapped = public
        .encrypt(&mut rng(5), rsa::Pkcs1v15Encrypt, &key)
        .unwrap();
    #[derive(der::Sequence)]
    struct Gcm {
        nonce: der::asn1::OctetString,
        icv_len: u8,
    }
    #[derive(der::Sequence)]
    struct AuthEnveloped {
        version: CmsVersion,
        recip_infos: RecipientInfos,
        auth_encrypted_content_info: EncryptedContentInfo,
        mac: der::asn1::OctetString,
    }
    let params = Gcm {
        nonce: octets(&nonce),
        icv_len: 16,
    };
    let data = AuthEnveloped {
        version: CmsVersion::V0,
        recip_infos: RecipientInfos(
            SetOfVec::try_from(vec![RecipientInfo::Ktri(KeyTransRecipientInfo {
                version: CmsVersion::V0,
                rid: RecipientIdentifier::IssuerAndSerialNumber(issuer_and_serial(to)),
                key_enc_alg: AlgorithmIdentifierOwned {
                    oid: const_oid::ObjectIdentifier::new_unwrap("1.2.840.113549.1.1.1"),
                    parameters: None,
                },
                enc_key: octets(&wrapped),
            })])
            .unwrap(),
        ),
        auth_encrypted_content_info: EncryptedContentInfo {
            content_type: const_oid::ObjectIdentifier::new_unwrap("1.2.840.113549.1.7.1"),
            content_enc_alg: AlgorithmIdentifierOwned {
                oid: const_oid::ObjectIdentifier::new_unwrap("2.16.840.1.101.3.4.1.6"),
                parameters: Some(Any::from_der(&params.to_der().unwrap()).unwrap()),
            },
            encrypted_content: Some(octets(ciphertext)),
        },
        mac: octets(tag),
    };
    ContentInfo {
        content_type: const_oid::ObjectIdentifier::new_unwrap("1.2.840.113549.1.9.16.1.23"),
        content: Any::from_der(&data.to_der().unwrap()).unwrap(),
    }
    .to_der()
    .unwrap()
}

#[test]
fn auth_enveloped_aes_gcm_opens_and_a_tampered_one_does_not() {
    let raw = pkcs7_message(
        &head(),
        "authEnveloped-data",
        &auth_envelope(&bob().cert().clone(), INNER, false),
    );
    let opened = opened_by(&raw, &[bob()], &[]);
    assert_eq!(opened.encryption, Encryption::DecryptedAuthenticated);
    assert_eq!(text_of(&opened), "Inside the envelope.\n");
    assert_eq!(smime::recipients(&raw).unwrap().len(), 1);

    let raw = pkcs7_message(
        &head(),
        "authEnveloped-data",
        &auth_envelope(&bob().cert().clone(), INNER, true),
    );
    let opened = opened_by(&raw, &[bob()], &[]);
    let Encryption::Unreadable { why } = &opened.encryption else {
        panic!("{:?}", opened.encryption);
    };
    assert_eq!(why, &UnreadableReason::Integrity);
    assert!(why.to_string().contains("integrity"), "{why}");
}

#[test]
fn an_identity_round_trips_through_pkcs12_and_a_wrong_password_is_named() {
    let me = alice();
    let file = me.to_pkcs12("correct horse", &mut rng(3)).unwrap();
    let back = Identity::from_pkcs12(&file, "correct horse").unwrap();
    assert_eq!(back, me);
    assert_eq!(
        back.chain()[0],
        pki().intermediate.cert,
        "nearest issuer first"
    );
    assert_eq!(
        Identity::from_pkcs12(&file, "wrong").unwrap_err().kind(),
        &ErrorKind::WrongPassword
    );
    assert!(Identity::from_pkcs12(b"not a pfx", "x").is_err());
    // What the keyring keeps reads back as the same key.
    let pem = me.key().to_pkcs8_pem().unwrap();
    assert!(pem.starts_with("-----BEGIN PRIVATE KEY-----"));
    assert_eq!(smime::PrivateKey::from_pkcs8_pem(&pem).unwrap(), *me.key());
    assert!(!format!("{:?}", me.key()).contains(&pem[30..60]));
}

#[test]
fn a_key_that_is_not_the_certificates_is_refused() {
    let refused = Identity::new(bob().key().clone(), alice().cert().clone(), Vec::new());
    assert_eq!(refused.unwrap_err().kind(), &ErrorKind::KeyCertMismatch);
}

#[test]
fn certificates_read_from_pem_and_der_alike() {
    let pem = format!(
        "{}{}",
        alice().cert().clone().to_pem(),
        pki().root.cert.to_pem()
    );
    let read = smime::read_certs(pem.as_bytes()).unwrap();
    assert_eq!(read, vec![alice().cert().clone(), pki().root.cert.clone()]);
    assert_eq!(
        smime::read_certs(alice().cert().clone().as_der()).unwrap(),
        vec![alice().cert().clone()]
    );
}

#[test]
fn a_plain_message_carries_no_smime() {
    assert!(smime::open(&message(ALICE, BOB, DATE), &Keys::new(&[], &[], &[], now())).is_none());
}
