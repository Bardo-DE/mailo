//! OpenPGP from the user's side: keys made and moved, drafts sent signed and
//! encrypted, protected mail opened when it is read — against a real store, with the keyring a
//! [`mail_core::Vault`] so the user's own is never touched.

use crate::sealed::{self, to};
use crate::store::acct_account;
use email_crypto::Coverage;
use email_crypto::mail_parser::MessageParser;
use email_crypto::openpgp::autocrypt::Header;
use email_crypto::openpgp::{self, Fingerprint, Keys, Options, PublicKey, SecretKey, Unlocking};
use jiff::Timestamp;
use mail_app::cli;
use mail_core::Arrival;
use mail_core::compose;
use mail_core::pgp;
use mail_core::protect::Seal;
use mail_core::{SqliteStore, Store};
use mail_domain::signing::{SigningKeyId, SigningKeyRef, SigningSecret};
use mail_domain::*;
use rand::SeedableRng;
use std::sync::Arc;
use std::time::SystemTime;

const IDENTITY: IdentityId =
    IdentityId::from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000b1"));
const ME: &str = "me@example.test";
const BEA: &str = "bea@example.test";

/// `now`, on the standard library's clock, which is the one `email_crypto` reads.
fn crypto_now() -> SystemTime {
    SystemTime::from(now())
}

fn now() -> Timestamp {
    jiff::civil::date(2026, 9, 24)
        .at(17, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp()
}

fn seed(store: &SqliteStore) {
    mail_core::fixtures::seed::seed_account(store, acct_account(), ME);
    mail_core::fixtures::seed::seed_identity_for(store, IDENTITY, acct_account(), ME, Some("Me"));
}

/// A store with one account that can send, as `me@example.test`.
fn seeded() -> (SqliteStore, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let store = SqliteStore::in_memory(dir.path()).unwrap();
    seed(&store);
    (store, dir)
}

/// The same, with a key of the user's own already made.
fn with_key() -> (
    Arc<SqliteStore>,
    tempfile::TempDir,
    mail_core::Vault,
    PgpKey,
) {
    let (store, dir) = seeded();
    let store = Arc::new(store);
    let secrets = mail_core::Vault::in_memory();
    let key = pgp::keys::generate(&store, &secrets, ME, now()).unwrap();
    (store, dir, secrets, key)
}

/// A correspondent's key, made outside this client.
fn someone_elses(address: &str, seed: u64) -> SecretKey {
    openpgp::generate(
        &format!("Them <{address}>"),
        crypto_now(),
        &mut rand::rngs::StdRng::seed_from_u64(seed),
    )
    .unwrap()
}

fn draft(store: &SqliteStore, openpgp: Option<Mode>, recipients: &[&str], bcc: &[&str]) -> Draft {
    sealed::draft(
        store,
        acct_account(),
        now(),
        |draft| draft.openpgp = openpgp,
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

/// Import `key`'s public half, as `mailo pgp import` would.
fn import_public(store: &SqliteStore, secrets: &mail_core::Vault, key: &SecretKey) {
    let armored = key.public().to_armored_string().unwrap();
    pgp::keys::import(store, secrets, armored.as_bytes(), now()).unwrap();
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

mod keys {
    use super::*;

    #[test]
    fn a_generated_key_keeps_its_secret_in_the_keyring_and_its_public_half_in_the_store() {
        let (store, _dir) = seeded();
        let secrets = mail_core::Vault::in_memory();
        assert!(store.pgp_keys().unwrap().is_empty());
        let key = pgp::keys::generate(&store, &secrets, ME, now()).unwrap();
        assert_eq!(key.source, KeySource::Generated);
        assert_eq!(key.secret, SecretHeld::Held);
        assert_eq!(key.emails, vec![ME]);
        assert_eq!(key.user_ids, vec!["Me <me@example.test>"]);
        assert_eq!(store.pgp_keys().unwrap(), vec![key.clone()]);
        let held = secrets
            .signing_key(&SigningKeyRef {
                account: acct_account(),
                key: SigningKeyId::OpenPgp(key.fingerprint),
            })
            .unwrap();
        assert!(matches!(held, SigningSecret::OpenPgp(armored) if armored.contains("PRIVATE KEY")));
        assert_eq!(pgp::own_key(&store, ME).unwrap(), Some(key));
    }

    #[test]
    fn an_identity_with_a_key_is_not_given_a_second_and_a_stranger_gets_none() {
        let (store, _dir, secrets, key) = with_key();
        let again = pgp::keys::generate(&store, &secrets, "ME@example.test", now()).unwrap_err();
        assert!(
            matches!(again, pgp::PgpError::AlreadyHasKey { fingerprint, .. } if fingerprint == key.fingerprint)
        );
        assert!(matches!(
            pgp::keys::generate(&store, &secrets, "stranger@example.test", now()),
            Err(pgp::PgpError::NoIdentity(_))
        ));
        assert_eq!(store.pgp_keys().unwrap().len(), 1);
    }

    #[test]
    fn an_exported_key_imports_into_another_client_as_itself() {
        let (store, _dir, secrets, key) = with_key();
        let public = cli::pgp::run(
            &store,
            &secrets,
            &cli::pgp::parse(&["export".to_owned(), ME.to_owned()]).unwrap(),
            now(),
        )
        .unwrap();
        assert!(public.starts_with("-----BEGIN PGP PUBLIC KEY BLOCK-----"));
        let secret = cli::pgp::run(
            &store,
            &secrets,
            &cli::pgp::parse(&[
                "export".to_owned(),
                key.fingerprint.to_string(),
                "--secret".to_owned(),
            ])
            .unwrap(),
            now(),
        )
        .unwrap();
        assert!(
            secret.starts_with("WARNING: this is the SECRET half"),
            "{secret}"
        );
        assert!(secret.contains("-----BEGIN PGP PRIVATE KEY BLOCK-----"));

        // A second client, the same person: the public key alone, then the secret too.
        let (other, _dir2) = seeded();
        let other_secrets = mail_core::Vault::in_memory();
        let imported = pgp::keys::import(&other, &other_secrets, public.as_bytes(), now()).unwrap();
        assert_eq!(imported.len(), 1);
        assert_eq!(imported[0].key.fingerprint, key.fingerprint);
        assert_eq!(imported[0].key.secret, SecretHeld::Absent);
        assert_eq!(imported[0].secret, None);
        // The warning above the armor does not stop the file importing.
        let imported = pgp::keys::import(&other, &other_secrets, secret.as_bytes(), now()).unwrap();
        assert_eq!(imported[0].secret, Some(pgp::Lock::Open));
        let kept = other.pgp_key(key.fingerprint).unwrap().unwrap();
        assert_eq!(kept.secret, SecretHeld::Held);
        assert_eq!(kept.source, KeySource::Imported);
    }

    #[test]
    fn a_secret_key_for_none_of_the_users_addresses_is_refused() {
        let (store, _dir) = seeded();
        let secrets = mail_core::Vault::in_memory();
        let theirs = someone_elses(BEA, 1).to_armored_string().unwrap();
        assert!(matches!(
            pgp::keys::import(&store, &secrets, theirs.as_bytes(), now()),
            Err(pgp::PgpError::NotYours { .. })
        ));
        assert!(store.pgp_keys().unwrap().is_empty());
    }

    #[test]
    fn deleting_a_key_whose_secret_is_held_needs_saying_so() {
        let (store, _dir, secrets, key) = with_key();
        let refused = pgp::keys::delete(
            &store,
            &secrets,
            &key,
            mail_logic::protection::WithSecret::Refuse,
        );
        assert!(
            matches!(refused, Err(pgp::PgpError::SecretWouldBeLost(f)) if f == key.fingerprint)
        );
        assert!(
            store.pgp_key(key.fingerprint).unwrap().is_some(),
            "still there"
        );
        pgp::keys::delete(
            &store,
            &secrets,
            &key,
            mail_logic::protection::WithSecret::Confirmed,
        )
        .unwrap();
        assert!(store.pgp_key(key.fingerprint).unwrap().is_none());
        assert!(
            mail_core::fixtures::secret_key(&secrets, acct_account(), key.fingerprint).is_err()
        );

        // A correspondent's key needs no confirmation: nothing is lost that cannot be fetched again.
        let bea = someone_elses(BEA, 2);
        import_public(&store, &secrets, &bea);
        let theirs = store.pgp_key(bea.fingerprint()).unwrap().unwrap();
        pgp::keys::delete(
            &store,
            &secrets,
            &theirs,
            mail_logic::protection::WithSecret::Refuse,
        )
        .unwrap();
        assert!(store.pgp_keys().unwrap().is_empty());
    }

    #[test]
    fn verify_marks_a_key_as_checked_by_the_user() {
        let (store, _dir, secrets, _) = with_key();
        let bea = someone_elses(BEA, 3);
        import_public(&store, &secrets, &bea);
        let before = store.pgp_key(bea.fingerprint()).unwrap().unwrap().trust;
        let said = cli::pgp::run(
            &store,
            &secrets,
            &cli::pgp::parse(&["verify".to_owned(), bea.fingerprint().to_string()]).unwrap(),
            now(),
        )
        .unwrap();
        assert!(said.contains("marked"));
        assert_eq!(before, KeyTrust::Unverified);
        assert_eq!(
            store.pgp_key(bea.fingerprint()).unwrap().unwrap().trust,
            KeyTrust::Verified
        );
        let listing = cli::pgp::run(&store, &secrets, &cli::pgp::PgpCommand::Keys, now()).unwrap();
        assert!(listing.contains("verified") && listing.contains(BEA) && listing.contains("yours"));
    }

    #[test]
    fn no_secret_key_is_ever_written_to_the_database_file() {
        // A database on disk, as the application keeps it, WAL and all.
        let dir = tempfile::tempdir().unwrap();
        let blobs = dir.path().join("blobs");
        std::fs::create_dir_all(&blobs).unwrap();
        let store = SqliteStore::open(dir.path().join("mail.db"), &blobs).unwrap();
        seed(&store);
        let secrets = mail_core::Vault::in_memory();
        let generated = pgp::keys::generate(&store, &secrets, ME, now()).unwrap();
        // And a secret imported with a passphrase, for the address of a second identity.
        mail_core::fixtures::seed::seed_identity(
            &store,
            &Identity {
                id: IdentityId::generate(),
                account: acct_account(),
                from: Address {
                    name: None,
                    email: "alias@example.test".parse().unwrap(),
                },
                reply_to: None,
                signature: None,
                default: IsDefault::Alternate,
            },
        );
        let locked = someone_elses("alias@example.test", 4)
            .with_passphrase("pw", &mut rand::rngs::StdRng::seed_from_u64(5))
            .unwrap();
        pgp::keys::import(
            &store,
            &secrets,
            locked.to_armored_string().unwrap().as_bytes(),
            now(),
        )
        .unwrap();
        drop(store);

        let mut bytes = Vec::new();
        for entry in std::fs::read_dir(dir.path()).unwrap() {
            let path = entry.unwrap().path();
            if path.is_file() {
                bytes.extend(std::fs::read(&path).unwrap());
            }
        }
        for entry in std::fs::read_dir(&blobs).unwrap() {
            let path = entry.unwrap().path();
            if path.is_file() {
                bytes.extend(std::fs::read(&path).unwrap());
            }
        }
        let contains = |needle: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
        // The scan reads what the store wrote: the public key is there to be found.
        let public = PublicKey::from_bytes(&generated.key, &crate::limits())
            .unwrap()
            .to_bytes()
            .unwrap();
        assert!(contains(&public[..64]), "the public key is in the database");
        assert!(!contains(b"PRIVATE KEY"), "no armored secret key");
        let secret =
            mail_core::fixtures::secret_key(&secrets, acct_account(), generated.fingerprint)
                .unwrap()
                .to_armored_string()
                .unwrap();
        for line in secret.lines().filter(|l| l.len() > 40) {
            assert!(
                !contains(line.as_bytes()),
                "a line of the secret key's armor: {line}"
            );
        }
    }
}

mod sending {
    use super::*;

    #[test]
    fn a_signed_send_freezes_pgp_mime_and_still_verifies_after_the_date_is_restamped() {
        let (store, _dir, secrets, key) = with_key();
        let draft = draft(&store, Some(Mode::Sign), &[BEA], &[]);
        send(&store, &secrets, draft.id).unwrap();
        let sealed = frozen(&store);
        let text = String::from_utf8_lossy(&sealed);
        assert!(text.contains("Content-Type: multipart/signed; micalg=pgp-sha256"));
        assert!(
            text.contains("Subject: Secret plans"),
            "signing does not hide the subject"
        );

        // The outbox rewrites `Date` as the message leaves; the signature must survive it.
        let leaving = jiff::civil::date(2026, 9, 25)
            .at(9, 0, 0, 0)
            .to_zoned(jiff::tz::TimeZone::UTC)
            .unwrap()
            .timestamp();
        let stamped = email_headers::date::replace(&sealed, SystemTime::from(leaving));
        assert_eq!(
            mail_domain::mime::parse(&stamped).unwrap().date,
            Some(leaving)
        );
        let cert = PublicKey::from_bytes(&key.key, &crate::limits()).unwrap();
        let parsed = MessageParser::default().parse(&stamped).unwrap();
        let opened = openpgp::open(
            parsed.root(),
            &Keys::new(vec![cert], Vec::new(), crypto_now()),
            &crate::limits(),
        )
        .unwrap()
        .unwrap();
        assert!(
            matches!(opened.verification, openpgp::Verification::Good { signer, coverage: email_crypto::Coverage::Whole, .. } if signer == key.fingerprint),
            "{:?}",
            opened.verification
        );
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

    #[test]
    fn check_names_what_stands_in_the_way_of_each_ask() {
        let (store, _dir, secrets, _) = with_key();
        import_public(&store, &secrets, &someone_elses(BEA, 11));
        let identity = my_identity();
        let check = |mode, to: &[&str], bcc: &[&str]| {
            pgp::OpenPgp::check(&store, &draft(&store, mode, to, bcc), &identity, now())
        };

        // Nothing asked, or only S/MIME asked: not this scheme's business.
        assert!(check(None, &["cara@example.test"], &[]).is_ok());
        let mut smime_only = draft(&store, None, &[BEA], &[]);
        smime_only.smime = Some(Mode::Sign);
        assert!(pgp::OpenPgp::check(&store, &smime_only, &identity, now()).is_ok());

        // Both asked.
        let mut both = draft(&store, Some(Mode::Sign), &[BEA], &[]);
        both.smime = Some(Mode::Sign);
        assert!(matches!(
            pgp::OpenPgp::check(&store, &both, &identity, now()),
            Err(pgp::PgpError::BothProtections)
        ));

        // No key of the sender's own.
        let (bare, _dir2) = seeded();
        let unkeyed = draft(&bare, Some(Mode::Sign), &[BEA], &[]);
        assert!(matches!(
            pgp::OpenPgp::check(&bare, &unkeyed, &identity, now()),
            Err(pgp::PgpError::NoOwnKey(address)) if address == ME
        ));

        // Bcc with encryption, and not with signing alone.
        assert!(matches!(
            check(Some(Mode::SignAndEncrypt), &[BEA], &["blind@example.test"]),
            Err(pgp::PgpError::BlindRecipients(blind)) if blind == ["blind@example.test"]
        ));
        assert!(check(Some(Mode::Sign), &[BEA], &["blind@example.test"]).is_ok());

        // A recipient with no key, named alone.
        assert!(matches!(
            check(Some(Mode::Encrypt), &[BEA, "cara@example.test"], &[]),
            Err(pgp::PgpError::NoKeyFor(missing)) if missing == ["cara@example.test"]
        ));

        // Every recipient keyed.
        assert!(check(Some(Mode::Encrypt), &[BEA], &[]).is_ok());
        assert!(check(Some(Mode::SignAndEncrypt), &[BEA], &[]).is_ok());
        assert!(check(Some(Mode::Sign), &[BEA], &[]).is_ok());
    }

    #[test]
    fn plain_mail_from_an_identity_with_a_key_carries_its_autocrypt_header() {
        let (store, _dir) = seeded();
        let secrets = mail_core::Vault::in_memory();
        let before = draft(&store, None, &[BEA], &[]);
        send(&store, &secrets, before.id).unwrap();
        assert!(!String::from_utf8_lossy(&frozen(&store)).contains("Autocrypt:"));
        mail_core::fixtures::seed::clear_outbox(&store);

        let key = pgp::keys::generate(&store, &secrets, ME, now()).unwrap();
        let after = draft(&store, None, &[BEA], &[]);
        send(&store, &secrets, after.id).unwrap();
        let sent = frozen(&store);
        let parsed = MessageParser::default().parse(&sent).unwrap();
        let header = Header::from_message(parsed.root().headers(), ME, &crate::limits())
            .expect("an Autocrypt header for the sender");
        assert_eq!(header.key.fingerprint(), key.fingerprint);
        assert_eq!(
            mail_domain::mime::parse(&sent)
                .unwrap()
                .text
                .unwrap()
                .trim_end(),
            "meet at the usual place",
            "not signed or encrypted: only the header was added"
        );
    }

    #[test]
    fn an_encrypted_send_to_someone_with_no_key_is_refused_by_name_and_nothing_is_queued() {
        let (store, _dir, secrets, _) = with_key();
        let bea = someone_elses(BEA, 6);
        import_public(&store, &secrets, &bea);
        let draft = draft(
            &store,
            Some(Mode::Encrypt),
            &[BEA, "cara@example.test", "dee@example.test"],
            &[],
        );
        let refused = send(&store, &secrets, draft.id).unwrap_err();
        assert!(
            refused.contains("cara@example.test, dee@example.test"),
            "{refused}"
        );
        assert!(!refused.contains(BEA), "bea has a key: {refused}");
        assert!(submissions(&store).is_empty(), "nothing went to the outbox");
        assert_eq!(store.draft(draft.id).unwrap().state, SendState::Editing);
    }

    #[test]
    fn an_encrypted_message_cannot_have_blind_recipients() {
        let (store, _dir, secrets, _) = with_key();
        for (address, seed) in [(BEA, 7), ("blind@example.test", 8)] {
            import_public(&store, &secrets, &someone_elses(address, seed));
        }
        let draft = draft(
            &store,
            Some(Mode::SignAndEncrypt),
            &[BEA],
            &["blind@example.test"],
        );
        let refused = send(&store, &secrets, draft.id).unwrap_err();
        assert!(
            refused.contains("Bcc") && refused.contains("blind@example.test"),
            "{refused}"
        );
        assert!(submissions(&store).is_empty());

        // Signing alone names no keys, so a blind copy is fine.
        let signed = super::draft(&store, Some(Mode::Sign), &[BEA], &["blind@example.test"]);
        send(&store, &secrets, signed.id).unwrap();
        assert_eq!(submissions(&store).len(), 1);
    }

    #[test]
    fn an_encrypted_send_reaches_the_recipient_and_the_senders_own_copy_reads_back() {
        let (store, _dir, secrets, key) = with_key();
        let (bea, cara) = (
            someone_elses(BEA, 9),
            someone_elses("cara@example.test", 10),
        );
        import_public(&store, &secrets, &bea);
        import_public(&store, &secrets, &cara);
        let draft = draft(
            &store,
            Some(Mode::SignAndEncrypt),
            &[BEA, "cara@example.test"],
            &[],
        );
        let said = send(&store, &secrets, draft.id).unwrap();
        assert!(said.starts_with("queued"), "{said}");
        let sealed = frozen(&store);
        let wire = String::from_utf8_lossy(&sealed);
        assert!(!wire.contains("meet at the usual place") && !wire.contains("Secret plans"));
        assert!(wire.contains("Autocrypt: addr=me@example.test"));

        // Bea reads it with her own key, sees it signed by me, and hears cara's key by gossip.
        let parsed = MessageParser::default().parse(&sealed).unwrap();
        let hers = openpgp::open(
            parsed.root(),
            &Keys::new(
                vec![PublicKey::from_bytes(&key.key, &crate::limits()).unwrap()],
                vec![Unlocking::new(bea.clone(), "")],
                crypto_now(),
            ),
            &crate::limits(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(hers.encryption, openpgp::Encryption::Decrypted);
        assert!(
            matches!(hers.verification, openpgp::Verification::Good { signer, .. } if signer == key.fingerprint)
        );
        let gossiped: Vec<&str> = hers.gossip.iter().map(|g| g.addr.as_str()).collect();
        assert_eq!(gossiped, vec![BEA, "cara@example.test"]);

        // The copy the server files in Sent is readable by the sender, through the reader's API.
        let copy = arrive(&store, sealed);
        let opened = pgp::open_message(
            &store,
            &secrets,
            &copy,
            &mail_logic::protection::no_passphrase,
            now(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(opened.encryption, Encryption::Decrypted);
        let shown = opened.shown.unwrap();
        assert_eq!(shown.subject, "Secret plans");
        assert_eq!(shown.text.unwrap().trim_end(), "meet at the usual place");
        assert!(matches!(
            opened.verification,
            Verification::Good {
                trust: KeyTrust::Unverified,
                ..
            }
        ));
        assert_eq!(opened.signer.map(|k| k.fingerprint), Some(key.fingerprint));
    }

    #[test]
    fn a_passphrase_protected_key_is_asked_for_it_and_the_send_waits_without_it() {
        let (store, _dir) = seeded();
        let secrets = mail_core::Vault::in_memory();
        let locked = someone_elses(ME, 11)
            .with_passphrase("pw", &mut rand::rngs::StdRng::seed_from_u64(12))
            .unwrap();
        pgp::keys::import(
            &store,
            &secrets,
            locked.to_armored_string().unwrap().as_bytes(),
            now(),
        )
        .unwrap();
        let draft = draft(&store, Some(Mode::Sign), &[BEA], &[]);

        let refused = send(&store, &secrets, draft.id).unwrap_err();
        assert!(refused.contains("needs its passphrase"), "{refused}");
        let wrong = compose::send_with(
            &store,
            &secrets,
            &|_| Some("nope".to_owned()),
            draft.id,
            now(),
        )
        .unwrap_err();
        // Typed, so the window can ask for the passphrase of exactly that key and try again.
        assert_eq!(wrong.locked(), Some(locked.fingerprint()));
        assert!(
            wrong.to_string().contains("needs its passphrase"),
            "{wrong}"
        );
        assert!(submissions(&store).is_empty());

        let asked = std::cell::Cell::new(0);
        let ask = |fingerprint: Fingerprint| {
            asked.set(asked.get() + 1);
            (fingerprint == locked.fingerprint()).then(|| "pw".to_owned())
        };
        compose::send_with(&store, &secrets, &ask, draft.id, now()).unwrap();
        assert_eq!(asked.get(), 1, "asked once");
        assert_eq!(submissions(&store).len(), 1);
    }

    #[test]
    fn a_draft_that_cannot_be_sent_as_it_asks_says_so_when_it_is_made() {
        let (store, _dir) = seeded();
        let said = cli::compose::composed(
            &compose::new_sealed_message(
                &store,
                None,
                [&to(&[BEA]), &[], &[]],
                "hi",
                "body",
                (
                    ReceiptRequest::Unrequested,
                    Some(Mode::SignAndEncrypt),
                    None,
                ),
                now(),
            )
            .unwrap(),
        );
        assert!(said.contains("signed and encrypted with OpenPGP"), "{said}");
        assert!(
            said.contains("has no OpenPGP key; make one with `mailo pgp generate"),
            "{said}"
        );
    }

    /// The user's own key naming a designated revoker and carrying a revocation that claims to be
    /// the revoker's (email-crypto's test keys; the revocation is dated before `now`). The copy
    /// filed in Sent is encrypted to the user's own key, so it is checked as a recipient's is.
    mod own_key_and_its_revoker {
        use super::*;

        const SECRET: &[u8] = include_bytes!("fixtures/designated-revoker/me-secret.asc");
        const REVOKED: &[u8] =
            include_bytes!("fixtures/designated-revoker/me-revoked-by-revoker.pgp");
        const FORGED: &[u8] =
            include_bytes!("fixtures/designated-revoker/me-forged-revocation.pgp");
        const REVOKER: &[u8] = include_bytes!("fixtures/designated-revoker/revoker.pgp");

        /// An encrypted send to Bea from a user whose own key is `own`, with the revoker's key held.
        fn encrypted_send(own: &[u8]) -> Result<String, String> {
            let (store, _dir) = seeded();
            let secrets = mail_core::Vault::in_memory();
            for key in [SECRET, own, REVOKER] {
                pgp::keys::import(&store, &secrets, key, now()).unwrap();
            }
            import_public(&store, &secrets, &someone_elses(BEA, 6));
            let draft = draft(&store, Some(Mode::Encrypt), &[BEA], &[]);
            send(&store, &secrets, draft.id)
        }

        #[test]
        fn a_forged_revocation_of_the_users_key_is_dropped_and_the_send_goes() {
            assert!(
                encrypted_send(FORGED).is_ok(),
                "{:?}",
                encrypted_send(FORGED)
            );
        }

        #[test]
        fn a_revocation_the_revoker_made_stops_the_send() {
            assert!(encrypted_send(REVOKED).is_err());
        }
    }
}

mod reading {
    use super::*;

    /// A message from bea to me, encrypted and signed, as her client would send it.
    fn from_bea(bea: &SecretKey, to_key: &PublicKey, secret_word: &str) -> Vec<u8> {
        let raw = format!(
            "From: Bea <bea@example.test>\r\nTo: me@example.test\r\nSubject: {secret_word} plan\r\n\
             Message-ID: <{secret_word}@example.test>\r\nDate: Thu, 24 Sep 2026 16:00:00 +0000\r\n\
             MIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n\
             the {secret_word} is under the mat\r\n"
        );
        let signer = Unlocking::new(bea.clone(), "");
        openpgp::sign_and_encrypt(
            raw.as_bytes(),
            &signer,
            std::slice::from_ref(to_key),
            crypto_now(),
            &Options::default().with_boundary_prefix("mailo"),
            &mut rand::rngs::StdRng::seed_from_u64(13),
        )
        .unwrap()
    }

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

    #[test]
    fn an_encrypted_message_opens_when_read_and_its_text_never_reaches_the_index() {
        let (store, _dir, secrets, key) = with_key();
        let bea = someone_elses(BEA, 14);
        let mine = PublicKey::from_bytes(&key.key, &crate::limits()).unwrap();
        let message = arrive(&store, from_bea(&bea, &mine, "zebra"));

        // What the sync stored and indexed: the outside only.
        assert_eq!(message.subject, "...");
        assert!(!message.body.text().unwrap_or_default().contains("zebra"));
        assert_eq!(
            text_search(&store, "zebra"),
            0,
            "the decrypted word is not searchable"
        );
        assert_eq!(text_search(&store, "mat"), 0);

        let opened = pgp::open_message(
            &store,
            &secrets,
            &message,
            &mail_logic::protection::no_passphrase,
            now(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(opened.encryption, Encryption::Decrypted);
        let shown = opened.shown.clone().unwrap();
        assert_eq!(shown.subject, "zebra plan");
        assert_eq!(shown.text.unwrap().trim_end(), "the zebra is under the mat");
        // Bea's key is not held, so her signature can only be named.
        assert_eq!(
            opened.verification,
            Verification::UnknownKey {
                issuer: bea.fingerprint().key_id(),
                coverage: Coverage::Whole,
            }
        );
        // Reading it wrote nothing that search can see.
        assert_eq!(text_search(&store, "zebra"), 0);

        // With her key imported, the same signature is good.
        import_public(&store, &secrets, &bea);
        let again = pgp::open_message(
            &store,
            &secrets,
            &message,
            &mail_logic::protection::no_passphrase,
            now(),
        )
        .unwrap()
        .unwrap();
        assert!(
            matches!(again.verification, Verification::Good { signer, .. } if signer == bea.fingerprint()),
            "{:?}",
            again.verification
        );
        let said = cli::pgp::describe(&again);
        assert!(
            said.contains("decrypted") && said.contains("good signature by bea@example.test"),
            "{said}"
        );
    }

    #[test]
    fn a_message_encrypted_to_someone_else_says_it_cannot_be_read_here() {
        let (store, _dir, secrets, _) = with_key();
        let (bea, cara) = (
            someone_elses(BEA, 15),
            someone_elses("cara@example.test", 16),
        );
        let message = arrive(&store, from_bea(&bea, &cara.public(), "lion"));
        let opened = pgp::open_message(
            &store,
            &secrets,
            &message,
            &mail_logic::protection::no_passphrase,
            now(),
        )
        .unwrap()
        .unwrap();
        assert!(matches!(&opened.encryption, Encryption::CannotDecrypt { to } if !to.is_empty()));
        assert!(opened.shown.is_none());
        assert!(cli::pgp::describe(&opened).contains("keys you don't hold"));
    }

    #[test]
    fn show_says_a_message_is_signed_and_by_whom() {
        let (store, _dir, secrets, key) = with_key();
        let signer = Unlocking::new(
            mail_core::fixtures::secret_key(&secrets, acct_account(), key.fingerprint).unwrap(),
            "",
        );
        let raw = "From: me@example.test\r\nTo: bea@example.test\r\nSubject: note\r\n\
                   Message-ID: <note@example.test>\r\nContent-Type: text/plain\r\n\r\nsigned note\r\n";
        let sealed = openpgp::sign(
            raw.as_bytes(),
            &signer,
            crypto_now(),
            &Options::default().with_boundary_prefix("mailo"),
            &mut rand::rngs::StdRng::seed_from_u64(17),
        )
        .unwrap();
        let message = arrive(&store, sealed);
        let shown = cli::run(
            &crate::cli_mail::mail_at(&store, now()),
            &cli::Command::Show {
                thread: message.thread,
            },
        )
        .unwrap();
        assert!(
            shown.contains("good signature by me@example.test"),
            "{shown}"
        );
        assert!(shown.contains("signed note"), "{shown}");
        assert!(
            !shown.contains("BEGIN PGP SIGNATURE"),
            "the signature part is not printed: {shown}"
        );
    }
}

mod parsing {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn the_pgp_commands_parse() {
        let fp: Fingerprint = "0123456789ABCDEF0123456789ABCDEF01234567".parse().unwrap();
        const_cases(&[
            ("pgp keys", cli::pgp::PgpCommand::Keys),
            (
                "pgp generate me@example.test",
                cli::pgp::PgpCommand::Generate {
                    address: ME.to_owned(),
                },
            ),
            (
                "pgp import keys.asc",
                cli::pgp::PgpCommand::Import {
                    path: "keys.asc".into(),
                },
            ),
            (
                "pgp export me@example.test",
                cli::pgp::PgpCommand::Export {
                    named: ME.to_owned(),
                    secret: cli::pgp::Secret::Public,
                },
            ),
            (
                "pgp export me@example.test --secret",
                cli::pgp::PgpCommand::Export {
                    named: ME.to_owned(),
                    secret: cli::pgp::Secret::Included,
                },
            ),
            (
                "pgp delete me@example.test --with-secret",
                cli::pgp::PgpCommand::Delete {
                    named: ME.to_owned(),
                    with_secret: mail_logic::protection::WithSecret::Confirmed,
                },
            ),
            (
                "pgp lookup bea@example.test",
                cli::pgp::PgpCommand::Lookup {
                    address: BEA.to_owned(),
                },
            ),
            (
                "pgp verify 0123456789ABCDEF0123456789ABCDEF01234567",
                cli::pgp::PgpCommand::Verify { fingerprint: fp },
            ),
        ]);
        for bad in [
            "pgp",
            "pgp frobnicate",
            "pgp export",
            "pgp export x --public",
            "pgp verify zz",
        ] {
            assert!(cli::parse(&args(bad)).is_err(), "{bad}");
        }
    }

    fn const_cases(cases: &[(&str, cli::pgp::PgpCommand)]) {
        for (line, expected) in cases {
            assert_eq!(
                cli::parse(&args(line)).unwrap(),
                cli::Command::Pgp(expected.clone()),
                "{line}"
            );
        }
    }
}
