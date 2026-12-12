//! A first sync lands as a list that keeps growing, not one jump at the end.
//!
//! The engine asks for a band's headers in slices and keeps each before asking for the next. The
//! backend here is scripted, and records what the store held when each slice was asked for: that is
//! what a person watching the list would have seen. The store's own commits are counted too.

use crate::fixture::{acct_account, inbox, now};
use mail_core::engine::AccountEngine;
use mail_core::fixtures::{in_read, seed};
use mail_core::{Store, Topics};
use mail_domain::*;
use mail_proto::{Backend, IoReady, Progress, ProtoOutcome};
use std::sync::{Arc, Mutex, OnceLock};
use tokio::sync::broadcast::{self, error::TryRecvError};
use tokio_util::sync::CancellationToken;

fn remote(uid: u32) -> RemoteRef {
    RemoteRef::Imap {
        mailbox: "INBOX".to_owned(),
        uidvalidity: 1,
        uid,
    }
}

fn raw(uid: u32) -> Vec<u8> {
    format!(
        "From: Ada <ada@example.test>\r\nTo: me@example.test\r\nSubject: Mail {uid}\r\nMessage-ID: <m{uid}@example.test>\r\nDate: Tue, 14 Nov 2023 22:13:20 +0000\r\n\r\nHello\r\n"
    )
    .into_bytes()
}

/// One entry per `FetchHeaders`: the uids asked for, and how many messages were stored by then.
type Asked = Arc<Mutex<Vec<(Vec<u32>, usize)>>>;

struct Scripted {
    caps: AccountCaps,
    count: u32,
    asked: Asked,
    store: Arc<OnceLock<Arc<Store>>>,
    /// Stop the pass once this many slices have been asked for.
    stop_after: Option<(usize, CancellationToken)>,
}

impl Scripted {
    /// How many messages the store holds at this instant.
    ///
    /// The backend is asked for a slice by a call that cannot wait, and what a person watching the
    /// list would have seen is what the store holds as the slice is asked for, so the count is
    /// read there, on a thread given up for it. Every test here runs on the multi-threaded runtime.
    fn stored(&self) -> usize {
        let store = self.store.get().unwrap().clone();
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current()
                .block_on(seed::message_ids(&store, &acct_account()))
                .len()
        })
    }
}

impl Backend for Scripted {
    fn begin(&mut self, op: ProtoOp) -> Progress<ProtoOutcome> {
        match op {
            ProtoOp::FetchEnvelopes { mailbox, .. } => {
                Progress::Done(ProtoOutcome::Ingested(Box::new(Ingest {
                    mailbox,
                    validity: UidValidity::Same,
                    cursor: Some(SyncCursor::Imap {
                        uidvalidity: 1,
                        uidnext: self.count + 1,
                        modseq: None,
                    }),
                    messages: Vec::new(),
                    flags: Vec::new(),
                    flag_colors: Vec::new(),
                    labels: Vec::new(),
                    label_names: Vec::new(),
                    provider_threads: Vec::new(),
                    gone: Vec::new(),
                })))
            }
            ProtoOp::FetchHeaders { remotes } => {
                let uids: Vec<u32> = remotes
                    .iter()
                    .map(|r| match r {
                        RemoteRef::Imap { uid, .. } => *uid,
                        other => panic!("{other:?}"),
                    })
                    .collect();
                let stored = self.stored();
                let mut asked = self.asked.lock().unwrap();
                asked.push((uids.clone(), stored));
                if let Some((n, tx)) = &self.stop_after
                    && asked.len() >= *n
                {
                    tx.cancel();
                }
                Progress::Done(ProtoOutcome::Fetched {
                    items: uids.iter().map(|u| (remote(*u), raw(*u))).collect(),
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

    /// The listing is in server order, oldest first.
    fn surveyed(&self) -> Vec<(RemoteRef, u64)> {
        (1..=self.count).map(|u| (remote(u), 1_000)).collect()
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

async fn fixture(count: u32, stop_after: Option<(usize, CancellationToken)>) -> Fixture {
    let (dir, store) = seed::open().await;
    let store = Arc::new(store);
    seed::add(&store, &acct_account(), "me@example.test").await;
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
    let cell = Arc::new(OnceLock::new());
    #[expect(
        clippy::unused_result_ok,
        reason = "the cell is new and empty, so setting it cannot be refused"
    )]
    cell.set(store.clone()).ok();
    let backend = Scripted {
        caps,
        count,
        asked: asked.clone(),
        store: cell,
        stop_after,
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

/// How many commits `heard` has been told of since it was last asked, a lapse counting as the
/// commits it missed.
fn commits(heard: &mut broadcast::Receiver<Topics>) -> usize {
    std::iter::from_fn(|| match heard.try_recv() {
        Ok(_) => Some(1),
        Err(TryRecvError::Lagged(missed)) => Some(usize::try_from(missed).unwrap_or(usize::MAX)),
        Err(TryRecvError::Empty | TryRecvError::Closed) => None,
    })
    .sum()
}

/// How many messages the store holds.
async fn stored(store: &Store) -> usize {
    seed::message_ids(store, &acct_account()).await.len()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_mail_lands_in_slices_newest_first() {
    let mut it = fixture(120, None).await;
    let mut heard = it.store.subscribe();
    let cancel = CancellationToken::new();

    let report = it.engine.sync(&inbox(), &cancel, now(), 200).await.unwrap();
    assert_eq!(report.headers_fetched, 120, "{:?}", report.needs_attention);

    let asked = std::mem::take(&mut *it.asked.lock().unwrap());
    let sizes: Vec<usize> = asked.iter().map(|(uids, _)| uids.len()).collect();
    assert_eq!(sizes, [25, 50, 45]);
    assert_eq!(
        asked[0].0,
        (96..=120).rev().collect::<Vec<u32>>(),
        "the first rows are the newest"
    );
    let stored_by_then: Vec<usize> = asked.iter().map(|(_, stored)| *stored).collect();
    assert_eq!(
        stored_by_then,
        [0, 25, 75],
        "each slice is kept before the next is asked for"
    );
    assert_eq!(stored(&it.store).await, 120);
    assert!(
        commits(&mut heard) >= 3,
        "the store published a commit per slice, not one at the end"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_few_new_messages_are_still_one_fetch_and_one_commit() {
    let mut it = fixture(5, None).await;
    let cancel = CancellationToken::new();
    // The survey's own commit is not what is counted.
    it.engine.sync(&inbox(), &cancel, now(), 200).await.unwrap();
    let asked = it.asked.lock().unwrap();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].0.len(), 5);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_pass_keeps_its_slices_and_the_next_one_finishes_the_rest() {
    let cancel = CancellationToken::new();
    let mut it = fixture(120, Some((1, cancel.clone()))).await;

    it.engine.sync(&inbox(), &cancel, now(), 200).await.unwrap();
    let kept = stored(&it.store).await;
    assert_eq!(
        kept, 25,
        "the slice asked for before the stop is kept, and no more"
    );
    assert_eq!(
        in_read!(it.store, |read| mail_store::sync::held_through(
            &mut read,
            &inbox()
        )
        .await
        .unwrap()),
        None,
        "the mailbox is not marked fully held"
    );

    // The next pass fetches only what is missing.
    let cancel = CancellationToken::new();
    it.engine.sync(&inbox(), &cancel, now(), 200).await.unwrap();
    assert_eq!(stored(&it.store).await, 120);
    let asked = it.asked.lock().unwrap();
    let again: usize = asked[1..].iter().map(|(uids, _)| uids.len()).sum();
    assert_eq!(again, 95, "nothing already stored is fetched again");
}
