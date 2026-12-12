//! S/MIME from the user's side: identities imported and forgotten, drafts sent
//! signed and encrypted, protected mail opened when it is read — against a real store, with the
//! keyring a [`mail_core::Vault`] so the user's own is never touched, and every certificate and key
//! made by the throwaway authority in `email_crypto::testing::smime`.

use crate::sealed::{self, to};
use crate::smime_support;

use email_crypto::Coverage;
use email_crypto::mail_parser::MessageParser;
use email_crypto::smime::{self as cms_smime, Certificate, Options};
use mail_app::cli;
use mail_core::Arrival;
use mail_core::compose;
use mail_core::protect::Seal;
use mail_core::smime;
use mail_core::{SqliteStore, Store};
use mail_domain::signing::{SigningKeyId, SigningKeyRef, SigningSecret};
use mail_domain::*;
use mail_logic::protection::WithSecret;
use smime_support::*;
use std::sync::Arc;

use crate::store::acct_account;

/// The instant the fixtures are made at, on mailo's clock (`smime_support::now` is the same
/// instant on the standard library's).
fn now() -> jiff::Timestamp {
    jiff::Timestamp::try_from(smime_support::now()).unwrap()
}

const IDENTITY: IdentityId =
    IdentityId::from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000b2"));
const ME: &str = "me@example.test";
const BEA: &str = "bea@example.test";
const PASSWORD: &str = "p12 password";

/// The count of key changes is one for the whole process, and tests here assert how it moves, so
/// they run one at a time: each holds this for its length.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|held| held.into_inner())
}

fn seed(store: &SqliteStore) {
    mail_core::fixtures::seed::seed_account(store, acct_account(), ME);
    mail_core::fixtures::seed::seed_identity_for(store, IDENTITY, acct_account(), ME, Some("Me"));
}

fn seeded() -> (SqliteStore, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::in_memory(dir.path()).unwrap();
    seed(&store);
    (store, dir)
}

fn me() -> cms_smime::Identity {
    identity(pki(), &Person::new("Me", &[ME], 20, 2001))
}

fn bea() -> cms_smime::Identity {
    identity(pki(), &Person::new("Bea", &[BEA], 21, 2002))
}

/// The identity `seed` makes, as the composer holds it.
fn my_identity() -> Identity {
    Identity {
        id: IDENTITY,
        account: acct_account(),
        from: Address {
            name: Some("Me".to_owned()),
            email: ME.parse().unwrap(),
        },
        ..mail_domain::testing::identity()
    }
}

fn password() -> Option<String> {
    Some(PASSWORD.to_owned())
}

/// The user's identity imported from a PKCS#12 file, and the test root trusted, as a user of
/// this authority would have it.
fn with_identity() -> (Arc<SqliteStore>, tempfile::TempDir, mail_core::Vault) {
    let (store, dir) = seeded();
    let store = Arc::new(store);
    let secrets = mail_core::Vault::in_memory();
    let file = me().to_pkcs12(PASSWORD, &mut rng(1)).unwrap();
    smime::certs::import(&store, &secrets, &file, &password, now()).unwrap();
    trust_root(&store, &secrets);
    (store, dir, secrets)
}

fn trust_root(store: &SqliteStore, secrets: &mail_core::Vault) {
    smime::certs::import(
        store,
        secrets,
        pki().root.cert.to_pem().unwrap().as_bytes(),
        &|| None,
        now(),
    )
    .unwrap();
    smime::certs::trust(store, pki().root.cert.fingerprint(), KeyTrust::Verified).unwrap();
}

fn draft(store: &SqliteStore, mode: Option<Mode>, recipients: &[&str], bcc: &[&str]) -> Draft {
    sealed::draft(
        store,
        acct_account(),
        now(),
        |draft| draft.smime = mode,
        recipients,
        bcc,
    )
}

fn submissions(store: &SqliteStore) -> Vec<mail_core::OutboxEntry> {
    sealed::submissions(store, acct_account(), now())
}

/// The frozen bytes of the only queued submission.
fn frozen(store: &SqliteStore) -> Vec<u8> {
    sealed::frozen(store, acct_account(), now())
}

fn send(store: &SqliteStore, secrets: &mail_core::Vault, draft: DraftId) -> Result<String, String> {
    sealed::send(store, secrets, draft, now())
}

/// Bea's certificate, as `mailo smime import` of a certificate file keeps it.
fn import_bea(store: &SqliteStore, secrets: &mail_core::Vault) {
    smime::certs::import(
        store,
        secrets,
        bea().cert().clone().to_pem().unwrap().as_bytes(),
        &|| None,
        now(),
    )
    .unwrap();
}

/// Store `raw` as a message that arrived in the inbox, the way a sync does, and return it.
fn arrive(store: &SqliteStore, raw: Vec<u8>) -> Message {
    let assembly = mail_core::assemble(
        store,
        acct_account(),
        MailboxRef {
            account: acct_account(),
            path: "INBOX".to_owned(),
        },
        MailboxRole::Inbox,
        None,
        vec![Arrival {
            remote: RemoteRef::Pop {
                uidl: format!("{}", raw.len()),
            },
            raw,
        }],
        now(),
    )
    .unwrap();
    let id = assembly.ingest.messages[0].message.id;
    assembly.write(store, acct_account(), now()).unwrap();
    store.message(id).unwrap()
}

/// A message from Bea to the user, sealed by Bea's client.
/// What `from_bea` is asked to do to a message.
#[derive(Clone, Copy)]
enum Operation {
    Sign,
    Encrypt,
    SignAndEncrypt,
}

fn from_bea(operation: Operation, to_certs: &[Certificate], body: &[u8]) -> Vec<u8> {
    let options = Options::default().with_boundary_prefix("mailo");
    match operation {
        Operation::Sign => {
            cms_smime::sign(body, &bea(), smime_support::now(), &options, &mut rng(9))
        }
        Operation::Encrypt => {
            cms_smime::encrypt(body, to_certs, smime_support::now(), &options, &mut rng(9))
        }
        Operation::SignAndEncrypt => cms_smime::sign_and_encrypt(
            body,
            &bea(),
            to_certs,
            smime_support::now(),
            &options,
            &mut rng(9),
        ),
    }
    .unwrap()
}

mod identities {
    use super::*;

    #[test]
    fn an_imported_identity_keeps_its_key_in_the_keyring_and_its_certificate_in_the_store() {
        let _serial = serial();
        let (store, _dir) = seeded();
        let secrets = mail_core::Vault::in_memory();
        assert!(store.smime_certs().unwrap().is_empty());
        let file = me().to_pkcs12(PASSWORD, &mut rng(1)).unwrap();
        let imported = smime::certs::import(&store, &secrets, &file, &password, now()).unwrap();
        let mine = &imported[0].cert;
        assert_eq!(mine.fingerprint, me().cert().clone().fingerprint());
        assert_eq!(mine.source, CertSource::Identity);
        assert_eq!(mine.secret, SecretHeld::Held);
        assert_eq!(mine.emails, vec![ME]);
        assert_eq!(
            mine.chain,
            vec![
                pki().intermediate.cert.as_der().to_vec(),
                pki().root.cert.as_der().to_vec()
            ]
        );
        assert_eq!(
            smime::own_cert(&store, ME, now())
                .unwrap()
                .map(|c| c.fingerprint),
            Some(mine.fingerprint)
        );
        let held = secrets
            .signing_key(&SigningKeyRef {
                account: acct_account(),
                key: SigningKeyId::Smime(mine.fingerprint),
            })
            .unwrap();
        let SigningSecret::SmimeKey(pem) = held else {
            panic!("{held:?}");
        };
        assert_eq!(
            email_crypto::smime::PrivateKey::from_pkcs8_pem(&pem, &crate::limits()).unwrap(),
            me().key().clone()
        );
    }

    #[test]
    fn no_private_key_is_ever_written_to_the_database_file() {
        let _serial = serial();
        let dir = tempfile::tempdir().unwrap();
        let blobs = dir.path().join("blobs");
        std::fs::create_dir_all(&blobs).unwrap();
        let store = SqliteStore::open(dir.path().join("mail.db"), &blobs).unwrap();
        seed(&store);
        let secrets = mail_core::Vault::in_memory();
        let file = me().to_pkcs12(PASSWORD, &mut rng(1)).unwrap();
        smime::certs::import(&store, &secrets, &file, &password, now()).unwrap();
        drop(store);

        let mut bytes = Vec::new();
        for entry in std::fs::read_dir(dir.path()).unwrap() {
            let path = entry.unwrap().path();
            if path.is_file() {
                bytes.extend(std::fs::read(&path).unwrap());
            }
        }
        let key = me().key().clone().to_pkcs8_der().unwrap();
        let pem = me().key().clone().to_pkcs8_pem().unwrap();
        let inside = |needle: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
        assert!(!inside(&key[key.len() - 64..]), "PKCS#8 bytes on disk");
        assert!(!inside(&pem.as_bytes()[40..100]), "PEM text on disk");
        assert!(
            inside(me().cert().clone().as_der()),
            "the certificate is there, which proves the scan works"
        );
    }

    #[test]
    fn a_wrong_or_missing_password_and_a_stranger_identity_are_refused() {
        let _serial = serial();
        let (store, _dir) = seeded();
        let secrets = mail_core::Vault::in_memory();
        let file = me().to_pkcs12(PASSWORD, &mut rng(1)).unwrap();
        let wrong = smime::certs::import(&store, &secrets, &file, &|| Some("no".to_owned()), now())
            .unwrap_err();
        assert!(wrong.to_string().contains("password"), "{wrong}");
        let none = smime::certs::import(&store, &secrets, &file, &|| None, now()).unwrap_err();
        assert!(matches!(none, smime::SmimeError::NoPassword), "{none}");
        let theirs = bea().to_pkcs12(PASSWORD, &mut rng(2)).unwrap();
        let refused =
            smime::certs::import(&store, &secrets, &theirs, &password, now()).unwrap_err();
        assert!(
            matches!(refused, smime::SmimeError::NotYours { .. }),
            "{refused}"
        );
        assert!(store.smime_certs().unwrap().is_empty(), "nothing kept");
    }

    #[test]
    fn deleting_an_identity_needs_its_key_confirmed_and_takes_the_key_too() {
        let _serial = serial();
        let (store, _dir, secrets) = with_identity();
        let mine = smime::certs::find(&store, ME).unwrap();
        let entry = SigningKeyRef {
            account: acct_account(),
            key: SigningKeyId::Smime(mine.fingerprint),
        };
        let refused =
            smime::certs::delete(&store, &secrets, &mine, WithSecret::Refuse).unwrap_err();
        assert!(matches!(refused, smime::SmimeError::SecretWouldBeLost(_)));
        assert!(secrets.signing_key(&entry).is_ok());
        smime::certs::delete(&store, &secrets, &mine, WithSecret::Confirmed).unwrap();
        assert!(
            secrets.signing_key(&entry).is_err(),
            "the key is gone from the keyring"
        );
        assert_eq!(store.smime_cert(mine.fingerprint).unwrap(), None);
        // A correspondent's certificate, with no key, goes without confirmation.
        import_bea(&store, &secrets);
        let theirs = smime::certs::find(&store, BEA).unwrap();
        smime::certs::delete(&store, &secrets, &theirs, WithSecret::Refuse).unwrap();
    }

    #[test]
    fn export_prints_the_certificate_and_trust_moves_the_epoch() {
        let _serial = serial();
        let (store, _dir, secrets) = with_identity();
        let pem = smime::certs::export(&smime::certs::find(&store, ME).unwrap()).unwrap();
        assert_eq!(
            cms_smime::read_certs(pem.as_bytes(), &crate::limits()).unwrap(),
            vec![me().cert().clone()]
        );
        let before = smime::epoch();
        import_bea(&store, &secrets);
        let imported = smime::epoch();
        assert!(imported > before, "an import is a change");
        smime::certs::trust(
            &store,
            bea().cert().clone().fingerprint(),
            KeyTrust::Verified,
        )
        .unwrap();
        assert!(smime::epoch() > imported, "so is trusting one");
        assert_eq!(
            mail_core::pgp::epoch(),
            smime::epoch(),
            "one count for both"
        );
    }
}

mod sending {
    use super::*;

    #[test]
    fn a_signed_draft_leaves_as_multipart_signed_that_verifies() {
        let _serial = serial();
        let (store, _dir, secrets) = with_identity();
        let d = draft(&store, Some(Mode::Sign), &[BEA], &[]);
        send(&store, &secrets, d.id).unwrap();
        let raw = frozen(&store);
        let text = String::from_utf8_lossy(&raw);
        assert!(text.contains("multipart/signed"), "{text}");
        assert!(text.contains("application/pkcs7-signature"), "{text}");
        let opened = smime::open_bytes(&store, &secrets, &raw, now())
            .unwrap()
            .unwrap();
        assert_eq!(
            opened.verification,
            SmimeVerification::Good {
                signer: me().cert().clone().fingerprint(),
                coverage: Coverage::Whole
            }
        );
        let signer = opened.signer.unwrap();
        assert_eq!(signer.emails, vec![ME]);
    }

    #[test]
    fn an_encrypted_draft_opens_for_its_recipient_and_its_sent_copy_for_the_sender() {
        let _serial = serial();
        let (store, _dir, secrets) = with_identity();
        import_bea(&store, &secrets);
        let d = draft(&store, Some(Mode::SignAndEncrypt), &[BEA], &[]);
        send(&store, &secrets, d.id).unwrap();
        let raw = frozen(&store);
        assert!(
            !String::from_utf8_lossy(&raw).contains("usual place"),
            "the body is not in the clear"
        );
        // Bea's client.
        let parsed = MessageParser::default().parse(&raw).unwrap();
        let theirs = cms_smime::open(
            parsed.root(),
            &cms_smime::Keys::new(
                &[bea()],
                &[],
                &[pki().root.cert.clone()],
                smime_support::now(),
            ),
            &crate::limits(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(theirs.encryption, cms_smime::Encryption::Decrypted);
        assert!(matches!(
            theirs.verification,
            cms_smime::Verification::Good { .. }
        ));
        // The copy in Sent, opened here with the user's own key from the keyring.
        let mine = smime::open_bytes(&store, &secrets, &raw, now())
            .unwrap()
            .unwrap();
        assert_eq!(mine.encryption, SmimeEncryption::Decrypted);
        assert!(
            mine.shown.unwrap().text.unwrap().contains("usual place"),
            "readable"
        );
    }

    #[test]
    fn check_names_what_stands_in_the_way_and_send_queues_nothing() {
        let _serial = serial();
        type Case = (
            &'static str,
            Option<Mode>,
            &'static [&'static str],
            &'static [&'static str],
        );
        const CASES: &[Case] = &[
            (
                "certificate to encrypt to for bea@example.test",
                Some(Mode::Encrypt),
                &[BEA],
                &[],
            ),
            (
                "cannot have Bcc",
                Some(Mode::Encrypt),
                &[BEA],
                &["hidden@example.test"],
            ),
        ];
        let (store, _dir, secrets) = with_identity();
        let identity = my_identity();
        for (said, mode, recipients, bcc) in CASES {
            let d = draft(&store, *mode, recipients, bcc);
            let refused = smime::Smime::check(&store, &d, &identity, now()).unwrap_err();
            assert!(refused.to_string().contains(said), "{said}: {refused}");
            let sent = send(&store, &secrets, d.id).unwrap_err();
            assert!(sent.contains(said), "{said}: {sent}");
            assert!(submissions(&store).is_empty(), "{said}: nothing queued");
        }
        // Signing needs the user's own certificate.
        let (bare, _dir2) = seeded();
        let d = draft(&bare, Some(Mode::Sign), &[BEA], &[]);
        let refused = smime::Smime::check(&bare, &d, &identity, now()).unwrap_err();
        assert!(
            matches!(refused, smime::SmimeError::NoOwnCert(_)),
            "{refused}"
        );
    }

    #[test]
    fn check_names_what_stands_in_the_way_of_each_ask() {
        let _serial = serial();
        let (store, _dir, _secrets) = with_identity();
        let identity = my_identity();
        let check = |mode, to: &[&str], bcc: &[&str]| {
            smime::Smime::check(&store, &draft(&store, mode, to, bcc), &identity, now())
        };

        // Nothing asked, or only OpenPGP asked: not this scheme's business.
        assert!(check(None, &[BEA], &[]).is_ok());
        let mut pgp_only = draft(&store, None, &[BEA], &[]);
        pgp_only.openpgp = Some(Mode::Sign);
        assert!(smime::Smime::check(&store, &pgp_only, &identity, now()).is_ok());

        // Both asked.
        let mut both = draft(&store, Some(Mode::Sign), &[BEA], &[]);
        both.openpgp = Some(Mode::Sign);
        assert!(matches!(
            smime::Smime::check(&store, &both, &identity, now()),
            Err(smime::SmimeError::BothProtections)
        ));

        // No certificate of the sender's own.
        let (bare, _dir2) = seeded();
        let unkeyed = draft(&bare, Some(Mode::Sign), &[BEA], &[]);
        assert!(matches!(
            smime::Smime::check(&bare, &unkeyed, &identity, now()),
            Err(smime::SmimeError::NoOwnCert(address)) if address == ME
        ));

        // Bcc with encryption, and not with signing alone.
        assert!(matches!(
            check(Some(Mode::SignAndEncrypt), &[BEA], &["blind@example.test"]),
            Err(smime::SmimeError::BlindRecipients(blind)) if blind == ["blind@example.test"]
        ));
        assert!(check(Some(Mode::Sign), &[BEA], &["blind@example.test"]).is_ok());

        // A recipient with no certificate.
        assert!(matches!(
            check(Some(Mode::Encrypt), &[BEA], &[]),
            Err(smime::SmimeError::NoCertFor(missing)) if missing == [BEA]
        ));

        // Every recipient certified.
        import_bea(&store, &_secrets);
        assert!(check(Some(Mode::Encrypt), &[BEA], &[]).is_ok());
        assert!(check(Some(Mode::SignAndEncrypt), &[BEA], &[]).is_ok());
        assert!(check(Some(Mode::Sign), &[BEA], &[]).is_ok());
    }

    #[test]
    fn a_draft_asking_both_openpgp_and_smime_is_refused_at_check_and_at_send() {
        let _serial = serial();
        let (store, _dir, secrets) = with_identity();
        mail_core::pgp::keys::generate(&store, &secrets, ME, now()).unwrap();
        let mut d = draft(&store, Some(Mode::Sign), &[BEA], &[]);
        d.openpgp = Some(Mode::Sign);
        compose::save(&store, &d).unwrap();
        let identity = my_identity();
        assert!(matches!(
            smime::Smime::check(&store, &d, &identity, now()),
            Err(smime::SmimeError::BothProtections)
        ));
        assert!(matches!(
            mail_core::pgp::OpenPgp::check(&store, &d, &identity, now()),
            Err(mail_core::pgp::PgpError::BothProtections)
        ));
        let refused = compose::send_with(
            &store,
            &secrets,
            &mail_logic::protection::no_passphrase,
            d.id,
            now(),
        )
        .unwrap_err();
        assert!(
            matches!(
                refused,
                compose::SendError::Smime(smime::SmimeError::BothProtections)
            ),
            "{refused}"
        );
        assert!(submissions(&store).is_empty());
    }

    /// The flags that ask for S/MIME are parsed with the other compose flags, in the CLI tests.
    #[test]
    fn a_new_smime_message_says_what_stands_in_the_way() {
        let _serial = serial();
        let (store, _dir) = seeded();
        let said = cli::compose::composed(
            &compose::new_sealed_message(
                &store,
                None,
                [&to(&[BEA]), &[], &[]],
                "hi",
                "body",
                (ReceiptRequest::Unrequested, None, Some(Mode::Encrypt)),
                now(),
            )
            .unwrap(),
        );
        assert!(said.contains("encrypted with S/MIME"), "{said}");
        assert!(said.contains("no current S/MIME certificate"), "{said}");
    }
}

mod reading {
    use super::*;

    fn text_search(store: &SqliteStore, word: &str) -> usize {
        store
            .threads(
                &Query {
                    filter: Filter::Text(TextMatch::Contains(word.to_owned())),
                    sort: Sort {
                        property: Property::Date,
                        dir: SortDir::Desc,
                    },
                    page: PageReq {
                        after: None,
                        limit: 50,
                    },
                },
                now(),
            )
            .unwrap()
            .items
            .len()
    }

    const BODY: &[u8] = b"From: Bea <bea@example.test>\r\nTo: me@example.test\r\n\
        Subject: Plans\r\nDate: Thu, 24 Sep 2026 10:00:00 +0000\r\nMessage-ID: <b1@example.test>\r\n\
        MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n\
        --b\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nThe map is attached.\r\n\
        --b\r\nContent-Type: application/octet-stream; name=\"map.bin\"\r\n\
        Content-Disposition: attachment; filename=\"map.bin\"\r\n\
        Content-Transfer-Encoding: base64\r\n\r\nAAECAwQFBgc=\r\n--b--\r\n";

    #[test]
    fn a_signed_message_arriving_teaches_its_senders_certificate_once() {
        let _serial = serial();
        let (store, _dir, secrets) = with_identity();
        assert!(smime::cert_for(&store, BEA, now()).unwrap().is_none());
        let before = smime::epoch();
        arrive(&store, from_bea(Operation::Sign, &[], BODY));
        let learnt = smime::certs::find(&store, BEA).unwrap();
        assert_eq!(learnt.source, CertSource::Received);
        assert_eq!(learnt.fingerprint, bea().cert().clone().fingerprint());
        assert!(smime::epoch() > before, "a new certificate is a change");
        // Seen again, the same certificate changes nothing.
        let again = smime::epoch();
        let second = String::from_utf8(BODY.to_vec())
            .unwrap()
            .replace("<b1@example.test>", "<b2@example.test>");
        arrive(&store, from_bea(Operation::Sign, &[], second.as_bytes()));
        assert_eq!(smime::epoch(), again);
        // And the user can now answer encrypted.
        let d = draft(&store, Some(Mode::Encrypt), &[BEA], &[]);
        send(&store, &secrets, d.id).unwrap();
    }

    #[test]
    fn a_signature_from_someone_the_certificate_does_not_name_teaches_nothing() {
        let _serial = serial();
        let (store, _dir, _secrets) = with_identity();
        let forged = String::from_utf8(BODY.to_vec()).unwrap().replace(
            "From: Bea <bea@example.test>",
            "From: Eve <eve@example.test>",
        );
        arrive(&store, from_bea(Operation::Sign, &[], forged.as_bytes()));
        assert!(store.smime_certs_for(BEA).unwrap().is_empty());
        assert!(
            store
                .smime_certs_for("eve@example.test")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn an_encrypted_message_opens_with_its_attachment_readable_and_is_never_stored_decrypted() {
        let _serial = serial();
        let (store, dir, secrets) = with_identity();
        let message = arrive(
            &store,
            from_bea(Operation::SignAndEncrypt, &[me().cert().clone()], BODY),
        );
        let opened = smime::open_message(&store, &secrets, &message, now())
            .unwrap()
            .unwrap();
        assert_eq!(opened.encryption, SmimeEncryption::Decrypted);
        assert_eq!(
            opened.verification,
            SmimeVerification::Good {
                signer: bea().cert().clone().fingerprint(),
                coverage: Coverage::Whole,
            }
        );
        let said = cli::smime::describe(&opened);
        assert!(said.contains("S/MIME encrypted; decrypted"), "{said}");
        assert!(
            said.contains("good S/MIME signature by bea@example.test"),
            "{said}"
        );
        // The attachment, from the decrypted message: the stored one is ciphertext.
        let map = mail_core::attach::opened_attachment(opened.shown.as_ref().unwrap(), 0).unwrap();
        assert_eq!(map.name, "map.bin");
        assert_eq!(map.bytes, vec![0, 1, 2, 3, 4, 5, 6, 7]);
        assert!(mail_core::attach::opened_attachment(opened.shown.as_ref().unwrap(), 1).is_err());
        let saved = mail_core::attach::save_opened(&map, dir.path()).unwrap();
        assert_eq!(std::fs::read(saved).unwrap(), map.bytes);
        // Nothing decrypted reached the index: the subject, outside, is found; the body is not.
        assert_eq!(text_search(&store, "Plans"), 1);
        assert_eq!(text_search(&store, "attached"), 0);
    }

    /// CBC proves nothing about the text it decrypts to: one changed block, and a remote image
    /// in the message could carry the rest of it away (EFAIL). So whatever the reader's settings,
    /// such a body loads nothing remote; a message that was not encrypted is left to them.
    #[test]
    fn a_body_decrypted_without_authentication_loads_nothing_remote() {
        let _serial = serial();
        let (store, _dir, secrets) = with_identity();
        let html = |id: &str| {
            format!(
                "From: Bea <bea@example.test>\r\nTo: me@example.test\r\nSubject: Look\r\n\
                 Date: Thu, 24 Sep 2026 10:00:00 +0000\r\nMessage-ID: <{id}@example.test>\r\n\
                 MIME-Version: 1.0\r\nContent-Type: text/html; charset=utf-8\r\n\r\n\
                 <p>Hi</p><img src=\"https://images.example.test/a.png\">\r\n"
            )
            .into_bytes()
        };
        let looks = mail_core::message::Looks::new();
        let sealed = arrive(
            &store,
            from_bea(
                Operation::SignAndEncrypt,
                &[me().cert().clone()],
                &html("sealed"),
            ),
        );
        let signed = arrive(&store, from_bea(Operation::Sign, &[], &html("signed")));
        // Not yet opened: the reader may be about to find it decrypted, so nothing remote yet.
        assert!(!looks.opened_may_load_remote(&sealed));
        assert!(looks.opened_may_load_remote(&signed));
        for message in [&sealed, &signed] {
            let _ = looks.sealed(&store, &secrets, message.id, message.body.raw(), now());
        }
        assert!(!looks.opened_may_load_remote(&sealed));
        assert!(looks.opened_may_load_remote(&signed));
    }

    #[test]
    fn mail_encrypted_to_someone_else_says_so_and_the_cli_shows_the_status() {
        let _serial = serial();
        let (store, _dir, secrets) = with_identity();
        let message = arrive(
            &store,
            from_bea(Operation::Encrypt, &[bea().cert().clone()], BODY),
        );
        let opened = smime::open_message(&store, &secrets, &message, now())
            .unwrap()
            .unwrap();
        assert!(matches!(
            opened.encryption,
            SmimeEncryption::CannotDecrypt { .. }
        ));
        assert!(opened.shown.is_none());
        let command = cli::smime::parse(&["show".into(), message.id.to_string()]).unwrap();
        let said = cli::smime::run(&store, &secrets, &|| None, &command, now()).unwrap();
        assert!(said.contains("hold no key for"), "{said}");
    }
}

mod command_line {
    use super::*;

    #[test]
    fn the_smime_verbs_parse_as_the_usage_says() {
        let _serial = serial();
        let fp = me().cert().clone().fingerprint();
        let cases: Vec<(Vec<&str>, cli::smime::SmimeCommand)> = vec![
            (vec!["list"], cli::smime::SmimeCommand::List),
            (
                vec!["import", "me.p12"],
                cli::smime::SmimeCommand::Import {
                    path: "me.p12".into(),
                },
            ),
            (
                vec!["export", ME],
                cli::smime::SmimeCommand::Export {
                    named: ME.to_owned(),
                },
            ),
            (
                vec!["delete", ME, "--with-secret"],
                cli::smime::SmimeCommand::Delete {
                    named: ME.to_owned(),
                    with_secret: WithSecret::Confirmed,
                },
            ),
        ];
        for (args, expected) in cases {
            let owned: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
            assert_eq!(cli::smime::parse(&owned).unwrap(), expected, "{args:?}");
        }
        let trust = cli::smime::parse(&["untrust".into(), fp.to_string()]).unwrap();
        assert_eq!(
            trust,
            cli::smime::SmimeCommand::Trust {
                fingerprint: fp,
                trust: KeyTrust::Unverified
            }
        );
        assert!(cli::smime::parse(&["trust".into(), "abc".into()]).is_err());
        assert!(cli::smime::parse(&["delete".into(), ME.into(), "--force".into()]).is_err());
        assert!(matches!(
            cli::parse(&["smime".into(), "list".into()]).unwrap(),
            cli::Command::Smime(cli::smime::SmimeCommand::List)
        ));
    }

    #[test]
    fn list_says_whose_each_certificate_is() {
        let _serial = serial();
        let (store, _dir, secrets) = with_identity();
        import_bea(&store, &secrets);
        let said = cli::run(
            &crate::cli_mail::mail_at(&store, now()),
            &cli::Command::Smime(cli::smime::SmimeCommand::List),
        )
        .unwrap();
        assert!(said.contains("your identity") && said.contains("private key in keyring"));
        assert!(said.contains(BEA) && said.contains("imported"));
        assert!(said.contains("trusted by you"), "the root: {said}");
    }
}
