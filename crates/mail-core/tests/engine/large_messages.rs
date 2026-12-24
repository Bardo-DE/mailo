//! A large IMAP message arrives as its text, and its attachment waits on the server.
//!
//! The pieces each have their own tests — the backend turns `BODYSTRUCTURE` into a tree,
//! `mail_domain::mime` rebuilds a message from sections, the store records a part as held. This is the
//! engine putting them together: which sections it asks for, what it stores, when it falls back
//! to fetching the message whole, and the download when someone opens the attachment.
//!
//! The backend is scripted rather than a server: what is asserted is the engine's decisions, and
//! every wire format involved is tested where it is parsed.

use crate::fixture::{acct_account, inbox, now};
use mail_core::engine::AccountEngine;
use mail_core::fixtures::{in_read, in_write, seed};
use mail_core::runtime::Arrival;
use mail_core::{Store, read};
use mail_domain::*;
use mail_proto::{Backend, IoReady, Progress, ProtoError, ProtoOutcome};
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

const HEADER: &str = "From: Ada <ada@example.test>\r\nTo: me@example.test\r\nSubject: The report\r\nMessage-ID: <report@example.test>\r\nDate: Tue, 14 Nov 2023 22:13:20 +0000\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"mix\"\r\n\r\n";
const TEXT_MIME: &str = "Content-Type: text/plain; charset=utf-8\r\n\r\n";
const TEXT: &str = "The numbers are attached.";
const PDF_MIME: &str = "Content-Type: application/pdf; name=\"report.pdf\"\r\nContent-Disposition: attachment; filename=\"report.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\n";
/// `%PDF-1.4` in base64. The server's figure below says nine megabytes, which is the point.
const PDF: &str = "JVBERi0xLjQ=";

fn remote() -> RemoteRef {
    RemoteRef::Imap {
        mailbox: "INBOX".to_owned(),
        uidvalidity: 1,
        uid: 7,
    }
}

fn tree() -> PartTree {
    PartTree::Multipart {
        section: mail_domain::Section::root(),
        subtype: "mixed".to_owned(),
        boundary: "mix".to_owned(),
        parts: vec![
            PartTree::Leaf {
                section: "1".parse().unwrap(),
                mime: mail_domain::media_type::parse("text/plain"),
                octets: TEXT.len() as u64,
                attachment: false,
            },
            PartTree::Leaf {
                section: "2".parse().unwrap(),
                mime: mail_domain::media_type::parse("application/pdf"),
                octets: 9_000_000,
                attachment: true,
            },
        ],
    }
}

fn section(name: &str) -> Vec<u8> {
    match name {
        "HEADER" => HEADER,
        "1.MIME" => TEXT_MIME,
        "1" => TEXT,
        "2.MIME" => PDF_MIME,
        "2" => PDF,
        other => panic!("asked for a section the message does not have: {other}"),
    }
    .as_bytes()
    .to_vec()
}

fn whole() -> Vec<u8> {
    format!("{HEADER}--mix\r\n{TEXT_MIME}{TEXT}\r\n--mix\r\n{PDF_MIME}{PDF}\r\n--mix--\r\n")
        .into_bytes()
}

/// What the engine asked for, in order.
type Asked = Arc<Mutex<Vec<String>>>;

struct Scripted {
    caps: AccountCaps,
    asked: Asked,
    /// A server that fails producing a structure.
    structure_fails: bool,
}

impl Backend for Scripted {
    fn begin(&mut self, op: ProtoOp) -> Progress<ProtoOutcome> {
        match op {
            ProtoOp::FetchStructure { .. } => {
                self.asked.lock().unwrap().push("structure".to_owned());
                if self.structure_fails {
                    return Progress::Failed(ProtoError::Malformed("server crashed".to_owned()));
                }
                Progress::Done(ProtoOutcome::Structures(vec![(remote(), tree())]))
            }
            ProtoOp::FetchSections { remote, sections } => {
                self.asked.lock().unwrap().push(format!(
                    "sections {}",
                    sections
                        .iter()
                        .map(|s| s.as_str())
                        .collect::<Vec<_>>()
                        .join(" ")
                ));
                let parts = sections
                    .iter()
                    .map(|s| (s.to_string(), section(s.as_str())))
                    .collect();
                Progress::Done(ProtoOutcome::Sections { remote, parts })
            }
            ProtoOp::FetchBody { remotes } => {
                self.asked.lock().unwrap().push("whole".to_owned());
                Progress::Done(ProtoOutcome::Fetched {
                    items: remotes.into_iter().map(|r| (r, whole())).collect(),
                    flags: Vec::new(),
                    flag_colors: Vec::new(),
                    label_names: Vec::new(),
                })
            }
            other => panic!("not scripted: {other:?}"),
        }
    }

    fn feed(&mut self, _: IoReady) -> Progress<ProtoOutcome> {
        unreachable!("every op above is answered without I/O")
    }

    fn caps(&self) -> &AccountCaps {
        &self.caps
    }
}

/// Somewhere for the engine to connect before it asks the backend anything. Nothing is read or
/// written: the backend answers every op without I/O.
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

struct Fixture {
    engine: AccountEngine<Scripted>,
    store: Arc<Store>,
    asked: Asked,
    _dir: tempfile::TempDir,
}

async fn fixture(structure_fails: bool) -> Fixture {
    let (dir, store) = seed::open().await;
    let store = Arc::new(store);
    seed::add(&store, &acct_account(), "me@example.test").await;
    // What the header pass left: the message listed and its size, with no body yet.
    mail_core::runtime::absorb(
        &store,
        acct_account(),
        inbox(),
        None,
        vec![Arrival {
            remote: remote(),
            raw: HEADER.as_bytes().to_vec(),
        }],
        true,
        now(),
    )
    .await
    .unwrap();
    let held = the_message(&store).await.id;
    in_write!(store, |write| mail_store::message::hold_server_sizes(
        &mut write,
        &[(held, 9_000_500)]
    )
    .await
    .unwrap());

    let caps = AccountCaps {
        labels: ServerLabels::LocalOnly,
        threads: ServerThreads::Jwz,
        watch: WatchMode::Idle,
        archive: ArchiveMeans::LocalOnly,
        folders: FolderRoles::default(),
        condstore: Condstore::Absent,
        move_ext: MoveExt::Absent,
        expunge: ExpungeMeans::Forbidden,
        top: Supported::Absent,
        pipelining: Supported::Absent,
        connections: ConnectionBudget { max: 1 },
        observed_at: now(),
    };
    let plan = AccountPlan {
        address: "me@example.test".to_owned(),
        incoming: Incoming::Imap(Endpoint {
            host: "127.0.0.1".to_owned(),
            port: somewhere_to_connect(),
            tls: Tls::Plaintext,
        }),
        outgoing: Outgoing::Smtp(Endpoint {
            host: "127.0.0.1".to_owned(),
            port: 1,
            tls: Tls::Plaintext,
        }),
        auth: AuthPlan::Password {
            username: Username::SameAsAddress,
            sasl: vec![SaslMech::Plain],
        },
        identities: Vec::new(),
    };
    let asked: Asked = Arc::default();
    let backend = Scripted {
        caps,
        asked: asked.clone(),
        structure_fails,
    };
    let engine = AccountEngine::new(
        acct_account(),
        plan,
        backend,
        store.clone(),
        mail_core::secrets::Vault::in_memory(),
    );
    Fixture {
        engine,
        store,
        asked,
        _dir: dir,
    }
}

async fn the_message(store: &Store) -> Message {
    let id = seed::message_ids(store, &acct_account()).await.remove(0);
    in_read!(store, |reader| read::message(&mut reader, id)
        .await
        .unwrap()
        .unwrap())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_large_message_arrives_without_its_attachment() {
    let mut it = fixture(false).await;
    let cancel = CancellationToken::new();

    let report = it
        .engine
        .fetch_bodies(&inbox(), &cancel, now(), 10)
        .await
        .unwrap();
    assert_eq!(report.bodies_fetched, 1, "{:?}", report.needs_attention);

    assert_eq!(
        *it.asked.lock().unwrap(),
        ["structure", "sections HEADER 1.MIME 1 2.MIME"],
        "the attachment's content is the one thing not asked for, and nothing is fetched whole"
    );
    let message = the_message(&it.store).await;
    assert_eq!(message.body.text(), Some(TEXT));
    assert_eq!(message.attachments.len(), 1);
    assert_eq!(message.attachments[0].name, "report.pdf");
    assert_eq!(
        message.attachments[0].content,
        PartContent::Remote {
            section: "2".parse().unwrap()
        }
    );
    assert_eq!(message.attachments[0].size, 9_000_000);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opening_the_attachment_downloads_and_decodes_it() {
    let mut it = fixture(false).await;
    let cancel = CancellationToken::new();
    it.engine
        .fetch_bodies(&inbox(), &cancel, now(), 10)
        .await
        .unwrap();
    it.asked.lock().unwrap().clear();
    let id = the_message(&it.store).await.id;

    let blob = it
        .engine
        .fetch_part(id, &"2".parse().unwrap(), &cancel)
        .await
        .unwrap();

    assert_eq!(*it.asked.lock().unwrap(), ["sections 2.MIME 2"]);
    let bytes = in_read!(it.store, |reader| mail_store::blob::get(&mut reader, &blob)
        .await
        .unwrap()
        .expect("the part is stored"));
    assert_eq!(
        bytes, b"%PDF-1.4",
        "stored decoded, not as the base64 that was fetched"
    );
    let message = the_message(&it.store).await;
    assert_eq!(message.attachments[0].content, PartContent::Held(blob));
    assert_eq!(
        message.attachments[0].size, 8,
        "the real size replaces the server's figure"
    );
}

/// A server that fails to produce a structure. The message still arrives, whole.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_that_cannot_describe_the_message_sends_it_whole() {
    let mut it = fixture(true).await;
    let cancel = CancellationToken::new();

    let report = it
        .engine
        .fetch_bodies(&inbox(), &cancel, now(), 10)
        .await
        .unwrap();

    assert_eq!(report.bodies_fetched, 1, "{:?}", report.needs_attention);
    assert_eq!(*it.asked.lock().unwrap(), ["structure", "whole"]);
    let message = the_message(&it.store).await;
    assert_eq!(message.attachments[0].name, "report.pdf");
    assert!(message.attachments[0].is_here(), "held, as before");
}

/// One that could not be read is left alone for a day, and does not use up the pass's allowance:
/// a mailbox that begins with such messages would otherwise fetch nothing, pass after pass.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_that_could_not_be_read_rests_without_taking_anothers_place() {
    let mut it = fixture(false).await;
    let newer = RemoteRef::Imap {
        mailbox: "INBOX".to_owned(),
        uidvalidity: 1,
        uid: 8,
    };
    let raw = HEADER
        .replace("report@", "newer@")
        .replace("14 Nov", "15 Nov");
    mail_core::runtime::absorb(
        &it.store,
        acct_account(),
        inbox(),
        None,
        vec![Arrival {
            remote: newer.clone(),
            raw: raw.into_bytes(),
        }],
        true,
        now(),
    )
    .await
    .unwrap();
    in_write!(it.store, |write| mail_store::remote::unreadable::mark(
        &mut write,
        &acct_account(),
        &[newer],
        now()
    )
    .await
    .unwrap());
    let cancel = CancellationToken::new();
    let day = jiff::SignedDuration::from_hours(25);
    for (at, asked) in [
        (now(), "the older, by its parts"),
        (now() + day, "the newer, whole"),
    ] {
        it.asked.lock().unwrap().clear();
        let report = it
            .engine
            .fetch_bodies(&inbox(), &cancel, at, 1)
            .await
            .unwrap();
        assert_eq!(report.bodies_fetched, 1, "{asked}");
        let parted = it.asked.lock().unwrap()[0] == "structure";
        assert_eq!(parted, asked.starts_with("the older"), "{asked}");
    }
}
