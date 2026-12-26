//! The words of attached files: found once read, read on from where a run stopped, and gone with
//! their message.

use crate::support::{account, now, store};
use mail_core::Store;
use mail_core::attachment_words::read_held;
use mail_core::fixtures::seed;
use mail_domain::{Filter, Inline, MessageId, PageReq, TextMatch, ThreadId};
use mail_logic::attachment_text::Limits;
use mail_store::message::{self, Content, Part, Record};
use mail_store::thread::{Place, Scope};
use tokio_util::sync::CancellationToken;

/// A message with one text file saying `words`, held.
async fn saying(store: &Store, n: u32, words: &str) -> Record {
    let blob = seed::put_blob(store, words.as_bytes()).await;
    let mut record = seed::record(&account(), ThreadId::generate(), n);
    record.parts = vec![Part {
        name: Some(format!("notes{n}.txt")),
        mime: "text/plain".to_owned(),
        size: words.len() as u64,
        inline: Inline::Attached,
        content: Content::Held(blob),
    }];
    seed::put(store, std::slice::from_ref(&record)).await;
    record
}

/// The threads a search for `word` finds, and which of them in which file.
async fn found(store: &Store, word: &str) -> Vec<(ThreadId, String)> {
    let filter = Filter::Text(TextMatch::Contains(word.to_owned()));
    let mut read = store.read().await.unwrap();
    let everywhere = Scope {
        account: None,
        place: Place::Everywhere,
    };
    let page = PageReq {
        after: None,
        limit: 10,
    };
    let threads: Vec<ThreadId> = seed::listed(&mut read, &filter, &everywhere, now(), &page)
        .await
        .unwrap()
        .items
        .into_iter()
        .map(|row| row.id)
        .collect();
    let files = mail_store::search::attachments::found_in(&mut read, &filter, &threads)
        .await
        .unwrap();
    files.into_iter().collect()
}

async fn erase(store: &Store, id: MessageId) {
    let mut write = store.write().await.unwrap();
    message::delete(&mut write, &[id]).await.unwrap();
    write.commit().await.unwrap();
}

#[tokio::test]
async fn reading_goes_on_after_a_restart_and_erasing_a_message_erases_its_files_words() {
    let (dir, first) = store().await;
    let older = saying(&first, 1, "kumquat harvest").await;
    let newer = saying(&first, 2, "persimmon harvest").await;
    assert_eq!(found(&first, "harvest").await, []);

    // Told to stop before it begins, it reads nothing.
    let stopped = CancellationToken::new();
    stopped.cancel();
    let none = read_held(&first, &Limits::default(), usize::MAX, &stopped)
        .await
        .unwrap();
    assert_eq!(none, 0);
    // One file, the newest message's; then the process ends.
    assert_eq!(
        read_held(&first, &Limits::default(), 1, &CancellationToken::new())
            .await
            .unwrap(),
        1
    );
    let path = first.path().to_owned();
    first.close().await;
    let again = Store::open(&path).await.unwrap();
    assert_eq!(
        found(&again, "harvest").await,
        [(newer.thread, "notes2.txt".to_owned())]
    );
    assert_eq!(
        read_held(
            &again,
            &Limits::default(),
            usize::MAX,
            &CancellationToken::new()
        )
        .await
        .unwrap(),
        1,
        "only what was left"
    );
    assert_eq!(found(&again, "kumquat").await.len(), 1);

    erase(&again, older.id).await;
    assert_eq!(found(&again, "kumquat").await, []);
    assert_eq!(
        mail_store::testing::indexed_files(&again).await,
        1,
        "the erased message's words are out of the index"
    );
    drop(dir);
}
