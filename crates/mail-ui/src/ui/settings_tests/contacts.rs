//! The book in the window, against a real store in a temporary directory: the editor's writes,
//! ⌘K's import and export, and how cheap a suggestion is.

use std::sync::Arc;

use mail_core::client::testing::core::contacts::Origin;
use mail_core::client::testing::{Store, seed};
use mail_domain::*;

use crate::ui::fixtures::acct_account;
use mail_core::client::Client;
use mail_ui_kit::book;

/// The user's own address. It is on every message they sent, so the book learns it as theirs.
pub(in crate::ui) const ME: &str = "dave.me@example.test";
/// Added by hand and never written to.
pub(in crate::ui) const ADDED: &str = "dara.quinn@example.test";
/// Written to twice, so ranked above anyone only heard from.
pub(in crate::ui) const WRITTEN: &str = "daniel@example.test";
/// Heard from once.
pub(in crate::ui) const HEARD: &str = "dana@example.test";
/// A no-reply sender, never written to: never suggested.
pub(in crate::ui) const NO_REPLY: &str = "no-reply@daily.example.test";

fn at(day: i64) -> jiff::Timestamp {
    jiff::Timestamp::from_second(1_700_000_000 + day * 86_400)
        .unwrap_or_else(|why| panic!("a real instant: {why}"))
}

fn addr(name: Option<&str>, email: &str) -> Address {
    Address {
        name: name.map(str::to_owned),
        email: email.parse().unwrap(),
    }
}

/// Message `n`, in `mailbox`, from `from` to `to`, `day` days in.
fn message(n: u128, day: i64, mailbox: MailboxRole, from: Address, to: Vec<Address>) -> Message {
    Message {
        id: MessageId::from_uuid(uuid::Uuid::from_u128(n)),
        thread: ThreadId::from_uuid(uuid::Uuid::from_u128(n + 1_000_000)),
        account: acct_account(),
        key: MessageKey::Rfc(
            mail_domain::RfcMessageId::parse(&format!("m{n}@example.test")).unwrap(),
        ),
        date: at(day),
        from: Some(from),
        reply_to: vec![],
        to,
        cc: vec![],
        bcc: vec![],
        subject: format!("message {n}"),
        in_reply_to: None,
        references: vec![],
        rfc_message_id: None,
        read: ReadState::Unread,
        star: Star::Unstarred,
        flag: mail_domain::Hue::Red,
        marks: Default::default(),
        mailbox,
        labels: vec![],
        body: Body::Absent,
        attachments: vec![],
    }
}

async fn deliver(store: &Store, m: &Message) {
    let path = if m.mailbox == MailboxRole::Sent {
        "Sent"
    } else {
        "INBOX"
    };
    let uid = (m.id.as_uuid().as_u128() % 1_000_000) as u32;
    mail_core::client::testing::core::write::ingest(
        store,
        &acct_account(),
        Ingest {
            mailbox: MailboxRef {
                account: acct_account(),
                path: path.to_owned(),
            },
            validity: UidValidity::Same,
            cursor: None,
            messages: vec![Fetched {
                remote: RemoteRef::Imap {
                    mailbox: path.to_owned(),
                    uidvalidity: 7,
                    uid,
                },
                key: m.key.clone(),
                raw: BlobHash::of(b"raw message"),
                message: m.clone(),
            }],
            flags: vec![],
            flag_colors: Vec::new(),
            reply_marks: Vec::new(),
            labels: vec![],
            label_names: Vec::new(),
            provider_threads: Vec::new(),
            gone: vec![],
        },
        &[],
        jiff::Timestamp::now(),
    )
    .await
    .unwrap_or_else(|why| panic!("ingest {}: {why}", m.subject));
}

/// A store whose book holds one of each: an entry added by hand, one written to, one heard
/// from, a no-reply sender and the user's own address — every one of them matching "da".
pub(in crate::ui) async fn the_book() -> (Arc<Store>, tempfile::TempDir) {
    let (dir, store) = seed::open().await;
    seed::add(&store, &acct_account(), ME).await;
    seed::add_identity(&store, &acct_account(), ME, IsDefault::Default).await;
    seed::folders(&store, &acct_account(), &["INBOX", "Sent"]).await;
    let me = || addr(Some("Dave"), ME);
    let sent = |n, day, to: &str, name| {
        message(n, day, MailboxRole::Sent, me(), vec![addr(Some(name), to)])
    };
    let got = |n, day, from: Address| message(n, day, MailboxRole::Inbox, from, vec![me()]);
    deliver(&store, &sent(1, 1, WRITTEN, "Daniel Brook")).await;
    deliver(&store, &sent(2, 2, WRITTEN, "Daniel Brook")).await;
    deliver(&store, &got(3, 3, addr(Some("Dana Okafor"), HEARD))).await;
    deliver(&store, &got(4, 4, addr(Some("Daily Digest"), NO_REPLY))).await;
    // A copy the user sent themselves.
    deliver(&store, &got(5, 5, me())).await;
    mail_core::client::testing::in_write!(store, |write| {
        mail_core::client::testing::core::contacts::add(&mut write, ADDED, Some("Dara Quinn"))
            .await
            .unwrap_or_else(|why| panic!("a contact by hand: {why}"))
    });
    (Arc::new(store), dir)
}

async fn named(client: &Client, address: &str) -> Option<(Option<String>, Origin)> {
    client
        .stored()
        .contact(address)
        .await
        .unwrap_or_else(|why| panic!("read {address}: {why}"))
        .map(|contact| (contact.name, contact.origin))
}

/// How many contacts the book offers.
async fn offered(client: &Client) -> usize {
    client
        .stored()
        .contacts_matching("", 1_000_000)
        .await
        .unwrap_or_else(|why| panic!("read the book: {why}"))
        .len()
}

/// A card as another client exports it: vCard 3.0, folded, with a name in Chinese.
const CARD: &str = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:王小明\r\nN:王;小明;;;\r\n\
                    EMAIL;TYPE=INTERNET:xiaoming.wang@example.test\r\nEND:VCARD\r\n";

#[tokio::test]
async fn a_name_in_chinese_survives_import_then_export() {
    let (store, _dir) = the_book().await;
    let client = crate::ui::fixtures::client(&store);
    let out = tempfile::tempdir().unwrap_or_else(|why| panic!("a temp dir: {why}"));
    let before = offered(&client).await;

    let said = book::import(&client, CARD.as_bytes())
        .await
        .unwrap_or_else(|why| panic!("import: {why}"));
    assert!(said.contains("imported 1 addresses from 1 cards"), "{said}");
    assert_eq!(offered(&client).await, before + 1);
    assert_eq!(
        named(&client, "xiaoming.wang@example.test").await,
        Some((Some("王小明".to_owned()), Origin::Manual))
    );

    let first = book::export(&client, out.path())
        .await
        .unwrap_or_else(|why| panic!("export: {why}"));
    assert_eq!(first, out.path().join(book::EXPORT_NAME));
    let text = std::fs::read_to_string(&first).unwrap_or_else(|why| panic!("read back: {why}"));
    assert!(text.contains("FN:王小明"), "{text}");
    assert!(text.contains("xiaoming.wang@example.test"), "{text}");

    // A second export never writes over the first.
    let second = book::export(&client, out.path())
        .await
        .unwrap_or_else(|why| panic!("export again: {why}"));
    assert_ne!(second, first);
    assert_eq!(
        std::fs::read_to_string(&first).unwrap_or_default(),
        text,
        "the first file changed"
    );

    // And the file read back into an empty book gives the same name.
    let (fresh, _fresh_dir) = the_book().await;
    let fresh = crate::ui::fixtures::client(&fresh);
    book::import(&fresh, text.as_bytes())
        .await
        .unwrap_or_else(|why| panic!("re-import: {why}"));
    assert_eq!(
        named(&fresh, "xiaoming.wang@example.test").await,
        Some((Some("王小明".to_owned()), Origin::Manual))
    );
}

/// Timing, not correctness, so not run by default: `cargo test -p mail-ui suggestion_is_cheap
/// -- --ignored --nocapture`. What the composer's decision to ask on every keystroke rests on.
#[tokio::test]
#[ignore = "prints how long a suggestion takes at ten thousand contacts"]
async fn a_suggestion_is_cheap_enough_for_every_keystroke() {
    let (store, _dir) = the_book().await;
    let client = crate::ui::fixtures::client(&store);
    let mut held = 0;
    for size in [1_000, 10_000] {
        for n in held..size {
            client
                .stored()
                .put_contact(
                    &format!("person{n}@host{}.example.test", n % 50),
                    Some(&format!("Person {n} Surname{}", n % 300)),
                    &Origin::Manual,
                )
                .await
                .unwrap_or_else(|why| panic!("contact {n}: {why}"));
        }
        held = size;
        for typed in ["d", "pe", "person 12", "surname2", "host7.example", "zz"] {
            let started = std::time::Instant::now();
            let rounds = 50u32;
            for _ in 0..rounds {
                let _ = book::suggest(&client, typed).await;
            }
            println!(
                "{size:>6} {typed:>14}: {:?} per suggestion",
                started.elapsed() / rounds
            );
        }
    }
}
