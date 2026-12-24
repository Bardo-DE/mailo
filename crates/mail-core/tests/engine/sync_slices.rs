//! A first sync lands as a list that keeps growing, not one jump at the end.
//!
//! The engine asks for a band's headers in slices and keeps each before asking for the next. The
//! server here records what the store held when each slice was asked for: that is what a person
//! watching the list would have seen. The store's own commits are counted too.

use crate::fixture::{acct_account, idle_only, inbox, now};
use crate::imap_fake::{self, Inbox, Want};
use mail_core::fixtures::{in_read, seed};
use mail_core::runtime::ImapEngine;
use mail_core::{Store, Topics};
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast::{self, error::TryRecvError};
use tokio_util::sync::CancellationToken;

fn header(uid: u32) -> String {
    format!(
        "From: Ada <ada@example.test>\r\nTo: me@example.test\r\nSubject: Mail {uid}\r\nMessage-ID: <m{uid}@example.test>\r\nDate: Tue, 14 Nov 2023 22:13:20 +0000\r\n\r\n"
    )
}

/// One entry per fetch of headers: the uids asked for, and how many messages were stored by then.
type Asked = Arc<Mutex<Vec<(Vec<u32>, usize)>>>;

/// How many messages `store` holds at this instant.
///
/// What a person watching the list would have seen is what the store holds as the slice is asked
/// for, so the count is read there, on a thread given up for it. Every test here runs on the
/// multi-threaded runtime.
fn held_now(store: &Store) -> usize {
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(stored(store)))
}

struct Fixture {
    engine: ImapEngine,
    store: Arc<Store>,
    asked: Asked,
    _dir: tempfile::TempDir,
}

/// An inbox of `count` messages. The pass is stopped by the token once that many slices have been
/// asked for.
async fn fixture(count: u32, stop_after: Option<(usize, CancellationToken)>) -> Fixture {
    let (dir, store) = seed::open().await;
    let store = Arc::new(store);
    seed::add(&store, &acct_account(), "me@example.test").await;
    let asked: Asked = Arc::default();
    let (seen, recorded) = (store.clone(), asked.clone());
    let (port, _) = imap_fake::serve(Inbox {
        held: (1..=count).map(|uid| (uid, 1_000)).collect(),
        answer: Arc::new(move |uids, want| {
            assert_eq!(*want, Want::Header, "a first sync asks for headers alone");
            let stored = held_now(&seen);
            let mut asked = recorded.lock().unwrap();
            asked.push((uids.to_vec(), stored));
            if let Some((slices, stop)) = &stop_after
                && asked.len() >= *slices
            {
                stop.cancel();
            }
            Some(uids.iter().map(|uid| vec![header(*uid)]).collect())
        }),
    })
    .await;
    let engine = ImapEngine::new(
        acct_account(),
        imap_fake::plan(port),
        imap_fake::backend(acct_account(), idle_only(now())),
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
    let mut it = fixture(120, Some((2, cancel.clone()))).await;

    it.engine.sync(&inbox(), &cancel, now(), 200).await.unwrap();
    let kept = stored(&it.store).await;
    assert_eq!(
        kept, 25,
        "the slice that came before the stop is kept, and not the one it cut short"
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
    let again: usize = asked[2..].iter().map(|(uids, _)| uids.len()).sum();
    assert_eq!(again, 95, "nothing already stored is fetched again");
}
