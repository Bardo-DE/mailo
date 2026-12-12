use mail_domain::AccountId;

use super::*;
use crate::fixture::{self, at, bare_thread, committed, id, open};
use crate::{Areas, Store, Topics};

const DAY_MS: i64 = 86_400_000;

async fn with_threads(count: usize) -> (tempfile::TempDir, Store, Vec<ThreadId>) {
    let (dir, store) = open().await;
    let ada: AccountId = id("ada");
    fixture::add(&store, &ada, "ada@example.test").await;
    let mut threads = Vec::new();
    for _ in 0..count {
        threads.push(bare_thread(&store, &ada).await);
    }
    (dir, store, threads)
}

async fn listed(store: &Store) -> Vec<ThreadId> {
    let mut read = store.read().await.unwrap();
    recent(&mut read)
        .await
        .unwrap()
        .into_iter()
        .map(|opened| opened.thread)
        .collect()
}

#[tokio::test]
async fn the_newest_open_is_first_and_each_conversation_is_listed_once() {
    let (_dir, store, t) = with_threads(4).await;
    assert!(listed(&store).await.is_empty());
    let (recorded, topics) = committed!(store, w => {
        let mut all = true;
        for (thread, ms) in [(t[0], 10), (t[1], 20), (t[2], 30)] {
            all &= record(&mut w, thread, at(ms)).await.unwrap();
        }
        all
    });
    assert!(recorded);
    assert!(topics.threads.contains(&t[0]) && topics.threads.contains(&t[2]));
    assert_eq!(listed(&store).await, [t[2], t[1], t[0]]);

    committed!(store, w => record(&mut w, t[0], at(40)).await.unwrap());
    assert_eq!(
        listed(&store).await,
        [t[0], t[2], t[1]],
        "opened again, it moves up"
    );

    let (recorded, topics) = committed!(store, w => record(&mut w, t[1], at(5)).await.unwrap());
    assert!(
        !recorded && topics.is_empty(),
        "an older time than the kept one changes nothing"
    );
    assert_eq!(listed(&store).await, [t[0], t[2], t[1]]);

    committed!(store, w => record(&mut w, t[3], at(40)).await.unwrap());
    let mut tied = [t[0], t[3]];
    tied.sort_by_key(|thread| *thread.as_uuid());
    assert_eq!(listed(&store).await[..2], tied, "a tie goes by thread id");

    let mut read = store.read().await.unwrap();
    let first = recent(&mut read).await.unwrap()[2];
    assert_eq!(
        first,
        Opened {
            thread: t[2],
            at: at(30)
        }
    );
}

#[tokio::test]
async fn what_was_opened_over_ninety_days_before_the_latest_open_is_forgotten() {
    let (_dir, store, t) = with_threads(4).await;
    committed!(store, w => {
        record(&mut w, t[0], at(0)).await.unwrap();
        record(&mut w, t[1], at(30 * DAY_MS)).await.unwrap();
        record(&mut w, t[2], at(89 * DAY_MS)).await.unwrap();
    });
    assert_eq!(
        listed(&store).await,
        [t[2], t[1], t[0]],
        "all within ninety days"
    );

    committed!(store, w => record(&mut w, t[3], at(90 * DAY_MS)).await.unwrap());
    assert_eq!(
        listed(&store).await,
        [t[3], t[2], t[1], t[0]],
        "exactly ninety days stays"
    );

    let (_, topics): (bool, Topics) =
        committed!(store, w => record(&mut w, t[3], at(90 * DAY_MS + 1)).await.unwrap());
    assert_eq!(
        listed(&store).await,
        [t[3], t[2], t[1]],
        "a millisecond past, the oldest goes"
    );
    assert!(
        topics.threads.contains(&t[0]),
        "and the thread that left History is touched"
    );

    committed!(store, w => record(&mut w, t[3], at(125 * DAY_MS)).await.unwrap());
    assert_eq!(listed(&store).await, [t[3], t[2]]);
}

#[tokio::test]
async fn a_conversation_the_store_does_not_hold_is_not_recorded_and_one_removed_leaves() {
    let (_dir, store, t) = with_threads(1).await;
    let (recorded, topics) =
        committed!(store, w => record(&mut w, ThreadId::generate(), at(10)).await.unwrap());
    assert!(!recorded && topics.areas == Areas::empty() && topics.is_empty());
    committed!(store, w => record(&mut w, t[0], at(20)).await.unwrap());
    assert_eq!(listed(&store).await, [t[0]]);
    committed!(store, w => {
        use crate::transaction::sealed::Sealed;
        sqlx::query("DELETE FROM thread WHERE id = ?")
            .bind(codec::id_blob(t[0].as_uuid()))
            .execute(w.connection())
            .await
            .unwrap();
    });
    assert!(listed(&store).await.is_empty());
}

#[tokio::test]
async fn history_survives_reopening_the_database() {
    let (dir, store, t) = with_threads(2).await;
    committed!(store, w => {
        record(&mut w, t[1], at(10)).await.unwrap();
        record(&mut w, t[0], at(20)).await.unwrap();
    });
    drop(store);
    let reopened = Store::open(&dir.path().join("mail.db")).await.unwrap();
    assert_eq!(listed(&reopened).await, [t[0], t[1]]);
}
