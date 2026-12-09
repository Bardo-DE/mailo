//! The shape of the public API: what crosses threads, what prints nothing secret, what is bounded,
//! and that each of `sign`, `encrypt` and `sign_and_encrypt` makes something `open` reads back.

use email_crypto::openpgp::{self, autocrypt, wkd};
use email_crypto::smime::{self, Identity};
use email_crypto::testing::smime::{DATE, Person, identity, message, now, pki, rng};
use email_crypto::{Coverage, Error, ErrorKind, Limit, Limits, Passphrase, vmc};
use rand::SeedableRng;
use rand::rngs::StdRng;

const ALICE: &str = "alice@example.test";
const BOB: &str = "bob@example.test";

fn assert_send_sync<T: Send + Sync>() {}

#[test]
fn the_public_types_cross_threads() {
    assert_send_sync::<Error>();
    assert_send_sync::<ErrorKind>();
    assert_send_sync::<Limits>();
    assert_send_sync::<Passphrase>();
    assert_send_sync::<Coverage>();
    assert_send_sync::<openpgp::PublicKey>();
    assert_send_sync::<openpgp::SecretKey>();
    assert_send_sync::<openpgp::Key>();
    assert_send_sync::<openpgp::Unlocking>();
    assert_send_sync::<openpgp::Keys>();
    assert_send_sync::<openpgp::Opened>();
    assert_send_sync::<openpgp::Verification>();
    assert_send_sync::<openpgp::Encryption>();
    assert_send_sync::<openpgp::Fingerprint>();
    assert_send_sync::<openpgp::KeyId>();
    assert_send_sync::<openpgp::Options<'static>>();
    assert_send_sync::<autocrypt::Header>();
    assert_send_sync::<wkd::Urls>();
    assert_send_sync::<smime::Certificate>();
    assert_send_sync::<smime::Fingerprint>();
    assert_send_sync::<smime::Identity>();
    assert_send_sync::<smime::PrivateKey>();
    assert_send_sync::<smime::Keys<'static>>();
    assert_send_sync::<smime::Options<'static>>();
    assert_send_sync::<smime::Opened>();
    assert_send_sync::<smime::Signer>();
    assert_send_sync::<smime::RecipientId>();
    assert_send_sync::<smime::Verification>();
    assert_send_sync::<smime::Encryption>();
    assert_send_sync::<vmc::Error>();
}

#[test]
fn an_error_is_a_std_error_with_a_kind_to_branch_on() {
    let e = smime::Certificate::from_der(b"not a certificate").unwrap_err();
    assert_eq!(e.kind(), &ErrorKind::Malformed(email_crypto::Format::Smime));
    let boxed: Box<dyn std::error::Error + Send + Sync> = Box::new(e);
    assert!(boxed.to_string().contains("S/MIME"), "{boxed}");
}

fn alice() -> Identity {
    identity(pki(), &Person::new("Alice", &[ALICE], 10, 1001))
}

fn bob() -> Identity {
    identity(pki(), &Person::new("Bob", &[BOB], 11, 1002))
}

#[test]
fn secrets_print_nothing_of_themselves() {
    let secret = "correct horse battery staple";
    let passphrase = Passphrase::from(secret);
    assert_eq!(format!("{passphrase:?}"), "Passphrase(<redacted>)");

    let me = alice();
    let pem = me.key().to_pkcs8_pem().unwrap();
    let body = pem.lines().nth(1).unwrap();
    for text in [
        format!("{me:?}"),
        format!("{:?}", me.key()),
        format!("{me:#?}"),
    ] {
        assert!(!text.contains(&body[..24]), "{text}");
    }
    assert!(format!("{:?}", me.key()).contains("redacted"));

    let key = openpgp::generate(
        "Ada <ada@example.test>",
        now(),
        &mut StdRng::seed_from_u64(1),
    )
    .unwrap();
    let locked = key
        .with_passphrase(secret, &mut StdRng::seed_from_u64(2))
        .unwrap();
    let unlocking = openpgp::Unlocking::new(locked.clone(), secret);
    let keys = openpgp::Keys::new(Vec::new(), vec![unlocking.clone()]);
    for text in [
        format!("{locked:?}"),
        format!("{unlocking:?}"),
        format!("{keys:#?}"),
    ] {
        assert!(!text.contains(secret), "{text}");
        assert!(!text.contains("BEGIN PGP"), "{text}");
    }
}

#[test]
fn a_pkcs12_file_asking_for_too_much_work_is_refused_before_the_work() {
    let file = alice().to_pkcs12("pw", &mut rng(3)).unwrap();
    // The file asks for 100,000 iterations of key derivation, which the default allows.
    assert!(Identity::from_pkcs12(&file, "pw").is_ok());
    let mut limits = Limits::default();
    limits.max_kdf_iterations = 50_000;
    let refused = Identity::from_pkcs12_with(&file, "pw", &limits).unwrap_err();
    assert_eq!(
        refused.kind(),
        &ErrorKind::LimitExceeded(Limit::KdfIterations)
    );
    // Not the password's fault: the same refusal for a wrong password, since no key was derived.
    let refused = Identity::from_pkcs12_with(&file, "wrong", &limits).unwrap_err();
    assert_eq!(
        refused.kind(),
        &ErrorKind::LimitExceeded(Limit::KdfIterations)
    );
}

#[test]
fn inputs_past_a_limit_are_refused_not_read() {
    let signed = smime::sign(
        &message(ALICE, BOB, DATE),
        &alice(),
        now(),
        &smime::Options::default(),
        &mut rng(1),
    )
    .unwrap();
    let anchors = [pki().root.cert.clone()];
    let keys = smime::Keys::new(&[], &[], &anchors, now());
    assert!(
        smime::open_with(&signed, &keys, &Limits::default())
            .unwrap()
            .is_some()
    );

    let mut small = Limits::default();
    small.max_input = signed.len() - 1;
    let refused = smime::open_with(&signed, &keys, &small).unwrap_err();
    assert_eq!(refused.kind(), &ErrorKind::LimitExceeded(Limit::Input));
    // `open` has no way to say so: past the default it reports no S/MIME at all.
    let mut one_part = Limits::default();
    one_part.max_parts = 1;
    let refused = smime::open_with(&signed, &keys, &one_part).unwrap_err();
    assert_eq!(refused.kind(), &ErrorKind::LimitExceeded(Limit::Parts));
    let mut two_parts = Limits::default();
    two_parts.max_parts = 2;
    assert!(
        smime::open_with(&signed, &keys, &two_parts)
            .unwrap()
            .is_some()
    );

    // The same of a signed OpenPGP message.
    let key = openpgp::generate(
        "Ada <ada@example.test>",
        now(),
        &mut StdRng::seed_from_u64(4),
    )
    .unwrap();
    let signer = openpgp::Unlocking::new(key.clone(), "");
    let pgp = openpgp::sign(
        &message(ALICE, BOB, DATE),
        &signer,
        now(),
        &openpgp::Options::default(),
        &mut StdRng::seed_from_u64(5),
    )
    .unwrap();
    let keys = openpgp::Keys::new(vec![key.public()], Vec::new());
    assert!(
        openpgp::open_with(&pgp, &keys, &Limits::default())
            .unwrap()
            .is_some()
    );
    let refused = openpgp::open_with(&pgp, &keys, &one_part).unwrap_err();
    assert_eq!(refused.kind(), &ErrorKind::LimitExceeded(Limit::Parts));
    let mut small = Limits::default();
    small.max_input = pgp.len() - 1;
    let refused = openpgp::open_with(&pgp, &keys, &small).unwrap_err();
    assert_eq!(refused.kind(), &ErrorKind::LimitExceeded(Limit::Input));

    // Key and certificate files.
    let pair = [key.public().to_bytes(), key.public().to_bytes()].concat();
    let mut one_item = Limits::default();
    one_item.max_items = 1;
    assert_eq!(
        openpgp::read_keys_with(&pair, &Limits::default())
            .unwrap()
            .len(),
        2
    );
    let refused = openpgp::read_keys_with(&pair, &one_item).unwrap_err();
    assert_eq!(refused.kind(), &ErrorKind::LimitExceeded(Limit::Items));
    let pem = format!("{}{}", alice().cert().to_pem(), pki().root.cert.to_pem());
    let refused = smime::read_certs_with(pem.as_bytes(), &one_item).unwrap_err();
    assert_eq!(refused.kind(), &ErrorKind::LimitExceeded(Limit::Items));
    // An RSA key outside the allowed sizes is refused when the certificate is read.
    let mut big_only = Limits::default();
    big_only.rsa_bits = (4096, 8192);
    let refused =
        smime::read_certs_with(alice().cert().to_pem().as_bytes(), &big_only).unwrap_err();
    assert_eq!(refused.kind(), &ErrorKind::LimitExceeded(Limit::RsaBits));
}

#[test]
fn smime_sign_encrypt_and_sign_and_encrypt_each_open_again() {
    let (alice, bob) = (alice(), bob());
    let raw = message(ALICE, BOB, DATE);
    let options = smime::Options::default();
    let anchors = [pki().root.cert.clone()];
    let to = [bob.cert().clone(), alice.cert().clone()];

    let signed = smime::sign(&raw, &alice, now(), &options, &mut rng(1)).unwrap();
    let opened = smime::open(&signed, &smime::Keys::new(&[], &[], &anchors, now())).unwrap();
    assert!(matches!(
        opened.verification,
        smime::Verification::Good {
            coverage: Coverage::Whole,
            ..
        }
    ));
    assert_eq!(opened.encryption, smime::Encryption::NotEncrypted);

    let sealed = smime::encrypt(&raw, &to, &mut rng(2)).unwrap();
    let identities = [bob.clone()];
    let opened = smime::open(
        &sealed,
        &smime::Keys::new(&identities, &[], &anchors, now()),
    )
    .unwrap();
    assert!(matches!(
        opened.encryption,
        smime::Encryption::Decrypted | smime::Encryption::DecryptedAuthenticated
    ));
    assert_eq!(opened.verification, smime::Verification::NoSignature);
    assert!(smime::recipients(&sealed).is_some_and(|ids| ids.len() == 2));

    let both = smime::sign_and_encrypt(&raw, &alice, &to, now(), &options, &mut rng(3)).unwrap();
    let opened = smime::open(&both, &smime::Keys::new(&identities, &[], &anchors, now())).unwrap();
    assert!(matches!(
        opened.encryption,
        smime::Encryption::Decrypted | smime::Encryption::DecryptedAuthenticated
    ));
    assert!(matches!(
        opened.verification,
        smime::Verification::Good { .. }
    ));

    // Nobody to encrypt to is refused by kind.
    let refused = smime::encrypt(&raw, &[], &mut rng(4)).unwrap_err();
    assert_eq!(refused.kind(), &ErrorKind::NoRecipients);
}

#[test]
fn openpgp_sign_encrypt_and_sign_and_encrypt_each_open_again() {
    let at = now();
    let mut seed = StdRng::seed_from_u64(9);
    let me = openpgp::generate("Me <alice@example.test>", at, &mut seed).unwrap();
    let bea = openpgp::generate("Bea <bob@example.test>", at, &mut seed).unwrap();
    let signer = openpgp::Unlocking::new(me.clone(), "");
    let reader = openpgp::Unlocking::new(bea.clone(), "");
    let raw = message(ALICE, BOB, DATE);
    let options = openpgp::Options::default();
    let to = [bea.public(), me.public()];
    let verifying = openpgp::Keys::new(vec![me.public()], vec![reader.clone()]);

    let signed = openpgp::sign(&raw, &signer, at, &options, &mut seed).unwrap();
    let opened = openpgp::open(&signed, &verifying).unwrap();
    assert_eq!(
        opened.verification,
        openpgp::Verification::Good {
            signer: me.fingerprint(),
            coverage: Coverage::Whole
        }
    );
    assert_eq!(opened.encryption, openpgp::Encryption::NotEncrypted);

    let sealed = openpgp::encrypt(&raw, &to, at, &options, &mut seed).unwrap();
    let opened = openpgp::open(&sealed, &verifying).unwrap();
    assert_eq!(opened.encryption, openpgp::Encryption::Decrypted);
    assert_eq!(opened.verification, openpgp::Verification::NoSignature);
    assert!(openpgp::recipients(&sealed).is_some_and(|ids| !ids.is_empty()));

    let both = openpgp::sign_and_encrypt(&raw, &signer, &to, at, &options, &mut seed).unwrap();
    let opened = openpgp::open(&both, &verifying).unwrap();
    assert_eq!(opened.encryption, openpgp::Encryption::Decrypted);
    assert!(matches!(
        opened.verification,
        openpgp::Verification::Good { .. }
    ));

    let refused = openpgp::encrypt(&raw, &[], at, &options, &mut seed).unwrap_err();
    assert_eq!(refused.kind(), &ErrorKind::NoRecipients);
}

#[test]
fn the_protected_headers_are_a_documented_default_with_an_override() {
    let at = now();
    let mut seed = StdRng::seed_from_u64(11);
    let me = openpgp::generate("Me <alice@example.test>", at, &mut seed).unwrap();
    let reader = openpgp::Unlocking::new(me.clone(), "");
    let raw = message(ALICE, BOB, DATE);
    let keys = openpgp::Keys::new(Vec::new(), vec![reader]);
    assert!(openpgp::PROTECTED_HEADERS.contains(&"Subject"));

    let default = openpgp::encrypt(
        &raw,
        &[me.public()],
        at,
        &openpgp::Options::default(),
        &mut seed,
    )
    .unwrap();
    let opened = openpgp::open(&default, &keys).unwrap();
    assert!(String::from_utf8_lossy(&opened.message).contains("Subject: The plan"));

    // With only `From` protected, the subject is not carried inside, so the reader sees the
    // `...` that went out on the wire.
    let only_from = openpgp::Options::default().with_protected_headers(&["From"]);
    let narrow = openpgp::encrypt(&raw, &[me.public()], at, &only_from, &mut seed).unwrap();
    let opened = openpgp::open(&narrow, &keys).unwrap();
    assert!(!String::from_utf8_lossy(&opened.message).contains("Subject: The plan"));
}

#[test]
fn verdicts_and_reasons_print_as_plain_words() {
    use email_crypto::openpgp::KeyId;
    assert_eq!(autocrypt::PreferEncrypt::Mutual.to_string(), "mutual");
    assert_eq!(
        autocrypt::PreferEncrypt::NoPreference.to_string(),
        "nopreference"
    );
    assert_eq!(Coverage::Whole.to_string(), "the whole message");
    assert_eq!(
        openpgp::Verification::NoSignature.to_string(),
        "no signature"
    );
    let id = KeyId::from([0xAB; 8]);
    assert_eq!(
        openpgp::Verification::UnknownKey {
            issuer: id,
            coverage: Coverage::Part
        }
        .to_string(),
        "signed by unknown key ABABABABABABABAB, covering only part of the message"
    );
    assert_eq!(
        openpgp::Encryption::Unreadable {
            why: openpgp::UnreadableReason::Content
        }
        .to_string(),
        "encrypted, and unreadable: the content failed its integrity check: damaged or tampered with"
    );
    assert_eq!(smime::Encryption::NotEncrypted.to_string(), "not encrypted");
}
