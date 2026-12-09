//! OpenPGP through the whole mail path: keys made and read back, messages written out as a mail
//! client writes them, sealed as PGP/MIME, and opened and parsed as a reader would.
//!
//! No fixture keys are checked in: each test makes its own with a seeded generator, so the keys
//! are the same on every run and nothing secret sits in the repository pretending to be test data.

use crate::read::parse;
use email_crypto::openpgp::autocrypt::{self, Header, PreferEncrypt};
use email_crypto::openpgp::{
    self, Encryption, Key, Keys, Options, PublicKey, SecretKey, Unlocking, Verification, wkd,
};
use email_crypto::{Coverage, ErrorKind, Result, Rng};
use email_headers::date::replace as restamp;
use jiff::Timestamp;
use rand::SeedableRng;
use rand::rngs::StdRng;

fn at() -> Timestamp {
    jiff::civil::date(2026, 9, 24)
        .at(17, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp()
}

fn rng(seed: u64) -> StdRng {
    StdRng::seed_from_u64(seed)
}

fn built(subject: &str, text: &str) -> Vec<u8> {
    format!(
        "From: Me <me@example.test>\r\nTo: bea@example.test\r\nSubject: {subject}\r\n\
         Date: Thu, 24 Sep 2026 17:00:00 +0000\r\nMessage-ID: <built@example.test>\r\n\
         MIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\
         Content-Transfer-Encoding: 7bit\r\n\r\n{text}\r\n"
    )
    .into_bytes()
}

fn key(name: &str, seed: u64) -> SecretKey {
    openpgp::generate(
        &format!("{name} <{name}@example.test>"),
        at(),
        &mut rng(seed),
    )
    .unwrap()
}

fn open_key(key: &SecretKey) -> Unlocking {
    Unlocking::new(key.clone(), "")
}

/// Keys that check signatures by `signer` and decrypt nothing.
fn verifying(signer: &SecretKey) -> Keys {
    Keys::new(vec![signer.public()], Vec::new())
}

/// Keys that decrypt with `reader`'s and check no signature.
fn decrypting(reader: &SecretKey) -> Keys {
    Keys::new(Vec::new(), vec![open_key(reader)])
}

/// What a test asks of the three sending functions: which one, and what it is given.
#[derive(Clone, Copy)]
enum Op {
    Sign,
    Encrypt,
    SignAndEncrypt,
}

struct Sealing<'a> {
    op: Op,
    signer: Option<&'a Unlocking>,
    to: &'a [PublicKey],
    gossip: &'a [Header],
}

fn sealing<'a>(op: Op, signer: Option<&'a Unlocking>, to: &'a [PublicKey]) -> Sealing<'a> {
    Sealing {
        op,
        signer,
        to,
        gossip: &[],
    }
}

/// The sending function `how` names. A test that asks to sign with no signer does not compile
/// in the real API; here it is a panic, which is what such a test would be.
fn seal(frozen: &[u8], how: &Sealing<'_>, rng: &mut impl Rng) -> Result<Vec<u8>> {
    let options = Options::default()
        .with_boundary_prefix("mailo")
        .with_gossip(how.gossip);
    match (how.op, how.signer) {
        (Op::Sign, Some(signer)) => openpgp::sign(frozen, signer, at(), &options, rng),
        (Op::Encrypt, _) => openpgp::encrypt(frozen, how.to, at(), &options, rng),
        (Op::SignAndEncrypt, Some(signer)) => {
            openpgp::sign_and_encrypt(frozen, signer, how.to, at(), &options, rng)
        }
        (_, None) => panic!("a test asked to sign with no signer"),
    }
}

fn text_of(message: &[u8]) -> String {
    parse(message).unwrap().text.unwrap_or_default()
}

#[test]
fn a_generated_key_exports_and_imports_as_itself() {
    let mine = key("me", 1);
    assert!(!mine.is_locked());
    let public = mine.public();
    assert_eq!(public.emails(), vec!["me@example.test"]);
    assert!(
        public.can_encrypt_at(at()),
        "the Curve25519 subkey is for encryption"
    );
    assert_eq!(public.key_ids().len(), 2, "a primary key and one subkey");

    let armored = public.to_armored_string().unwrap();
    assert!(armored.starts_with("-----BEGIN PGP PUBLIC KEY BLOCK-----"));
    match openpgp::read_keys(armored.as_bytes()).unwrap().as_slice() {
        [Key::Public(back)] => assert_eq!(back.fingerprint(), mine.fingerprint()),
        other => panic!("{other:?}"),
    }
    let secret = mine.to_armored_string().unwrap();
    assert!(secret.starts_with("-----BEGIN PGP PRIVATE KEY BLOCK-----"));
    assert_eq!(
        SecretKey::from_armored_str(&secret).unwrap().fingerprint(),
        mine.fingerprint()
    );
    // The binary form the store keeps reads back to the same key.
    assert_eq!(PublicKey::from_bytes(&public.to_bytes()).unwrap(), public);
    assert_eq!(public.fingerprint(), mine.fingerprint());
    assert_eq!(public.key_ids()[0], mine.fingerprint().key_id());
    assert!(!public.to_bytes().is_empty());
}

#[test]
fn a_keyring_file_of_several_blocks_reads_every_key() {
    let (a, b) = (key("a", 2), key("b", 3));
    let file = format!(
        "exported by hand\n{}\n{}",
        a.public().to_armored_string().unwrap(),
        b.to_armored_string().unwrap()
    );
    let keys = openpgp::read_keys(file.as_bytes()).unwrap();
    assert_eq!(keys.len(), 2);
    assert!(matches!(&keys[0], Key::Public(k) if k.fingerprint() == a.fingerprint()));
    assert!(matches!(&keys[1], Key::Secret(k) if k.fingerprint() == b.fingerprint()));
    // The binary keyring GnuPG writes is the same keys without the armor.
    let binary = [a.public().to_bytes(), b.public().to_bytes()].concat();
    assert_eq!(openpgp::read_keys(&binary).unwrap().len(), 2);
    assert!(openpgp::read_keys(b"not a key").is_err());
}

#[test]
fn a_passphrase_locks_a_key_and_only_the_right_one_opens_it() {
    let locked = key("me", 4)
        .with_passphrase("correct horse", &mut rng(5))
        .unwrap();
    assert!(locked.is_locked());
    assert!(locked.unlocks_with(&"correct horse".into()));
    assert!(!locked.unlocks_with(&"wrong".into()));
    assert!(!locked.unlocks_with(&"".into()));
}

#[test]
fn a_signed_message_is_pgp_mime_with_the_content_as_its_first_part() {
    let me = key("me", 6);
    let signer = open_key(&me);
    let sealed = seal(
        &built("Lunch", "see you at noon"),
        &sealing(Op::Sign, Some(&signer), &[]),
        &mut rng(7),
    )
    .unwrap();
    let text = String::from_utf8(sealed.clone()).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    assert!(
        head.contains("Subject: Lunch"),
        "the subject stays readable: {head}"
    );
    assert!(head.contains(
        "Content-Type: multipart/signed; micalg=pgp-sha256;\r\n protocol=\"application/pgp-signature\"; boundary=\""
    ));
    assert_eq!(
        head.matches("Content-Type:").count(),
        1,
        "one type, the multipart's"
    );
    assert_eq!(head.matches("MIME-Version:").count(), 1);
    // RFC 3156 §5: the first part is the content with its own type, the second the signature.
    let parts: Vec<&str> = body.split("\r\n--mailo-pgp-").skip(1).collect();
    assert_eq!(parts.len(), 3, "two parts and the closing boundary: {body}");
    assert!(
        parts[0].contains("Content-Type: text/plain"),
        "{}",
        parts[0]
    );
    assert!(parts[0].contains("see you at noon"));
    assert!(parts[1].contains("Content-Type: application/pgp-signature"));
    assert!(parts[1].contains("-----BEGIN PGP SIGNATURE-----"));

    let opened = openpgp::open(&sealed, &verifying(&me)).unwrap();
    assert_eq!(opened.encryption, Encryption::NotEncrypted);
    assert_eq!(
        opened.verification,
        Verification::Good {
            signer: me.fingerprint(),
            coverage: Coverage::Whole,
        }
    );
    assert_eq!(text_of(&opened.message).trim_end(), "see you at noon");
    // The signature part is not shown as an attachment of the opened message.
    assert_eq!(parse(&opened.message).unwrap().attachments, 0);
}

#[test]
fn restamping_the_date_after_signing_leaves_the_signature_good() {
    // The order the outbox runs them in: signed when Send is pressed, `Date` replaced as the
    // message leaves. The signature covers the content entity only, so the
    // header may change under it.
    let me = key("me", 8);
    let signer = open_key(&me);
    let sealed = seal(
        &built("Later", "scheduled"),
        &sealing(Op::Sign, Some(&signer), &[]),
        &mut rng(9),
    )
    .unwrap();
    let leaving = jiff::civil::date(2026, 9, 25)
        .at(9, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp();
    let stamped = restamp(&sealed, leaving);
    assert_ne!(stamped, sealed, "the restamp changed the bytes");
    assert_eq!(parse(&stamped).unwrap().date, Some(leaving));
    let opened = openpgp::open(&stamped, &verifying(&me)).unwrap();
    assert!(
        matches!(opened.verification, Verification::Good { signer, .. } if signer == me.fingerprint()),
        "{:?}",
        opened.verification
    );
}

#[test]
fn a_changed_signed_body_is_a_bad_signature() {
    let me = key("me", 10);
    let signer = open_key(&me);
    let sealed = seal(
        &built("Pay", "send 10 to account 1"),
        &sealing(Op::Sign, Some(&signer), &[]),
        &mut rng(11),
    )
    .unwrap();
    let tampered = String::from_utf8(sealed)
        .unwrap()
        .replace("send 10 to account 1", "send 99 to account 7")
        .into_bytes();
    let opened = openpgp::open(&tampered, &verifying(&me)).unwrap();
    assert_eq!(
        opened.verification,
        Verification::Bad {
            coverage: Coverage::Whole
        }
    );
}

#[test]
fn a_signature_by_a_key_not_held_names_the_key() {
    let stranger = key("stranger", 12);
    let signer = open_key(&stranger);
    let sealed = seal(
        &built("Hello", "who am I"),
        &sealing(Op::Sign, Some(&signer), &[]),
        &mut rng(13),
    )
    .unwrap();
    let opened = openpgp::open(&sealed, &verifying(&key("someone-else", 14))).unwrap();
    assert_eq!(
        opened.verification,
        Verification::UnknownKey {
            issuer: stranger.fingerprint().key_id(),
            coverage: Coverage::Whole,
        }
    );
}

#[test]
fn an_encrypted_message_round_trips_through_build_and_parse_with_its_subject_protected() {
    let (me, bea) = (key("me", 15), key("bea", 16));
    let signer = open_key(&me);
    let to = [bea.public(), me.public()];
    let sealed = seal(
        &built("Secret plans", "meet at the usual place"),
        &sealing(Op::SignAndEncrypt, Some(&signer), &to),
        &mut rng(17),
    )
    .unwrap();

    // What a sync would store and index: nothing of the content, and not the subject.
    let outside = parse(&sealed).unwrap();
    assert_eq!(outside.subject, "...");
    let wire = String::from_utf8_lossy(&sealed);
    assert!(!wire.contains("meet at the usual place"));
    assert!(!wire.contains("Secret plans"));
    assert!(wire.contains("protocol=\"application/pgp-encrypted\""));
    assert!(wire.contains("Version: 1"));

    // Both the recipient and the sender (the Sent copy) can read it.
    for reader in [&bea, &me] {
        let keys = Keys::new(vec![me.public()], vec![open_key(reader)]);
        let recipients = openpgp::recipients(&sealed).unwrap();
        assert!(
            reader
                .public()
                .key_ids()
                .iter()
                .any(|id| recipients.contains(id)),
            "encrypted to each key's subkey"
        );
        let opened = openpgp::open(&sealed, &keys).unwrap();
        assert_eq!(opened.encryption, Encryption::Decrypted);
        assert!(
            matches!(opened.verification, Verification::Good { signer, coverage: Coverage::Whole, .. } if signer == me.fingerprint()),
            "{:?}",
            opened.verification
        );
        let inside = parse(&opened.message).unwrap();
        assert_eq!(
            inside.subject, "Secret plans",
            "the protected subject replaces `...`"
        );
        assert_eq!(inside.text.unwrap().trim_end(), "meet at the usual place");
        assert_eq!(inside.to.len(), 1);
        assert_eq!(inside.to[0], "bea@example.test");
    }
}

#[test]
fn encrypted_only_to_someone_else_says_so_and_names_their_keys() {
    let (me, other) = (key("me", 18), key("other", 19));
    let to = [other.public()];
    let sealed = seal(
        &built("Not yours", "private"),
        &sealing(Op::Encrypt, None, &to),
        &mut rng(20),
    )
    .unwrap();
    let opened = openpgp::open(&sealed, &decrypting(&me)).unwrap();
    let Encryption::CannotDecrypt { to } = &opened.encryption else {
        panic!("{:?}", opened.encryption);
    };
    assert!(to.iter().all(|id| other.public().key_ids().contains(id)));
    assert!(!to.is_empty());
    assert_eq!(opened.message, sealed, "nothing is shown but what arrived");
}

#[test]
fn a_locked_key_needs_its_passphrase_to_decrypt() {
    let mine = key("me", 21).with_passphrase("pw", &mut rng(22)).unwrap();
    let to = [mine.public()];
    let sealed = seal(
        &built("Locked", "behind a passphrase"),
        &sealing(Op::Encrypt, None, &to),
        &mut rng(23),
    )
    .unwrap();
    let with = |passphrase: &str| {
        openpgp::open(
            &sealed,
            &Keys::new(Vec::new(), vec![Unlocking::new(mine.clone(), passphrase)]),
        )
        .unwrap()
    };
    for wrong in ["", "nope"] {
        assert_eq!(
            with(wrong).encryption,
            Encryption::Locked {
                key: mine.fingerprint()
            },
            "{wrong:?}"
        );
    }
    let opened = with("pw");
    assert_eq!(opened.encryption, Encryption::Decrypted);
    assert_eq!(text_of(&opened.message).trim_end(), "behind a passphrase");

    // Signing with it is refused up front without the passphrase, naming the key.
    let signer = Unlocking::new(mine.clone(), "");
    let refused = seal(
        &built("x", "y"),
        &sealing(Op::Sign, Some(&signer), &[]),
        &mut rng(24),
    );
    assert_eq!(
        refused.unwrap_err().kind(),
        &ErrorKind::KeyLocked {
            fingerprint: mine.fingerprint().to_string()
        }
    );
}

#[test]
fn a_signed_part_beside_an_unsigned_footer_covers_only_part() {
    // A mailing list wraps the signed message and appends its footer as a second part.
    let me = key("me", 25);
    let signer = open_key(&me);
    let sealed = seal(
        &built("List post", "signed words"),
        &sealing(Op::Sign, Some(&signer), &[]),
        &mut rng(26),
    )
    .unwrap();
    let text = String::from_utf8(sealed).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    let signed_type: String = head
        .split("\r\n")
        .skip_while(|line| !line.starts_with("Content-Type:"))
        .take_while(|line| line.starts_with("Content-Type:") || line.starts_with(' '))
        .collect::<Vec<_>>()
        .join("\r\n");
    let outer: String = head
        .split("\r\n")
        .filter(|line| {
            !line.starts_with("Content-Type:")
                && !line.starts_with(' ')
                && !line.starts_with("MIME")
        })
        .collect::<Vec<_>>()
        .join("\r\n");
    let wrapped = format!(
        "{outer}\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"list\"\r\n\r\n\
         --list\r\n{signed_type}\r\n\r\n{body}\r\n--list\r\nContent-Type: text/plain\r\n\r\n\
         To unsubscribe, write to the list.\r\n--list--\r\n"
    );
    let opened = openpgp::open(wrapped.as_bytes(), &verifying(&me)).unwrap();
    assert!(
        matches!(
            opened.verification,
            Verification::Good {
                coverage: Coverage::Part,
                ..
            }
        ),
        "{:?}",
        opened.verification
    );
}

#[test]
fn a_plain_message_carries_no_openpgp() {
    assert_eq!(openpgp::open(&built("Hi", "plain"), &Keys::default()), None);
    assert_eq!(openpgp::recipients(&built("Hi", "plain")), None);
}

#[test]
fn inline_pgp_in_a_plain_text_body_is_read() {
    let me = key("me", 27);
    // An armored OpenPGP message in a text/plain body: take the armor our own PGP/MIME builder
    // made and put it inline, as older clients send it.
    let to = [me.public()];
    let sealed = seal(
        &built("Inline", "hidden words"),
        &sealing(Op::Encrypt, None, &to),
        &mut rng(28),
    )
    .unwrap();
    let text = String::from_utf8(sealed).unwrap();
    let start = text.find("-----BEGIN PGP MESSAGE-----").unwrap();
    let end = text.find("-----END PGP MESSAGE-----").unwrap() + "-----END PGP MESSAGE-----".len();
    let armor = &text[start..end];
    let inline = format!(
        "From: me@example.test\r\nTo: me@example.test\r\nSubject: inline\r\n\
         Content-Type: text/plain; charset=us-ascii\r\n\r\n{armor}\r\n"
    );
    let opened = openpgp::open(inline.as_bytes(), &decrypting(&me)).unwrap();
    assert_eq!(opened.encryption, Encryption::Decrypted);
    assert!(text_of(&opened.message).contains("hidden words"));
    assert_eq!(
        openpgp::recipients(inline.as_bytes()).map(|ids| ids.is_empty()),
        Some(false)
    );
}

#[test]
fn an_autocrypt_header_is_written_and_read_back_under_the_specs_rules() {
    let me = key("me", 29).public();
    let header = Header::new("me@example.test", PreferEncrypt::Mutual, me.clone());
    let field = header.to_field();
    let text = String::from_utf8(field.clone()).unwrap();
    assert!(
        text.starts_with("Autocrypt: addr=me@example.test; prefer-encrypt=mutual; keydata=\r\n ")
    );
    assert!(text.lines().all(|line| line.len() <= 78), "folded: {text}");

    let with = autocrypt::with_field(&built("Hi", "hello"), &field);
    let found = Header::from_message(&with, "Me@Example.TEST").unwrap();
    assert_eq!(found.key.fingerprint(), me.fingerprint());
    assert_eq!(found.prefer_encrypt, PreferEncrypt::Mutual);
    assert_eq!(found.addr, "me@example.test");
    assert_eq!(
        parse(&with).unwrap().text.unwrap().trim_end(),
        "hello",
        "the body is untouched"
    );

    // From someone else: a header for another address speaks for nobody.
    assert_eq!(Header::from_message(&with, "mallory@example.test"), None);
    // Two headers: ambiguous, so neither.
    let twice = autocrypt::with_field(&with, &field);
    assert_eq!(Header::from_message(&twice, "me@example.test"), None);
    // An unknown critical attribute makes it unusable; an underscore one is ignored.
    let critical = String::from_utf8(field.clone())
        .unwrap()
        .replace("prefer-encrypt=mutual", "future=1");
    assert_eq!(
        Header::from_message(
            &autocrypt::with_field(&built("Hi", "x"), critical.as_bytes()),
            "me@example.test"
        ),
        None
    );
    let optional = String::from_utf8(field)
        .unwrap()
        .replace("prefer-encrypt=mutual", "_future=1");
    let read = Header::from_message(
        &autocrypt::with_field(&built("Hi", "x"), optional.as_bytes()),
        "me@example.test",
    )
    .unwrap();
    assert_eq!(read.prefer_encrypt, PreferEncrypt::NoPreference);
}

#[test]
fn gossip_travels_inside_the_encryption_and_is_taken_off_what_is_shown() {
    let (me, bea, cara) = (key("me", 30), key("bea", 31), key("cara", 32));
    let signer = open_key(&me);
    let to = [bea.public(), cara.public(), me.public()];
    let gossip = [
        Header::new(
            "bea@example.test",
            PreferEncrypt::NoPreference,
            bea.public(),
        ),
        Header::new(
            "cara@example.test",
            PreferEncrypt::NoPreference,
            cara.public(),
        ),
    ];
    let sealed = seal(
        &built("Group", "to both of you"),
        &Sealing {
            op: Op::SignAndEncrypt,
            signer: Some(&signer),
            to: &to,
            gossip: &gossip,
        },
        &mut rng(33),
    )
    .unwrap();
    assert!(
        !String::from_utf8_lossy(&sealed).contains("Autocrypt-Gossip"),
        "never outside"
    );
    let opened = openpgp::open(&sealed, &decrypting(&bea)).unwrap();
    let gossiped: Vec<(&str, _)> = opened
        .gossip
        .iter()
        .map(|g| (g.addr.as_str(), g.key.fingerprint()))
        .collect();
    assert_eq!(
        gossiped,
        vec![
            ("bea@example.test", bea.fingerprint()),
            ("cara@example.test", cara.fingerprint())
        ]
    );
    assert!(!String::from_utf8_lossy(&opened.message).contains("Autocrypt-Gossip"));
}

#[test]
fn a_directory_answer_yields_only_the_key_for_the_address_asked() {
    let (joe, other) = (key("joe", 34), key("other", 35));
    let answer = [other.public().to_bytes(), joe.public().to_bytes()].concat();
    let found = wkd::key_for_address(&answer, "Joe@Example.TEST").unwrap();
    assert_eq!(found.fingerprint(), joe.fingerprint());
    assert_eq!(
        wkd::key_for_address(&other.public().to_bytes(), "joe@example.test"),
        None
    );
    assert_eq!(
        wkd::key_for_address(b"<html>not found</html>", "joe@example.test"),
        None
    );
}

#[test]
fn encrypting_needs_a_key_to_encrypt_to() {
    let refused = openpgp::encrypt(
        &built("x", "y"),
        &[],
        at(),
        &Options::default(),
        &mut rng(36),
    );
    assert_eq!(refused.unwrap_err().kind(), &ErrorKind::NoRecipients);
}
