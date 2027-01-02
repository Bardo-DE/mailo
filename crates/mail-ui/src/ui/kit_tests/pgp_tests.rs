//! OpenPGP in the reader: every verdict said in words over the body it belongs to, the passphrase
//! asked for inline, and the passphrase itself nowhere it could be read back.
//!
//! Against a real store, with the keyring a [`mail_core::client::Vault`] handed in as the window's [`Seams`],
//! so the user's own is never touched.

use std::cell::Cell;
use std::sync::Arc;

use dioxus::core::VirtualDom;
use dioxus::prelude::*;
use email_crypto::Coverage;
use email_crypto::openpgp::{self, Fingerprint, KeyId, Options, PublicKey, SecretKey, Unlocking};
use mail_core::client::message::{Looks, Read};
use mail_core::client::testing::Store;
use mail_core::client::testing::core::Arrival;
use mail_domain::*;
use mail_logic::protection::Opening;
use rand::SeedableRng;

use crate::reader::reading::Reader;
use crate::ui::fixtures::{
    Seen, acct_account, click, dispatching, rebuild_settled, seeded, type_into,
};
use mail_logic::protection::pgp::Protected;
use mail_ui_kit::pgp::{Said, Seams, Tone, said};
use mail_ui_kit::view::Shell;

pub(super) const ME: &str = "me@example.test";
const BEA: &str = "bea@example.test";

fn now() -> jiff::Timestamp {
    jiff::Timestamp::now()
}

/// [`now`] on the standard library's clock, which is the one `email_crypto` reads.
fn crypto_now() -> std::time::SystemTime {
    std::time::SystemTime::from(now())
}

/// The window's seams, with `secrets` as the keyring and nothing else reachable.
pub(in crate::ui) fn seams_with(secrets: mail_core::client::Vault) -> Seams {
    Seams {
        secrets,
        lookup: Arc::new(|_, _| Box::pin(async { Err("no lookups in tests".to_owned()) })),
        find: Arc::new(|_, _| Box::pin(async { Err("no lookups in tests".to_owned()) })),
        pick: Arc::new(|| None),
        save: Arc::new(|_| None),
    }
}

/// A key of the user's own, made the way the sheet makes one.
pub(super) async fn own_key(store: &Store, secrets: &mail_core::client::Vault) -> PgpKey {
    mail_core::client::testing::core::pgp::keys::generate(store, secrets, ME, now())
        .await
        .unwrap()
}

/// A correspondent's key, made outside this client.
pub(in crate::ui) fn someone_elses(address: &str, seed: u64) -> SecretKey {
    openpgp::generate(
        &format!("Them <{address}>"),
        crypto_now(),
        &mut rand::rngs::StdRng::seed_from_u64(seed),
    )
    .unwrap()
}

/// What `sealed` does to a message.
#[derive(Debug, Clone, Copy)]
pub(in crate::ui) enum Operation {
    Sign,
    Encrypt,
    SignAndEncrypt,
}

/// `raw` sealed as `operation`, signed by `signer` when given, to `to`.
pub(super) fn sealed(
    raw: &str,
    operation: Operation,
    signer: Option<&SecretKey>,
    to: &[PublicKey],
    seed: u64,
) -> Vec<u8> {
    let signer = signer.map(|key| Unlocking::new(key.clone(), ""));
    let options = Options::default().with_boundary_prefix("mailo");
    let rng = &mut rand::rngs::StdRng::seed_from_u64(seed);
    match (operation, signer.as_ref()) {
        (Operation::Sign, Some(signer)) => {
            openpgp::sign(raw.as_bytes(), signer, crypto_now(), &options, rng)
        }
        (Operation::Encrypt, _) => {
            openpgp::encrypt(raw.as_bytes(), to, crypto_now(), &options, rng)
        }
        (Operation::SignAndEncrypt, Some(signer)) => {
            openpgp::sign_and_encrypt(raw.as_bytes(), signer, to, crypto_now(), &options, rng)
        }
        (_, None) => panic!("a test asked to sign with no signer"),
    }
    .unwrap()
}

/// A plain message from bea saying `text`, unique by `word`.
fn letter(word: &str, text: &str) -> String {
    letter_from("Bea <bea@example.test>", word, text)
}

/// [`letter`], from `from`.
fn letter_from(from: &str, word: &str, text: &str) -> String {
    format!(
        "From: {from}\r\nTo: me@example.test\r\nSubject: {word} plan\r\n\
         Message-ID: <{word}-{}@example.test>\r\nDate: Thu, 24 Sep 2026 16:00:00 +0000\r\n\
         MIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{text}\r\n",
        uuid::Uuid::new_v4()
    )
}

/// Store `raw` as a message that arrived in the inbox, the way a sync does.
pub(super) async fn arrive(store: &Arc<Store>, raw: Vec<u8>) -> Message {
    let assembly = mail_core::client::testing::core::assemble(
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
                uidl: uuid::Uuid::new_v4().to_string(),
            },
            raw,
        }],
        now(),
    )
    .await
    .unwrap();
    let id = assembly.ingest.messages[0].message.id;
    assembly.write(store, &acct_account(), now()).await.unwrap();
    crate::ui::fixtures::client(store)
        .stored()
        .message(id)
        .await
        .unwrap()
}

/// My own secret key, as the keyring holds it.
pub(super) async fn mine(secrets: &mail_core::client::Vault, key: &PgpKey) -> SecretKey {
    mail_core::client::testing::runtime::pgp::secret_key(secrets, acct_account(), key.fingerprint)
        .await
        .unwrap()
}

thread_local! {
    static SHELL: Cell<Option<Signal<Shell>>> = const { Cell::new(None) };
}

#[component]
fn Open(thread: ThreadId) -> Element {
    let shell = use_signal(|| Shell::on(thread));
    SHELL.with(|slot| slot.set(Some(shell)));
    rsx! { ui_components::prelude::Ds { appearance: ui_components::prelude::Appearance::default(), material: ui_components::prelude::Material::Window, Reader { thread, shell } } }
}

/// The reader on `thread`, with `secrets` as the keyring, and the lookups it uses: the ones the
/// seal and the reader's own body share, as the launched window's do.
pub(super) async fn reader_looking(
    store: Arc<Store>,
    secrets: mail_core::client::Vault,
    thread: ThreadId,
) -> (VirtualDom, Seen, Arc<Looks>) {
    dispatching();
    let looks = Arc::new(Looks::new());
    let mut dom = VirtualDom::new_with_props(Open, OpenProps { thread })
        .with_root_context(crate::ui::fixtures::client(&store))
        .with_root_context(looks.clone())
        .with_root_context(seams_with(secrets));
    let seen = rebuild_settled(&mut dom).await;
    (dom, seen, looks)
}

/// [`reader_looking`], without the lookups.
pub(super) async fn reader(
    store: Arc<Store>,
    secrets: mail_core::client::Vault,
    thread: ThreadId,
) -> (VirtualDom, Seen) {
    let (dom, seen, _) = reader_looking(store, secrets, thread).await;
    (dom, seen)
}

pub(super) fn markup(dom: &VirtualDom) -> String {
    dioxus_ssr::render(dom).replace("&#39;", "'")
}

/// Let the dom's tasks run until `done` holds of its markup, keeping every attribute the renders
/// set, or give up after fifteen seconds: a protected key's passphrase is slow to check on
/// purpose.
pub(super) async fn until(
    dom: &mut VirtualDom,
    seen: &mut Seen,
    done: impl Fn(&str) -> bool,
) -> String {
    let give_up = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        let page = markup(dom);
        if done(&page) || std::time::Instant::now() > give_up {
            return page;
        }
        #[expect(
            clippy::let_underscore_must_use,
            reason = "a timeout is how long the window is given to settle, not a failure"
        )]
        let _ =
            tokio::time::timeout(std::time::Duration::from_millis(100), dom.wait_for_work()).await;
        dom.render_immediate(seen);
    }
}

/// The seal's lines, in order, as `(class, words)`.
/// `page` without the list rows that are leaving: a the UI kit `List` keeps a removed row drawn while
/// it fades out, so what a list holds now is what is not `data-presence="leaving"`.
pub(super) fn without_leaving(page: &str) -> String {
    let mut out = String::new();
    let mut rest = page;
    while let Some(at) = rest.find("data-presence=\"leaving\"") {
        let start = rest[..at].rfind("<div").unwrap_or(at);
        out.push_str(&rest[..start]);
        let mut depth = 0usize;
        let mut end = start;
        for (offset, piece) in rest[start..].match_indices(['<']) {
            let tail = &rest[start + offset..];
            if tail.starts_with("<div") {
                depth += 1;
            } else if tail.starts_with("</div") {
                depth -= 1;
                if depth == 0 {
                    end = start + offset + "</div>".len();
                    break;
                }
            }
            let _ = piece;
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// What the reader says about a message's protection, in the order it says it: each line's
/// look (`seal-line`, then `good`, `unknown`, `warn`, `bad` or `detail` after a space) and its
/// words. The lines are the UI kit's: a `Label` in a status colour (good, unknown), a plain or quiet
/// one, or an `InlineBanner` (warn, bad), directly under the `.seal` box; the passphrase field
/// under it is not a line.
pub(super) fn lines(page: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = page;
    while let Some(at) = rest.find("class=\"seal\"") {
        let open = rest[..at].rfind("<div").unwrap_or(at);
        let end = close_of(&rest[open..]);
        out.extend(seal_lines(&rest[open..open + end]));
        rest = &rest[open + end..];
    }
    out
}

/// Where the element that opens `html` ends: after its matching `</div>`.
fn close_of(html: &str) -> usize {
    let (mut depth, mut at) = (0_usize, 0_usize);
    while let Some(next) = html[at..].find(['<']) {
        at += next;
        if html[at..].starts_with("</div") {
            depth -= 1;
            at += html[at..].find('>').map_or(html.len() - at, |end| end + 1);
            if depth == 0 {
                return at;
            }
        } else {
            if html[at..].starts_with("<div") {
                depth += 1;
            }
            at += 1;
        }
    }
    html.len()
}

/// The text inside `html`, without its tags.
fn words_of(html: &str) -> String {
    let (mut words, mut in_tag) = (String::new(), false);
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => words.push(c),
            _ => {}
        }
    }
    words
}

fn seal_lines(seal: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    // Past the box's own opening tag.
    let mut rest = &seal[seal.find('>').map_or(0, |end| end + 1)..];
    while let Some(at) = rest.find('<') {
        rest = &rest[at..];
        let tag_end = rest.find('>').unwrap_or(rest.len() - 1);
        let tag = &rest[..=tag_end];
        if rest.starts_with("<span") && tag.contains("class=\"ds-label\"") {
            let end = rest.find("</span>").unwrap_or(rest.len());
            let look = match (severity_of(tag), tag.contains("data-style=\"footnote\"")) {
                (Some("ok"), _) => "seal-line good",
                (Some("warn"), _) => "seal-line unknown",
                (None, true) => "seal-line detail",
                _ => "seal-line",
            };
            out.push((look.to_owned(), words_of(&rest[tag_end + 1..end])));
            rest = &rest[end..];
        } else if rest.starts_with("<div") {
            let end = close_of(rest);
            if tag.contains("ds-inline-banner\"") {
                let body = rest.find("ds-inline-banner-body").unwrap_or(0);
                let inner = &rest[body..end];
                let words = inner.find("</span>").map_or(inner, |close| &inner[..close]);
                let look = match severity_of(tag) {
                    Some("danger") => "seal-line bad",
                    Some("warn") => "seal-line warn",
                    _ => "seal-line",
                };
                out.push((
                    look.to_owned(),
                    words_of(&words[words.find('>').map_or(0, |at| at + 1)..]),
                ));
            }
            rest = &rest[end..];
        } else {
            rest = &rest[1..];
        }
    }
    out
}

/// The `data-severity` a tag carries.
fn severity_of(tag: &str) -> Option<&str> {
    let at = tag.find("data-severity=\"")? + "data-severity=\"".len();
    tag[at..].split('"').next()
}

/// The trust glyph's mark (`data-mark` on the head's `.trust`), once it is drawn.
pub(super) fn mark(page: &str) -> Option<String> {
    let at = page.find("class=\"trust\"")?;
    let tag = &page[at..at + page[at..].find('>')?];
    let start = tag.find("data-mark=\"")? + "data-mark=\"".len();
    tag[start..].split('"').next().map(str::to_owned)
}

/// Open the trust glyph's popover, and what it lists, as [`lines`] reads the seal's: its title
/// is not a line.
pub(super) fn trust_lines(dom: &mut VirtualDom, seen: &Seen) -> Vec<(String, String)> {
    use mail_ui_model::copy::tooltips::{ENCRYPTED, NOT_VERIFIED, SIGNED};
    let glyph = [ENCRYPTED, SIGNED, NOT_VERIFIED]
        .into_iter()
        .find_map(|name| seen.all("aria-label", name).last().copied())
        .expect("the trust glyph");
    let opened = click(dom, glyph);
    crate::ui::fixtures::settle(dom, opened);
    let page = markup(dom);
    let Some(said) = page.find("trust-said") else {
        panic!("the popover did not open:\n{page}");
    };
    let first = said + page[said..].find("class=\"ds-label\"").expect("a line");
    let open = page[..first].rfind("<div").expect("the popover's lines");
    let end = close_of(&page[open..]);
    seal_lines(&page[open..open + end])
        .into_iter()
        .skip(1)
        .collect()
}

/// Whether the reader draws a line that looks like `class` (`seal-line` alone: any line).
pub(super) fn shows(page: &str, class: &str) -> bool {
    lines(page)
        .iter()
        .any(|(look, _)| class == "seal-line" || look == class)
}

#[test]
fn a_good_signature_by_a_key_for_another_address_is_a_caution() {
    let signer = PgpKey {
        fingerprint: Fingerprint::V4([0xAB; 20]),
        key_ids: vec![],
        user_ids: vec!["Mallory <mallory@example.test>".to_owned()],
        // Delivered for the sender's address by a header the sender wrote: no user id of it.
        emails: vec!["mallory@example.test".to_owned(), BEA.to_owned()],
        key: vec![],
        source: KeySource::Imported,
        first_seen: now(),
        last_seen: now(),
        trust: KeyTrust::Unverified,
        created: None,
        expires: None,
        secret: SecretHeld::Absent,
    };
    let protected = Protected {
        encryption: Encryption::NotEncrypted,
        verification: Verification::Good {
            signer: signer.fingerprint,
            trust: KeyTrust::Unverified,
            coverage: Coverage::Whole,
        },
        signer: Some(signer),
        shown: None,
        raw: None,
    };
    let lines = said(&protected, Some(BEA));
    let tones: Vec<Tone> = lines.iter().map(|line| line.tone).collect();
    assert_eq!(tones, [Tone::Plain, Tone::Warn, Tone::Warn]);
    assert_eq!(
        lines[2].text,
        format!("Signed with a key for someone else’s address, not {BEA}")
    );
    let own = said(&protected, Some("Mallory@example.test"));
    assert!(own.iter().all(|line| line.tone != Tone::Warn), "{own:?}");
}

#[test]
fn every_verdict_is_said_in_words_and_a_bad_one_is_unmissable() {
    let signer = PgpKey {
        fingerprint: Fingerprint::V4([0xAB; 20]),
        key_ids: vec![],
        user_ids: vec!["Bea <bea@example.test>".to_owned()],
        emails: vec![BEA.to_owned()],
        key: vec![],
        source: KeySource::Imported,
        first_seen: now(),
        last_seen: now(),
        trust: KeyTrust::Unverified,
        created: None,
        expires: None,
        secret: SecretHeld::Absent,
    };
    let protected = |encryption, verification| Protected {
        encryption,
        verification,
        signer: Some(signer.clone()),
        shown: None,
        raw: None,
    };
    let good = |trust, coverage| Verification::Good {
        signer: signer.fingerprint,
        trust,
        coverage,
    };
    let line = |tone, text: &str| Said {
        tone,
        text: text.to_owned(),
    };
    let cases = [
        (
            "signed and good",
            protected(
                Encryption::NotEncrypted,
                good(KeyTrust::Unverified, Coverage::Whole),
            ),
            vec![
                line(Tone::Plain, "Not encrypted"),
                line(
                    Tone::Good,
                    "Good signature by Bea <bea@example.test> · ABAB ABAB ABAB ABAB · not verified by you",
                ),
            ],
        ),
        (
            "verified",
            protected(
                Encryption::Decrypted,
                good(KeyTrust::Verified, Coverage::Whole),
            ),
            vec![
                line(Tone::Good, "Encrypted, and decrypted for reading"),
                line(
                    Tone::Good,
                    "Good signature by Bea <bea@example.test> · ABAB ABAB ABAB ABAB · verified by you",
                ),
            ],
        ),
        (
            "bad",
            protected(
                Encryption::NotEncrypted,
                Verification::Bad {
                    coverage: Coverage::Whole,
                },
            ),
            vec![
                line(Tone::Plain, "Not encrypted"),
                line(
                    Tone::Bad,
                    "Bad signature: the message changed after signing, or the signature is forged",
                ),
            ],
        ),
        (
            "revoked since",
            protected(
                Encryption::NotEncrypted,
                Verification::Revoked {
                    signer: signer.fingerprint,
                    coverage: Coverage::Whole,
                },
            ),
            vec![
                line(Tone::Plain, "Not encrypted"),
                line(
                    Tone::Bad,
                    "Signature by Bea <bea@example.test> · ABAB ABAB ABAB ABAB, whose key has since been revoked: the message is unchanged, but whoever holds that key now may have signed it",
                ),
            ],
        ),
        (
            "revocation not checked",
            protected(
                Encryption::NotEncrypted,
                Verification::RevocationUnverified {
                    signer: signer.fingerprint,
                    coverage: Coverage::Whole,
                },
            ),
            vec![
                line(Tone::Plain, "Not encrypted"),
                line(
                    Tone::Warn,
                    "Signature by Bea <bea@example.test> · ABAB ABAB ABAB ABAB, whose key may have been revoked: the key it names to revoke it has done so, and you don’t have that key to check",
                ),
            ],
        ),
        (
            "not accepted: weak hash",
            protected(
                Encryption::NotEncrypted,
                Verification::Invalid {
                    signer: signer.fingerprint,
                    problem: SignatureProblem::WeakHash,
                    coverage: Coverage::Whole,
                },
            ),
            vec![
                line(Tone::Plain, "Not encrypted"),
                line(
                    Tone::Warn,
                    "Signature by Bea <bea@example.test> · ABAB ABAB ABAB ABAB isn’t accepted: it uses a hash too weak to trust",
                ),
            ],
        ),
        (
            "not accepted: key revoked before it signed",
            protected(
                Encryption::NotEncrypted,
                Verification::Invalid {
                    signer: signer.fingerprint,
                    problem: SignatureProblem::KeyRevoked,
                    coverage: Coverage::Whole,
                },
            ),
            vec![
                line(Tone::Plain, "Not encrypted"),
                line(
                    Tone::Bad,
                    "Signature by Bea <bea@example.test> · ABAB ABAB ABAB ABAB isn’t accepted: the key had been revoked when it was made",
                ),
            ],
        ),
        (
            "unknown key, part signed",
            protected(
                Encryption::NotEncrypted,
                Verification::UnknownKey {
                    issuer: KeyId::from([0x12; 8]),
                    coverage: Coverage::Part,
                },
            ),
            vec![
                line(Tone::Plain, "Not encrypted"),
                line(
                    Tone::Unknown,
                    "Signed by key 1212 1212 1212 1212, which you don’t have",
                ),
                line(Tone::Unknown, "Only part of this message is signed"),
            ],
        ),
        (
            "encrypted to someone else",
            protected(
                Encryption::CannotDecrypt {
                    to: vec![KeyId::from([0x34; 8])],
                },
                Verification::NoSignature,
            ),
            vec![
                line(
                    Tone::Shut,
                    "Encrypted to keys you don’t have (3434 3434 3434 3434)",
                ),
                line(Tone::Plain, "Not signed"),
            ],
        ),
        (
            "unreadable",
            protected(
                Encryption::Unreadable {
                    why: "tampered".to_owned(),
                },
                Verification::NoSignature,
            ),
            vec![
                line(Tone::Bad, "Encrypted, and couldn’t be read: tampered"),
                line(Tone::Plain, "Not signed"),
            ],
        ),
    ];
    for (case, given, want) in cases {
        assert_eq!(said(&given, Some(BEA)), want, "{case}");
    }
}

#[tokio::test]
async fn a_signed_message_says_who_signed_it_over_its_body() {
    let (store, _dir) = seeded().await;
    let secrets = mail_core::client::Vault::in_memory();
    let key = own_key(&store, &secrets).await;
    // From the address of the key that signs it.
    let raw = letter_from(ME, "owl", "the owl note is signed");
    let message = arrive(
        &store,
        sealed(
            &raw,
            Operation::Sign,
            Some(&mine(&secrets, &key).await),
            &[],
            21,
        ),
    )
    .await;
    let (mut dom, mut seen, looks) = reader_looking(store, secrets, message.thread).await;
    let page = until(&mut dom, &mut seen, |page| mark(page).is_some()).await;
    assert!(looks.reads(Read::Seal) > 0);
    // Nothing is wrong, so nothing is said under the head: the glyph says it, and its popover
    // lists what is, never "Not encrypted".
    assert_eq!(mark(&page).as_deref(), Some("signed"), "{page}");
    assert!(lines(&page).is_empty(), "{page}");
    let said = trust_lines(&mut dom, &seen);
    assert_eq!(said[0].0, "seal-line good", "{said:?}");
    assert!(
        said[0]
            .1
            .starts_with("Good signature by &#60;me@example.test&#62; · ")
            && said[0].1.ends_with("not verified by you"),
        "{said:?}"
    );
    assert!(page.contains("the owl note is signed"), "{page}");
    assert!(!page.contains("BEGIN PGP SIGNATURE"), "{page}");
}

#[tokio::test]
async fn a_signature_by_a_key_that_is_not_the_senders_is_said_over_the_body() {
    let (store, _dir) = seeded().await;
    let secrets = mail_core::client::Vault::in_memory();
    let key = own_key(&store, &secrets).await;
    let raw = letter("wren", "the wren note is from bea");
    let message = arrive(
        &store,
        sealed(
            &raw,
            Operation::Sign,
            Some(&mine(&secrets, &key).await),
            &[],
            22,
        ),
    )
    .await;
    let (mut dom, mut seen) = reader(store, secrets, message.thread).await;
    let warned = format!("Signed with a key for someone else’s address, not {BEA}");
    let page = until(&mut dom, &mut seen, |page| page.contains(&warned)).await;
    assert!(page.contains(&warned), "{page}");
}

#[tokio::test]
async fn a_bad_signature_is_said_on_the_danger_ground() {
    let (store, _dir) = seeded().await;
    let secrets = mail_core::client::Vault::in_memory();
    let key = own_key(&store, &secrets).await;
    let raw = letter("heron", "pay the heron invoice");
    let signed = sealed(
        &raw,
        Operation::Sign,
        Some(&mine(&secrets, &key).await),
        &[],
        22,
    );
    // Changed after it was signed.
    let text = String::from_utf8(signed).unwrap();
    assert!(text.contains("pay the heron invoice"));
    let tampered = text.replace("pay the heron invoice", "pay the forged invoice");
    let message = arrive(&store, tampered.into_bytes()).await;
    let (mut dom, mut seen) = reader(store, secrets, message.thread).await;
    let page = until(&mut dom, &mut seen, |page| shows(page, "seal-line")).await;
    // The one line under the head is what is wrong.
    let said = lines(&page);
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(said[0].0, "seal-line bad", "{said:?}");
    assert!(said[0].1.starts_with("Bad signature"), "{said:?}");
    assert_eq!(mark(&page).as_deref(), Some("unconfirmed"), "{page}");
    assert!(page.contains("pay the forged invoice"), "{page}");
}

#[tokio::test]
async fn a_signature_by_a_key_not_held_cannot_be_checked_and_does_not_look_good() {
    let (store, _dir) = seeded().await;
    let secrets = mail_core::client::Vault::in_memory();
    let bea = someone_elses(BEA, 23);
    let raw = letter("lynx", "the lynx is signed by bea");
    let message = arrive(&store, sealed(&raw, Operation::Sign, Some(&bea), &[], 24)).await;
    let (mut dom, mut seen) = reader(store, secrets, message.thread).await;
    let page = until(&mut dom, &mut seen, |page| mark(page).is_some()).await;
    assert_eq!(mark(&page).as_deref(), Some("unconfirmed"), "{page}");
    assert!(lines(&page).is_empty(), "nothing is wrong: {page}");
    let said = trust_lines(&mut dom, &seen);
    let issuer = mail_ui_kit::pgp::grouped(&bea.fingerprint().key_id().to_string());
    assert_eq!(
        said[0],
        (
            "seal-line unknown".to_owned(),
            format!("Signed by key {issuer}, which you don’t have")
        )
    );
    assert!(
        !said.iter().any(|(look, _)| look == "seal-line good"),
        "{said:?}"
    );
    assert!(page.contains("the lynx is signed by bea"), "{page}");
}

#[tokio::test]
async fn an_encrypted_message_shows_what_it_was_encrypted_to_say() {
    let (store, _dir) = seeded().await;
    let secrets = mail_core::client::Vault::in_memory();
    let key = own_key(&store, &secrets).await;
    let bea = someone_elses(BEA, 25);
    let raw = letter("zebra", "the zebra is under the mat");
    let to = PublicKey::from_bytes(&key.key, &crate::ui::fixtures::limits()).unwrap();
    let message = arrive(
        &store,
        sealed(&raw, Operation::SignAndEncrypt, Some(&bea), &[to], 26),
    )
    .await;
    assert!(!message.body.text().unwrap_or_default().contains("zebra"));
    let (mut dom, mut seen) = reader(store, secrets, message.thread).await;
    let page = until(&mut dom, &mut seen, |page| {
        page.contains("the zebra is under the mat") && mark(page).is_some()
    })
    .await;
    assert_eq!(mark(&page).as_deref(), Some("encrypted"), "{page}");
    let said = trust_lines(&mut dom, &seen);
    assert_eq!(
        said[0],
        (
            "seal-line good".to_owned(),
            "Encrypted, and decrypted for reading".to_owned()
        )
    );
    assert_eq!(
        said[1].0, "seal-line unknown",
        "bea's key is not held: {said:?}"
    );
    assert!(page.contains("the zebra is under the mat"), "{page}");
    assert!(
        page.contains("zebra plan"),
        "the subject from inside: {page}"
    );
    assert!(
        !page.contains("encrypted.asc"),
        "the ciphertext offered as an attachment: {page}"
    );
}

/// It has no body to show, so the reader says why where the body would be, and offers the key.
#[tokio::test]
async fn a_message_encrypted_to_a_key_not_held_says_so_over_the_reader() {
    let (store, _dir) = seeded().await;
    let secrets = mail_core::client::Vault::in_memory();
    let bea = someone_elses(BEA, 27);
    let raw = letter("ibex", "the ibex is bea's alone");
    let message = arrive(
        &store,
        sealed(&raw, Operation::Encrypt, None, &[bea.public()], 28),
    )
    .await;
    let (mut dom, mut seen) = reader(store, secrets, message.thread).await;
    let page = until(&mut dom, &mut seen, |page| !lines(page).is_empty()).await;
    let said = lines(&page);
    assert_eq!(said[0].0, "seal-line warn", "{said:?}");
    assert!(
        said[0].1.starts_with("Encrypted to keys you don’t have"),
        "{said:?}"
    );
    assert!(
        page.contains(mail_ui_model::copy::controls::IMPORT_KEY),
        "{page}"
    );
    assert!(!page.contains("the ibex is bea's alone"), "{page}");
}

/// A message to a key of mine that has a passphrase, and that key.
async fn locked(
    store: &Arc<Store>,
    secrets: &mail_core::client::Vault,
    word: &str,
    seed: u64,
) -> (Message, String, Fingerprint) {
    let passphrase = format!("{word} battery staple");
    let key = someone_elses(ME, seed)
        .with_passphrase(
            &passphrase,
            &mut rand::rngs::StdRng::seed_from_u64(seed + 1),
        )
        .unwrap();
    mail_core::client::testing::core::pgp::keys::import(
        store,
        secrets,
        key.to_armored_string().unwrap().as_bytes(),
        now(),
    )
    .await
    .unwrap();
    let raw = letter(word, &format!("the {word} sleeps at noon"));
    let message = arrive(
        store,
        sealed(&raw, Operation::Encrypt, None, &[key.public()], seed + 2),
    )
    .await;
    (message, passphrase, key.fingerprint())
}

const ASKED: &str = "Passphrase for key";

/// The passphrase field for `key`, found by its label.
fn field(seen: &Seen, key: Fingerprint) -> dioxus::core::ElementId {
    seen.one(
        "aria-label",
        &format!(
            "Passphrase: Passphrase for key {}",
            mail_ui_kit::pgp::short(key)
        ),
    )
}

#[tokio::test]
async fn a_locked_key_is_asked_for_inline_and_opens_with_its_passphrase() {
    let (store, _dir) = seeded().await;
    let secrets = mail_core::client::Vault::in_memory();
    let (message, passphrase, key) = locked(&store, &secrets, "otter", 31).await;
    let (mut dom, mut seen) = reader(store, secrets, message.thread).await;
    let page = until(&mut dom, &mut seen, |page| page.contains(ASKED)).await;
    assert!(page.contains(ASKED), "{page}");
    assert!(!page.contains("the otter sleeps at noon"), "{page}");
    assert!(!page.contains("Wrong passphrase"), "{page}");

    let mut typed = type_into(&mut dom, field(&seen, key), &passphrase);
    let page = markup(&dom);
    assert!(
        !page.contains(&passphrase),
        "the passphrase is in the markup"
    );
    let shell = SHELL.with(Cell::get).unwrap();
    let debug = dom.in_runtime(|| format!("{:?}", shell.peek()));
    assert!(
        !debug.contains(&passphrase),
        "the passphrase is in the shell"
    );

    let pressed = click(&mut dom, seen.one("aria-label", "Unlock"));
    typed = typed.merge(pressed);
    let page = until(&mut dom, &mut typed, |page| {
        page.contains("the otter sleeps at noon") && mark(page).is_some()
    })
    .await;
    assert!(page.contains("the otter sleeps at noon"), "{page}");
    assert_eq!(mark(&page).as_deref(), Some("encrypted"), "{page}");
    assert!(!page.contains(ASKED), "the field stayed: {page}");
    assert!(
        !page.contains(&passphrase),
        "the passphrase is in the markup"
    );
    let debug = dom.in_runtime(|| format!("{:?}", shell.peek()));
    assert!(
        !debug.contains(&passphrase),
        "the passphrase is in the shell"
    );
}

/// A key that arrives while it is read has every message opened again; the passphrase is not
/// asked for twice.
#[tokio::test]
async fn an_unlocked_message_stays_open_when_another_key_arrives() {
    let (store, _dir) = seeded().await;
    let secrets = mail_core::client::Vault::in_memory();
    let (message, passphrase, _) = locked(&store, &secrets, "heron", 51).await;
    let (id, body) = (message.id, message.body.raw());
    let (client, looks) = (crate::ui::fixtures::client(&store), Looks::new());
    let found = client
        .looking(&looks)
        .sealed(&secrets, id, body, now())
        .await;
    assert!(matches!(found, Opening::Locked { .. }), "{found:?}");
    let opened = client
        .looking(&looks)
        .unlocked(
            &secrets,
            id,
            body,
            mail_logic::password::Password::new(passphrase),
            now(),
        )
        .await;
    assert!(matches!(opened, Opening::Opened(_)), "{opened:?}");

    let bea = someone_elses(BEA, 53).public().to_armored_string().unwrap();
    mail_core::client::testing::core::pgp::keys::import(&store, &secrets, bea.as_bytes(), now())
        .await
        .unwrap();

    assert_eq!(
        client
            .looking(&looks)
            .sealed(&secrets, id, body, now())
            .await,
        opened
    );
}

#[tokio::test]
async fn a_wrong_passphrase_says_so_and_can_be_tried_again() {
    let (store, _dir) = seeded().await;
    let secrets = mail_core::client::Vault::in_memory();
    let (message, passphrase, key) = locked(&store, &secrets, "badger", 41).await;
    let (mut dom, mut seen) = reader(store, secrets, message.thread).await;
    until(&mut dom, &mut seen, |page| page.contains(ASKED)).await;

    type_into(&mut dom, field(&seen, key), "not the words");
    let mut after = click(&mut dom, seen.one("aria-label", "Unlock"));
    let page = until(&mut dom, &mut after, |page| {
        page.contains("Wrong passphrase")
    })
    .await;
    assert!(page.contains("Wrong passphrase."), "{page}");
    assert!(!page.contains("the badger sleeps at noon"), "{page}");

    // The field and its button are drawn again, and the right words open it.
    let seen = seen.merge(after);
    type_into(&mut dom, field(&seen, key), &passphrase);
    let mut last = click(&mut dom, seen.one("aria-label", "Unlock"));
    let page = until(&mut dom, &mut last, |page| {
        page.contains("the badger sleeps at noon")
    })
    .await;
    assert!(page.contains("the badger sleeps at noon"), "{page}");
    assert!(!page.contains("Wrong passphrase"), "{page}");
}

#[tokio::test]
async fn a_signature_on_only_part_of_a_message_says_so() {
    let (store, _dir) = seeded().await;
    let secrets = mail_core::client::Vault::in_memory();
    let key = own_key(&store, &secrets).await;
    let signed = sealed(
        &letter_from(ME, "crane", "the crane part is signed"),
        Operation::Sign,
        Some(&mine(&secrets, &key).await),
        &[],
        51,
    );
    // The signed entity as a mailing list forwards it: under a multipart/mixed, beside a footer
    // nobody signed.
    let signed = String::from_utf8(signed).unwrap();
    let (head, body) = signed.split_once("\r\n\r\n").unwrap();
    let content_type = head
        .split("\r\n")
        .skip_while(|line| !line.to_ascii_lowercase().starts_with("content-type:"))
        .take_while(|line| {
            line.to_ascii_lowercase().starts_with("content-type:") || line.starts_with([' ', '\t'])
        })
        .collect::<Vec<_>>()
        .join("\r\n");
    let raw = format!(
        "From: {ME}\r\nTo: me@example.test\r\nSubject: crane list\r\n\
         Message-ID: <crane-{}@example.test>\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"outer\"\r\n\r\n\
         --outer\r\n{content_type}\r\n\r\n{body}\r\n--outer\r\n\
         Content-Type: text/plain\r\n\r\nunsubscribe from the crane list\r\n--outer--\r\n",
        uuid::Uuid::new_v4()
    );
    let message = arrive(&store, raw.into_bytes()).await;
    let (mut dom, mut seen) = reader(store, secrets, message.thread).await;
    let page = until(&mut dom, &mut seen, |page| mark(page).is_some()).await;
    assert_eq!(mark(&page).as_deref(), Some("signed"), "{page}");
    let said = trust_lines(&mut dom, &seen);
    assert_eq!(said[0].0, "seal-line good", "{said:?}");
    assert_eq!(
        said.last().unwrap(),
        &(
            "seal-line unknown".to_owned(),
            "Only part of this message is signed".to_owned()
        )
    );
    assert!(page.contains("the crane part is signed"), "{page}");
}

#[tokio::test]
async fn a_plain_message_says_nothing_and_a_seal_says_how_it_went() {
    let (store, _dir) = seeded().await;
    let secrets = mail_core::client::Vault::in_memory();
    let plain = arrive(&store, letter("finch", "no openpgp here").into_bytes()).await;
    let (mut dom, mut seen, looks) =
        reader_looking(store.clone(), secrets.clone(), plain.thread).await;
    let page = until(&mut dom, &mut seen, |_| looks.reads(Read::Seal) > 0).await;
    assert!(!page.contains("class=\"seal"), "{page}");

    let key = own_key(&store, &secrets).await;
    let (locked_one, _, _) = locked(&store, &secrets, "stoat", 61).await;
    let (mut dom, mut seen) = reader(store.clone(), secrets.clone(), locked_one.thread).await;
    let mut page = until(&mut dom, &mut seen, |page| page.contains(ASKED)).await;
    let raw = letter("wren", "wren");
    let bad = String::from_utf8(sealed(
        &raw,
        Operation::Sign,
        Some(&mine(&secrets, &key).await),
        &[],
        62,
    ))
    .unwrap()
    .replace("\r\nwren\r\n", "\r\nwrong\r\n");
    let bad = arrive(&store, bad.into_bytes()).await;
    let (mut dom, mut seen) = reader(store, secrets, bad.thread).await;
    page += &until(&mut dom, &mut seen, |page| shows(page, "seal-line bad")).await;
    assert!(shows(&page, "seal-line bad"), "{page}");
    let drawn = seals(&page);
    assert!(
        drawn.contains("unlock-field") && shows(&drawn, "seal-line bad"),
        "{drawn}"
    );
}

/// Every `div.seal` in `page`, whole: what this module draws, and nothing of the reader around it.
pub(super) fn seals(page: &str) -> String {
    let mut out = String::new();
    let mut rest = page;
    while let Some(at) = rest.find("class=\"seal\"") {
        rest = &rest[rest[..at].rfind('<').unwrap_or(at)..];
        let mut depth = 0usize;
        let mut end = 0;
        while end < rest.len() {
            if rest.as_bytes()[end..].starts_with(b"<div") {
                depth += 1;
            } else if rest.as_bytes()[end..].starts_with(b"</div>") {
                depth -= 1;
                if depth == 0 {
                    end += "</div>".len();
                    break;
                }
            }
            end += 1;
        }
        out.push_str(&rest[..end]);
        rest = &rest[end..];
    }
    out
}
