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
use mail_core::Store;
use mail_core::compose;
use mail_core::pgp;
use mail_core::protect::Seal;
use mail_domain::signing::{SigningKeyId, SigningKeyRef, SigningSecret};
use mail_domain::*;
use rand::SeedableRng;
use std::sync::Arc;
use std::time::SystemTime;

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

/// The account and its identity `Me <me@example.test>`.
async fn seed(store: &Store) {
    mail_core::fixtures::seed::add(store, &acct_account(), ME).await;
    let identity =
        mail_core::fixtures::seed::add_identity(store, &acct_account(), ME, IsDefault::Default)
            .await;
    mail_core::identity::edit(
        store,
        identity,
        &mail_domain::account::Typed {
            name: "Me".to_owned(),
            email: ME.to_owned(),
            reply_to: String::new(),
        },
    )
    .await
    .unwrap();
}

/// A store with one account that can send, as `me@example.test`.
async fn seeded() -> (Arc<Store>, tempfile::TempDir) {
    let (dir, store) = mail_core::fixtures::seed::open().await;
    seed(&store).await;
    (Arc::new(store), dir)
}

/// The identity `seed` makes, as the composer holds it.
async fn my_identity(store: &Store) -> Identity {
    mail_core::identity::of_account(store, acct_account())
        .await
        .unwrap()
        .into_iter()
        .next()
        .expect("the seeded identity")
}

/// The draft as the store holds it.
async fn stored_draft(store: &Arc<Store>, id: DraftId) -> Draft {
    crate::cli_mail::client(store)
        .stored()
        .draft(id)
        .await
        .unwrap()
}

/// What `OpenPgp::check` says of `draft`.
async fn checked(store: &Store, draft: &Draft, identity: &Identity) -> Result<(), pgp::PgpError> {
    mail_core::fixtures::in_read!(store, |read| pgp::OpenPgp::check(
        &mut read,
        draft,
        identity,
        now()
    )
    .await)
}

/// What `OpenPgp::check` says of a draft asking `mode`, to `to` with `bcc` blind.
async fn asks(
    store: &Store,
    identity: &Identity,
    mode: Option<Mode>,
    to: &[&str],
    bcc: &[&str],
) -> Result<(), pgp::PgpError> {
    checked(store, &draft(store, mode, to, bcc).await, identity).await
}

/// The same, with a key of the user's own already made.
async fn with_key() -> (Arc<Store>, tempfile::TempDir, mail_core::Vault, PgpKey) {
    let (store, dir) = seeded().await;
    let secrets = mail_core::Vault::in_memory();
    let key = pgp::keys::generate(&store, &secrets, ME, now())
        .await
        .unwrap();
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

async fn draft(store: &Store, openpgp: Option<Mode>, recipients: &[&str], bcc: &[&str]) -> Draft {
    sealed::draft(
        store,
        acct_account(),
        now(),
        |draft| draft.openpgp = openpgp,
        recipients,
        bcc,
    )
    .await
}

async fn submissions(store: &Store) -> Vec<sealed::Submission> {
    sealed::submissions(store, acct_account(), now()).await
}

/// The frozen bytes of the only queued submission.
async fn frozen(store: &Store) -> Vec<u8> {
    sealed::frozen(store, acct_account(), now()).await
}

async fn send(store: &Store, secrets: &mail_core::Vault, draft: DraftId) -> Result<String, String> {
    sealed::send(store, secrets, draft, now()).await
}

/// Import `key`'s public half, as `mailo pgp import` would.
async fn import_public(store: &Store, secrets: &mail_core::Vault, key: &SecretKey) {
    let armored = key.public().to_armored_string().unwrap();
    pgp::keys::import(store, secrets, armored.as_bytes(), now())
        .await
        .unwrap();
}

/// Store `raw` as a message that arrived in the inbox, the way a sync does, and return it.
async fn arrive(store: &Store, raw: Vec<u8>) -> Message {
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
    .await
    .unwrap();
    let id = assembly.ingest.messages[0].message.id;
    assembly.write(store, &acct_account(), now()).await.unwrap();
    mail_core::fixtures::in_read!(store, |read| mail_core::read::message(&mut read, id)
        .await
        .unwrap()
        .expect("the message was written"))
}

mod keys {
    use super::*;

    #[tokio::test]
    async fn a_generated_key_keeps_its_secret_in_the_keyring_and_its_public_half_in_the_store() {
        let (store, _dir) = seeded().await;
        let secrets = mail_core::Vault::in_memory();
        assert!(
            crate::cli_mail::client(&store)
                .stored()
                .pgp_keys()
                .await
                .unwrap()
                .is_empty()
        );
        let key = pgp::keys::generate(&store, &secrets, ME, now())
            .await
            .unwrap();
        assert_eq!(key.source, KeySource::Generated);
        assert_eq!(key.secret, SecretHeld::Held);
        assert_eq!(key.emails, vec![ME]);
        assert_eq!(key.user_ids, vec!["Me <me@example.test>"]);
        assert_eq!(
            crate::cli_mail::client(&store)
                .stored()
                .pgp_keys()
                .await
                .unwrap(),
            vec![key.clone()]
        );
        let held = secrets
            .blocking_signing_key(&SigningKeyRef {
                account: acct_account(),
                key: SigningKeyId::OpenPgp(key.fingerprint),
            })
            .unwrap();
        assert!(matches!(held, SigningSecret::OpenPgp(armored) if armored.contains("PRIVATE KEY")));
        assert_eq!(pgp::own_key(&store, ME).await.unwrap(), Some(key));
    }

    #[tokio::test]
    async fn an_identity_with_a_key_is_not_given_a_second_and_a_stranger_gets_none() {
        let (store, _dir, secrets, key) = with_key().await;
        let again = pgp::keys::generate(&store, &secrets, "ME@example.test", now())
            .await
            .unwrap_err();
        assert!(
            matches!(again, pgp::PgpError::AlreadyHasKey { fingerprint, .. } if fingerprint == key.fingerprint)
        );
        assert!(matches!(
            pgp::keys::generate(&store, &secrets, "stranger@example.test", now()).await,
            Err(pgp::PgpError::NoIdentity(_))
        ));
        assert_eq!(
            crate::cli_mail::client(&store)
                .stored()
                .pgp_keys()
                .await
                .unwrap()
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn an_exported_key_imports_into_another_client_as_itself() {
        let (store, _dir, secrets, key) = with_key().await;
        let public = cli::pgp::run(
            &store,
            &secrets,
            &cli::pgp::PgpCommand::Export {
                named: ME.to_owned(),
                secret: cli::pgp::Secret::Public,
            },
            now(),
        )
        .await
        .unwrap();
        assert!(public.starts_with("-----BEGIN PGP PUBLIC KEY BLOCK-----"));
        let secret = cli::pgp::run(
            &store,
            &secrets,
            &cli::pgp::PgpCommand::Export {
                named: key.fingerprint.to_string(),
                secret: cli::pgp::Secret::Included,
            },
            now(),
        )
        .await
        .unwrap();
        assert!(
            secret.starts_with("WARNING: this is the SECRET half"),
            "{secret}"
        );
        assert!(secret.contains("-----BEGIN PGP PRIVATE KEY BLOCK-----"));

        // A second client, the same person: the public key alone, then the secret too.
        let (other, _dir2) = seeded().await;
        let other_secrets = mail_core::Vault::in_memory();
        let imported = pgp::keys::import(&other, &other_secrets, public.as_bytes(), now())
            .await
            .unwrap();
        assert_eq!(imported.len(), 1);
        assert_eq!(imported[0].key.fingerprint, key.fingerprint);
        assert_eq!(imported[0].key.secret, SecretHeld::Absent);
        assert_eq!(imported[0].secret, None);
        // The warning above the armor does not stop the file importing.
        let imported = pgp::keys::import(&other, &other_secrets, secret.as_bytes(), now())
            .await
            .unwrap();
        assert_eq!(imported[0].secret, Some(pgp::Lock::Open));
        let kept = crate::cli_mail::client(&other)
            .stored()
            .pgp_key(key.fingerprint)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(kept.secret, SecretHeld::Held);
        assert_eq!(kept.source, KeySource::Imported);
    }

    #[tokio::test]
    async fn a_secret_key_for_none_of_the_users_addresses_is_refused() {
        let (store, _dir) = seeded().await;
        let secrets = mail_core::Vault::in_memory();
        let theirs = someone_elses(BEA, 1).to_armored_string().unwrap();
        assert!(matches!(
            pgp::keys::import(&store, &secrets, theirs.as_bytes(), now()).await,
            Err(pgp::PgpError::NotYours { .. })
        ));
        assert!(
            crate::cli_mail::client(&store)
                .stored()
                .pgp_keys()
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn deleting_a_key_whose_secret_is_held_needs_saying_so() {
        let (store, _dir, secrets, key) = with_key().await;
        let refused = pgp::keys::delete(
            &store,
            &secrets,
            &key,
            mail_logic::protection::WithSecret::Refuse,
        )
        .await;
        assert!(
            matches!(refused, Err(pgp::PgpError::SecretWouldBeLost(f)) if f == key.fingerprint)
        );
        assert!(
            crate::cli_mail::client(&store)
                .stored()
                .pgp_key(key.fingerprint)
                .await
                .unwrap()
                .is_some(),
            "still there"
        );
        pgp::keys::delete(
            &store,
            &secrets,
            &key,
            mail_logic::protection::WithSecret::Confirmed,
        )
        .await
        .unwrap();
        assert!(
            crate::cli_mail::client(&store)
                .stored()
                .pgp_key(key.fingerprint)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            mail_core::fixtures::secret_key(&secrets, acct_account(), key.fingerprint)
                .await
                .is_err()
        );

        // A correspondent's key needs no confirmation: nothing is lost that cannot be fetched again.
        let bea = someone_elses(BEA, 2);
        import_public(&store, &secrets, &bea).await;
        let theirs = crate::cli_mail::client(&store)
            .stored()
            .pgp_key(bea.fingerprint())
            .await
            .unwrap()
            .unwrap();
        pgp::keys::delete(
            &store,
            &secrets,
            &theirs,
            mail_logic::protection::WithSecret::Refuse,
        )
        .await
        .unwrap();
        assert!(
            crate::cli_mail::client(&store)
                .stored()
                .pgp_keys()
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn verify_marks_a_key_as_checked_by_the_user() {
        let (store, _dir, secrets, _) = with_key().await;
        let bea = someone_elses(BEA, 3);
        import_public(&store, &secrets, &bea).await;
        let before = crate::cli_mail::client(&store)
            .stored()
            .pgp_key(bea.fingerprint())
            .await
            .unwrap()
            .unwrap()
            .trust;
        let said = cli::pgp::run(
            &store,
            &secrets,
            &cli::pgp::PgpCommand::Verify {
                fingerprint: bea.fingerprint(),
            },
            now(),
        )
        .await
        .unwrap();
        assert!(said.contains("marked"));
        assert_eq!(before, KeyTrust::Unverified);
        assert_eq!(
            crate::cli_mail::client(&store)
                .stored()
                .pgp_key(bea.fingerprint())
                .await
                .unwrap()
                .unwrap()
                .trust,
            KeyTrust::Verified
        );
        let listing = cli::pgp::run(&store, &secrets, &cli::pgp::PgpCommand::Keys, now())
            .await
            .unwrap();
        assert!(listing.contains("verified") && listing.contains(BEA) && listing.contains("yours"));

        // And taken back.
        cli::pgp::run(
            &store,
            &secrets,
            &cli::pgp::PgpCommand::Unverify {
                fingerprint: bea.fingerprint(),
            },
            now(),
        )
        .await
        .unwrap();
        assert_eq!(
            crate::cli_mail::client(&store)
                .stored()
                .pgp_key(bea.fingerprint())
                .await
                .unwrap()
                .unwrap()
                .trust,
            KeyTrust::Unverified
        );
    }

    #[tokio::test]
    async fn no_secret_key_is_ever_written_to_the_database_file() {
        // A database on disk, as the application keeps it, WAL and all.
        let (dir, store) = mail_core::fixtures::seed::open().await;
        seed(&store).await;
        let secrets = mail_core::Vault::in_memory();
        let generated = pgp::keys::generate(&store, &secrets, ME, now())
            .await
            .unwrap();
        // And a secret imported with a passphrase, for the address of a second identity.
        mail_core::fixtures::seed::add_identity(
            &store,
            &acct_account(),
            "alias@example.test",
            IsDefault::Alternate,
        )
        .await;
        let locked = someone_elses("alias@example.test", 4)
            .with_passphrase("pw", &mut rand::rngs::StdRng::seed_from_u64(5))
            .unwrap();
        pgp::keys::import(
            &store,
            &secrets,
            locked.to_armored_string().unwrap().as_bytes(),
            now(),
        )
        .await
        .unwrap();
        drop(store);

        // Every file the store keeps: the database and its log, and the blobs beside them.
        fn files(dir: &std::path::Path, bytes: &mut Vec<u8>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    files(&path, bytes);
                } else {
                    bytes.extend(std::fs::read(&path).unwrap());
                }
            }
        }
        let mut bytes = Vec::new();
        files(dir.path(), &mut bytes);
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
                .await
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

    #[tokio::test]
    async fn a_signed_send_freezes_pgp_mime_and_still_verifies_after_the_date_is_restamped() {
        let (store, _dir, secrets, key) = with_key().await;
        let draft = draft(&store, Some(Mode::Sign), &[BEA], &[]).await;
        send(&store, &secrets, draft.id).await.unwrap();
        let sealed = frozen(&store).await;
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

    #[tokio::test]
    async fn check_names_what_stands_in_the_way_of_each_ask() {
        let (store, _dir, secrets, _) = with_key().await;
        import_public(&store, &secrets, &someone_elses(BEA, 11)).await;
        let identity = my_identity(&store).await;

        // Nothing asked, or only S/MIME asked: not this scheme's business.
        assert!(
            asks(&store, &identity, None, &["cara@example.test"], &[])
                .await
                .is_ok()
        );
        let mut smime_only = draft(&store, None, &[BEA], &[]).await;
        smime_only.smime = Some(Mode::Sign);
        assert!(checked(&store, &smime_only, &identity).await.is_ok());

        // Both asked.
        let mut both = draft(&store, Some(Mode::Sign), &[BEA], &[]).await;
        both.smime = Some(Mode::Sign);
        assert!(matches!(
            checked(&store, &both, &identity).await,
            Err(pgp::PgpError::BothProtections)
        ));

        // No key of the sender's own.
        let (bare, _dir2) = seeded().await;
        let unkeyed = draft(&bare, Some(Mode::Sign), &[BEA], &[]).await;
        assert!(matches!(
            checked(&bare, &unkeyed, &identity).await,
            Err(pgp::PgpError::NoOwnKey(address)) if address == ME
        ));

        // Bcc with encryption, and not with signing alone.
        assert!(matches!(
            asks(&store, &identity, Some(Mode::SignAndEncrypt), &[BEA], &["blind@example.test"]).await,
            Err(pgp::PgpError::BlindRecipients(blind)) if blind == ["blind@example.test"]
        ));
        assert!(
            asks(
                &store,
                &identity,
                Some(Mode::Sign),
                &[BEA],
                &["blind@example.test"]
            )
            .await
            .is_ok()
        );

        // A recipient with no key, named alone.
        assert!(matches!(
            asks(&store, &identity, Some(Mode::Encrypt), &[BEA, "cara@example.test"], &[]).await,
            Err(pgp::PgpError::NoKeyFor(missing)) if missing == ["cara@example.test"]
        ));

        // Every recipient keyed.
        assert!(
            asks(&store, &identity, Some(Mode::Encrypt), &[BEA], &[])
                .await
                .is_ok()
        );
        assert!(
            asks(&store, &identity, Some(Mode::SignAndEncrypt), &[BEA], &[])
                .await
                .is_ok()
        );
        assert!(
            asks(&store, &identity, Some(Mode::Sign), &[BEA], &[])
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn plain_mail_from_an_identity_with_a_key_carries_its_autocrypt_header() {
        let (store, _dir) = seeded().await;
        let secrets = mail_core::Vault::in_memory();
        let before = draft(&store, None, &[BEA], &[]).await;
        send(&store, &secrets, before.id).await.unwrap();
        assert!(!String::from_utf8_lossy(&frozen(&store).await).contains("Autocrypt:"));
        mail_core::fixtures::seed::clear_outbox(&store).await;

        let key = pgp::keys::generate(&store, &secrets, ME, now())
            .await
            .unwrap();
        let after = draft(&store, None, &[BEA], &[]).await;
        send(&store, &secrets, after.id).await.unwrap();
        let sent = frozen(&store).await;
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

    #[tokio::test]
    async fn an_encrypted_send_to_someone_with_no_key_is_refused_by_name_and_nothing_is_queued() {
        let (store, _dir, secrets, _) = with_key().await;
        let bea = someone_elses(BEA, 6);
        import_public(&store, &secrets, &bea).await;
        let draft = draft(
            &store,
            Some(Mode::Encrypt),
            &[BEA, "cara@example.test", "dee@example.test"],
            &[],
        )
        .await;
        let refused = send(&store, &secrets, draft.id).await.unwrap_err();
        assert!(
            refused.contains("cara@example.test, dee@example.test"),
            "{refused}"
        );
        assert!(!refused.contains(BEA), "bea has a key: {refused}");
        assert!(
            submissions(&store).await.is_empty(),
            "nothing went to the outbox"
        );
        assert_eq!(
            stored_draft(&store, draft.id).await.state,
            SendState::Editing
        );
    }

    #[tokio::test]
    async fn an_encrypted_message_cannot_have_blind_recipients() {
        let (store, _dir, secrets, _) = with_key().await;
        for (address, seed) in [(BEA, 7), ("blind@example.test", 8)] {
            import_public(&store, &secrets, &someone_elses(address, seed)).await;
        }
        let draft = draft(
            &store,
            Some(Mode::SignAndEncrypt),
            &[BEA],
            &["blind@example.test"],
        )
        .await;
        let refused = send(&store, &secrets, draft.id).await.unwrap_err();
        assert!(
            refused.contains("Bcc") && refused.contains("blind@example.test"),
            "{refused}"
        );
        assert!(submissions(&store).await.is_empty());

        // Signing alone names no keys, so a blind copy is fine.
        let signed = super::draft(&store, Some(Mode::Sign), &[BEA], &["blind@example.test"]).await;
        send(&store, &secrets, signed.id).await.unwrap();
        assert_eq!(submissions(&store).await.len(), 1);
    }

    #[tokio::test]
    async fn an_encrypted_send_reaches_the_recipient_and_the_senders_own_copy_reads_back() {
        let (store, _dir, secrets, key) = with_key().await;
        let (bea, cara) = (
            someone_elses(BEA, 9),
            someone_elses("cara@example.test", 10),
        );
        import_public(&store, &secrets, &bea).await;
        import_public(&store, &secrets, &cara).await;
        let draft = draft(
            &store,
            Some(Mode::SignAndEncrypt),
            &[BEA, "cara@example.test"],
            &[],
        )
        .await;
        let said = send(&store, &secrets, draft.id).await.unwrap();
        assert!(said.starts_with("queued"), "{said}");
        let sealed = frozen(&store).await;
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
        let copy = arrive(&store, sealed).await;
        let opened = pgp::open_message(
            &store,
            &secrets,
            &copy,
            &mail_logic::protection::no_passphrase,
            now(),
        )
        .await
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

    #[tokio::test]
    async fn a_passphrase_protected_key_is_asked_for_it_and_the_send_waits_without_it() {
        let (store, _dir) = seeded().await;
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
        .await
        .unwrap();
        let draft = draft(&store, Some(Mode::Sign), &[BEA], &[]).await;

        let refused = send(&store, &secrets, draft.id).await.unwrap_err();
        assert!(refused.contains("needs its passphrase"), "{refused}");
        let wrong = compose::send(
            &store,
            &secrets,
            &|_| Some("nope".to_owned()),
            draft.id,
            now(),
        )
        .await
        .unwrap_err();
        // Typed, so the window can ask for the passphrase of exactly that key and try again.
        assert_eq!(wrong.locked(), Some(locked.fingerprint()));
        assert!(
            wrong.to_string().contains("needs its passphrase"),
            "{wrong}"
        );
        assert!(submissions(&store).await.is_empty());

        let asked = std::sync::atomic::AtomicUsize::new(0);
        let ask = |fingerprint: Fingerprint| {
            asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            (fingerprint == locked.fingerprint()).then(|| "pw".to_owned())
        };
        compose::send(&store, &secrets, &ask, draft.id, now())
            .await
            .unwrap();
        assert_eq!(
            asked.load(std::sync::atomic::Ordering::Relaxed),
            1,
            "asked once"
        );
        assert_eq!(submissions(&store).await.len(), 1);
    }

    #[tokio::test]
    async fn a_draft_that_cannot_be_sent_as_it_asks_says_so_when_it_is_made() {
        let (store, _dir) = seeded().await;
        let composed = mail_core::fixtures::in_write!(store, |write| {
            compose::new_message(
                &mut write,
                None,
                &compose::NewMessage {
                    to: &to(&[BEA]),
                    subject: "hi",
                    body: "body",
                    openpgp: Some(Mode::SignAndEncrypt),
                    ..Default::default()
                },
                now(),
                &mail_logic::compose::Writing::PLAIN,
            )
            .await
            .unwrap()
        });
        let said = cli::compose::composed(&composed);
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
        async fn encrypted_send(own: &[u8]) -> Result<String, String> {
            let (store, _dir) = seeded().await;
            let secrets = mail_core::Vault::in_memory();
            for key in [SECRET, own, REVOKER] {
                pgp::keys::import(&store, &secrets, key, now())
                    .await
                    .unwrap();
            }
            import_public(&store, &secrets, &someone_elses(BEA, 6)).await;
            let draft = draft(&store, Some(Mode::Encrypt), &[BEA], &[]).await;
            send(&store, &secrets, draft.id).await
        }

        #[tokio::test]
        async fn a_forged_revocation_of_the_users_key_is_dropped_and_the_send_goes() {
            assert!(
                encrypted_send(FORGED).await.is_ok(),
                "{:?}",
                encrypted_send(FORGED).await
            );
        }

        #[tokio::test]
        async fn a_revocation_the_revoker_made_stops_the_send() {
            assert!(encrypted_send(REVOKED).await.is_err());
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

    async fn text_search(store: &Arc<Store>, word: &str) -> usize {
        crate::cli_mail::client(store)
            .stored()
            .threads(
                &mail_logic::scope::Scope::All,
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
            .await
            .unwrap()
            .items
            .len()
    }

    #[tokio::test]
    async fn an_encrypted_message_opens_when_read_and_its_text_never_reaches_the_index() {
        let (store, _dir, secrets, key) = with_key().await;
        let bea = someone_elses(BEA, 14);
        let mine = PublicKey::from_bytes(&key.key, &crate::limits()).unwrap();
        let message = arrive(&store, from_bea(&bea, &mine, "zebra")).await;

        // What the sync stored and indexed: the outside only.
        assert_eq!(message.subject, "...");
        assert!(!message.body.text().unwrap_or_default().contains("zebra"));
        assert_eq!(
            text_search(&store, "zebra").await,
            0,
            "the decrypted word is not searchable"
        );
        assert_eq!(text_search(&store, "mat").await, 0);

        let opened = pgp::open_message(
            &store,
            &secrets,
            &message,
            &mail_logic::protection::no_passphrase,
            now(),
        )
        .await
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
        assert_eq!(text_search(&store, "zebra").await, 0);

        // With her key imported, the same signature is good.
        import_public(&store, &secrets, &bea).await;
        let again = pgp::open_message(
            &store,
            &secrets,
            &message,
            &mail_logic::protection::no_passphrase,
            now(),
        )
        .await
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

    #[tokio::test]
    async fn a_message_encrypted_to_someone_else_says_it_cannot_be_read_here() {
        let (store, _dir, secrets, _) = with_key().await;
        let (bea, cara) = (
            someone_elses(BEA, 15),
            someone_elses("cara@example.test", 16),
        );
        let message = arrive(&store, from_bea(&bea, &cara.public(), "lion")).await;
        let opened = pgp::open_message(
            &store,
            &secrets,
            &message,
            &mail_logic::protection::no_passphrase,
            now(),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(matches!(&opened.encryption, Encryption::CannotDecrypt { to } if !to.is_empty()));
        assert!(opened.shown.is_none());
        assert!(cli::pgp::describe(&opened).contains("keys you don't hold"));
    }

    #[tokio::test]
    async fn show_says_a_message_is_signed_and_by_whom() {
        let (store, _dir, secrets, key) = with_key().await;
        let signer = Unlocking::new(
            mail_core::fixtures::secret_key(&secrets, acct_account(), key.fingerprint)
                .await
                .unwrap(),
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
        let message = arrive(&store, sealed).await;
        let shown = cli::run(
            &crate::cli_mail::mail_at(&store, now()),
            &cli::Command::Show {
                thread: message.thread,
            },
        )
        .await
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
                    keep: None,
                },
            ),
            (
                "pgp unverify 0123456789ABCDEF0123456789ABCDEF01234567",
                cli::pgp::PgpCommand::Unverify { fingerprint: fp },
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
            assert!(crate::cli_mail::parse(&args(bad)).is_err(), "{bad}");
        }
    }

    fn const_cases(cases: &[(&str, cli::pgp::PgpCommand)]) {
        for (line, expected) in cases {
            assert_eq!(
                crate::cli_mail::parse(&args(line)).unwrap(),
                cli::Command::Pgp(expected.clone()),
                "{line}"
            );
        }
    }
}
