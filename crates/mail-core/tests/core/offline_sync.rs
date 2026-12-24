//! An account kept offline in full: a pass fetches the attachments a large message left on the
//! server, largest last, and an account not kept so leaves them there.
//!
//! One whole pass through `sync::drive`, against a scripted IMAP backend: two large messages
//! arrive as headers, then as their text with their attachments left behind,
//! and then, only with the setting on, each attachment on its own. What is asserted is which
//! parts the pass asked the server for, in what order, and what the store says is held after.

use crate::support::{account, caps, now};
use mail_core::Store;
use mail_core::engine::AccountEngine;
use mail_core::fixtures::{in_read, seed};
use mail_core::sync;
use mail_core::sync::report::{AccountReport, PassEnd};
use mail_domain::*;
use mail_logic::accounts::Configured;
use mail_logic::offline::Keep;
use mail_proto::{Backend, IoReady, Progress, ProtoOutcome};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

fn inbox() -> MailboxRef {
    MailboxRef {
        account: account(),
        path: "INBOX".to_owned(),
    }
}

fn at(uid: u32) -> RemoteRef {
    RemoteRef::Imap {
        mailbox: "INBOX".to_owned(),
        uidvalidity: 1,
        uid,
    }
}

/// The two messages: uid 7 carries a 9 MB PDF as "2" and a 2 MB archive as "3"; uid 8 a 3 MB
/// PDF as "2". Sizes are the server's figures; the bytes behind them are a few.
/// An attachment: its section, its type, and the server's figure for its size.
type Part = (&'static str, &'static str, u64);

const MESSAGES: [(u32, &[Part]); 2] = [
    (
        7,
        &[
            ("2", "application/pdf", 9_000_000),
            ("3", "application/zip", 2_000_000),
        ],
    ),
    (8, &[("2", "application/pdf", 3_000_000)]),
];

fn header(uid: u32) -> String {
    format!(
        "From: Ada <ada@example.test>\r\nTo: me@example.test\r\nSubject: Report {uid}\r\nMessage-ID: <report-{uid}@example.test>\r\nDate: Tue, 14 Nov 2023 22:13:{uid:02} +0000\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"mix\"\r\n\r\n"
    )
}

fn parts_of(uid: u32) -> &'static [Part] {
    MESSAGES
        .iter()
        .find(|(u, _)| *u == uid)
        .map(|(_, parts)| *parts)
        .unwrap_or_else(|| panic!("no message {uid}"))
}

const TEXT: &str = "The numbers are attached.";

fn tree(uid: u32) -> PartTree {
    let mut parts = vec![PartTree::Leaf {
        section: "1".parse().unwrap(),
        mime: mail_domain::media_type::parse("text/plain"),
        octets: TEXT.len() as u64,
        attachment: false,
    }];
    parts.extend(
        parts_of(uid)
            .iter()
            .map(|(section, mime, octets)| PartTree::Leaf {
                section: section.parse().unwrap(),
                mime: mail_domain::media_type::parse(mime),
                octets: *octets,
                attachment: true,
            }),
    );
    PartTree::Multipart {
        section: mail_domain::Section::root(),
        subtype: "mixed".to_owned(),
        boundary: "mix".to_owned(),
        parts,
    }
}

fn section(uid: u32, name: &str) -> Vec<u8> {
    let bytes = match name {
        "HEADER" => header(uid),
        "1.MIME" => "Content-Type: text/plain; charset=utf-8\r\n\r\n".to_owned(),
        "1" => TEXT.to_owned(),
        other => {
            let (part, mime) = other.split_once('.').unwrap_or((other, ""));
            let (_, kind, _) = parts_of(uid)
                .iter()
                .find(|(s, _, _)| *s == part)
                .unwrap_or_else(|| panic!("message {uid} has no section {other}"));
            match mime {
                "MIME" => format!(
                    "Content-Type: {kind}; name=\"part{part}\"\r\nContent-Disposition: attachment; filename=\"part{part}\"\r\nContent-Transfer-Encoding: base64\r\n\r\n"
                ),
                // `%PDF-1.4`, whatever the part claims to be.
                _ => "JVBERi0xLjQ=".to_owned(),
            }
        }
    };
    bytes.into_bytes()
}

fn uid(remote: &RemoteRef) -> u32 {
    match remote {
        RemoteRef::Imap { uid, .. } => *uid,
        other => panic!("IMAP only here: {other:?}"),
    }
}

/// Every attachment fetched on its own, as `uid:section`, in the order asked.
type Asked = Arc<Mutex<Vec<String>>>;

struct Scripted {
    caps: AccountCaps,
    parts: Asked,
}

impl Backend for Scripted {
    fn begin(&mut self, op: ProtoOp) -> Progress<ProtoOutcome> {
        Progress::Done(match op {
            ProtoOp::FetchEnvelopes { mailbox, .. }
            | ProtoOp::FetchFlags { mailbox, .. }
            | ProtoOp::ListRemote { mailbox, .. } => ProtoOutcome::Ingested(Box::new(Ingest {
                mailbox,
                validity: UidValidity::Same,
                cursor: Some(SyncCursor::Imap {
                    uidvalidity: 1,
                    uidnext: 9,
                    modseq: None,
                }),
                messages: Vec::new(),
                flags: Vec::new(),
                flag_colors: Vec::new(),
                labels: Vec::new(),
                label_names: Vec::new(),
                provider_threads: Vec::new(),
                gone: Vec::new(),
            })),
            ProtoOp::FetchHeaders { remotes } => ProtoOutcome::Fetched {
                items: remotes
                    .into_iter()
                    .map(|r| {
                        let raw = header(uid(&r)).into_bytes();
                        (r, raw)
                    })
                    .collect(),
                flags: Vec::new(),
                flag_colors: Vec::new(),
                label_names: Vec::new(),
            },
            ProtoOp::FetchStructure { remotes } => ProtoOutcome::Structures(
                remotes
                    .into_iter()
                    .map(|r| (r.clone(), tree(uid(&r))))
                    .collect(),
            ),
            ProtoOp::FetchSections { remote, sections } => {
                let n = uid(&remote);
                // A part on its own is its header and its content and nothing else; the first
                // fetch of a large message always asks for the message's own header too.
                if let [mime, content] = sections.as_slice()
                    && mime.as_str() == format!("{content}.MIME")
                {
                    self.parts.lock().unwrap().push(format!("{n}:{content}"));
                }
                let parts = sections
                    .iter()
                    .map(|s| (s.to_string(), section(n, s.as_str())))
                    .collect();
                ProtoOutcome::Sections { remote, parts }
            }
            ProtoOp::FetchBody { remotes } => panic!("fetched whole, not by part: {remotes:?}"),
            _ => ProtoOutcome::Applied,
        })
    }

    fn feed(&mut self, _: IoReady) -> Progress<ProtoOutcome> {
        unreachable!("every op above is answered without I/O")
    }

    fn caps(&self) -> &AccountCaps {
        &self.caps
    }

    /// The server's listing: both messages, well over the size above which a message is
    /// fetched by its parts.
    fn surveyed(&self) -> Vec<(RemoteRef, u64)> {
        vec![(at(7), 11_000_500), (at(8), 3_000_500)]
    }
}

/// A port that accepts and says nothing: a pass connects before it asks the backend anything.
fn somewhere_to_connect() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for sock in listener.incoming().flatten() {
            held.push(sock);
        }
    });
    port
}

struct Passed {
    report: AccountReport,
    parts: Vec<String>,
    store: Arc<Store>,
    /// The folder the store lives in, kept as long as the pass's outcome is.
    _dir: TempDir,
}

/// One first-sync pass of the account, kept as `keep`.
async fn one_pass(keep: Keep) -> Passed {
    let (dir, store) = seed::open().await;
    seed::add(&store, &account(), "me@example.test").await;
    let store = Arc::new(store);
    let port = somewhere_to_connect();
    let plan = AccountPlan {
        address: "me@example.test".to_owned(),
        incoming: Incoming::Imap(Endpoint {
            host: "127.0.0.1".to_owned(),
            port,
            tls: Tls::Plaintext,
        }),
        outgoing: Outgoing::Smtp(Endpoint {
            host: "127.0.0.1".to_owned(),
            port,
            tls: Tls::Plaintext,
        }),
        auth: AuthPlan::Password {
            username: Username::SameAsAddress,
            sasl: vec![SaslMech::Plain],
        },
        identities: Vec::new(),
    };
    let parts: Asked = Arc::default();
    let mut engine = AccountEngine::new(
        account(),
        plan.clone(),
        Scripted {
            caps: caps(),
            parts: parts.clone(),
        },
        store.clone(),
        mail_core::secrets::Vault::in_memory(),
    );
    let account = Configured {
        id: account(),
        address: "me@example.test".to_owned(),
        plan,
        caps: caps(),
        keep,
        every: mail_logic::offline::Every::default(),
        window: mail_logic::offline::Window::default(),
        remove: mail_logic::offline::Remove::default(),
        junk: mail_logic::junk::Policy::default(),
    };
    let cancel = CancellationToken::new();
    let report = match sync::drive(&mut engine, &account, &[inbox()], &cancel, now()).await {
        PassEnd::Finished(report) => report,
        other => panic!("the pass did not run to its end: {other:?}"),
    };
    let parts = parts.lock().unwrap().clone();
    Passed {
        report,
        parts,
        store,
        _dir: dir,
    }
}

async fn messages(store: &Store) -> Vec<Message> {
    let mut read = store.read().await.unwrap();
    let mut found = Vec::new();
    for id in seed::message_ids(store, &account()).await {
        found.push(
            mail_core::read::message(&mut read, id)
                .await
                .unwrap()
                .expect("a stored message reads"),
        );
    }
    found
}

async fn offline(store: &Store) -> mail_store::message::Offline {
    in_read!(store, |read| mail_store::message::offline(
        &mut read,
        &account()
    )
    .await
    .unwrap())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kept_offline_every_part_is_fetched_largest_last() {
    let passed = one_pass(Keep::Everything).await;

    assert_eq!(
        passed.report.counts.bodies_fetched, 2,
        "{:?}",
        passed.report.trouble
    );
    assert_eq!(
        passed.parts,
        ["7:3", "8:2", "7:2"],
        "every attachment, the 2 MB one first and the 9 MB one last"
    );
    assert_eq!(passed.report.counts.parts_fetched, 3);
    let offline = offline(&passed.store).await;
    assert_eq!(
        (offline.messages, offline.held, offline.parts_remote),
        (2, 2, 0),
        "both messages are here in full"
    );
    // Only the parts are held: the stored message is still the one rebuilt from its parts,
    // which export and forward tell from the whole one by its bytes.
    for message in messages(&passed.store).await {
        let raw = message.body.raw().expect("a body");
        let bytes = in_read!(passed.store, |read| mail_store::blob::get(&mut read, &raw)
            .await
            .unwrap()
            .expect("the blob is held"));
        assert!(
            mail_domain::mime::left_on_server(&bytes),
            "{}",
            message.subject
        );
        assert!(
            message.attachments.iter().all(|a| a.blob().is_some()),
            "{:?}",
            message.attachments
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn not_kept_offline_no_large_part_is_fetched() {
    let passed = one_pass(Keep::Bodies).await;

    assert_eq!(
        passed.report.counts.bodies_fetched, 2,
        "{:?}",
        passed.report.trouble
    );
    assert_eq!(passed.parts, Vec::<String>::new());
    assert_eq!(passed.report.counts.parts_fetched, 0);
    let offline = offline(&passed.store).await;
    assert_eq!(
        (offline.messages, offline.held, offline.parts_remote),
        (2, 0, 3),
        "the text is here and the attachments wait on the server"
    );
    assert_eq!(offline.remote_bytes, 14_000_000);
}

#[tokio::test]
async fn the_offline_command_sets_one_account_and_says_where_each_stands() {
    let config = tempfile::tempdir().unwrap();
    let (_dir, store) = seed::open().await;
    let mut read = store.read().await.unwrap();
    let accounts = [(account(), "me@example.test".to_owned())];
    assert_eq!(
        mail_core::offline::load(config.path()).of(account()),
        Keep::Bodies
    );
    let standing = mail_core::offline::standing(
        Some(config.path()),
        &mut read,
        &accounts,
        Some("ME@example.test"),
        Some(Keep::Everything),
    )
    .await
    .unwrap();
    assert_eq!(
        standing,
        vec![mail_core::offline::Standing {
            address: "me@example.test".to_owned(),
            keep: Keep::Everything,
            counted: Default::default(),
        }]
    );
    assert_eq!(
        mail_core::offline::load(config.path()).of(account()),
        Keep::Everything
    );
    let nobody = mail_core::offline::standing(
        Some(config.path()),
        &mut read,
        &accounts,
        Some("nobody@example.test"),
        None,
    )
    .await;
    assert!(nobody.is_err(), "{nobody:?}");
}
