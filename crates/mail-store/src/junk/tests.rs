use super::*;
use crate::Store;
use crate::fixture::{self, bare_message, bare_thread, committed, id, open};

fn words(of: &[&str]) -> Vec<String> {
    of.iter().map(|word| (*word).to_owned()).collect()
}

async fn ada() -> (tempfile::TempDir, Store, AccountId) {
    let (dir, store) = open().await;
    let ada = id("ada");
    fixture::add(&store, &ada, "ada@example.test").await;
    (dir, store, ada)
}

async fn messages(store: &Store, account: &AccountId, count: usize) -> Vec<MessageId> {
    let thread = bare_thread(store, account).await;
    let mut made = Vec::new();
    for _ in 0..count {
        made.push(bare_message(store, account, thread).await);
    }
    made
}

/// What the account's filter holds of `ask`: the totals and each word's counts.
async fn held(
    store: &Store,
    account: &AccountId,
    ask: &[&str],
) -> (u64, u64, Vec<(String, u64, u64)>) {
    let mut read = store.read().await.unwrap();
    let counts = counts(&mut read, account, &words(ask)).await.unwrap();
    (counts.spam, counts.ham, counts.words)
}

fn both(spam: u64, ham: u64) -> (u64, u64, Vec<(String, u64, u64)>) {
    (
        spam,
        ham,
        vec![
            ("prize".to_owned(), spam, ham),
            ("winner".to_owned(), spam, ham),
        ],
    )
}

#[tokio::test]
async fn a_message_is_counted_once_and_a_changed_mind_takes_the_first_count_back() {
    let (_dir, store, ada) = ada().await;
    let m = messages(&store, &ada, 2).await;
    let prize = words(&["prize", "winner"]);
    let steps = [
        (m[0], Judged::Spam, Learned::New),
        (m[0], Judged::Spam, Learned::Unchanged),
        (m[1], Judged::Spam, Learned::New),
        (m[0], Judged::Ham, Learned::Turned),
    ];
    let mut seen = Vec::new();
    for (message, judged, learned) in steps {
        let (did, topics) =
            committed!(store, w => learn(&mut w, &ada, message, &prize, judged).await.unwrap());
        assert_eq!(did, learned);
        assert!(topics.is_empty(), "the counts are nothing a listener shows");
        seen.push(held(&store, &ada, &["prize", "winner"]).await);
    }
    assert_eq!(seen, [both(1, 0), both(1, 0), both(2, 0), both(1, 1)]);
}

#[tokio::test]
async fn one_accounts_counts_are_not_anothers() {
    let (_dir, store, ada) = ada().await;
    fixture::add(&store, &id("bob"), "bob@example.test").await;
    let m = messages(&store, &ada, 1).await;
    committed!(store, w => learn(&mut w, &ada, m[0], &words(&["prize"]), Judged::Spam).await.unwrap());
    assert_eq!(held(&store, &id("bob"), &["prize"]).await, (0, 0, vec![]));
    assert_eq!(
        held(&store, &ada, &["prize"]).await,
        (1, 0, vec![("prize".to_owned(), 1, 0)])
    );
}

#[tokio::test]
async fn a_changed_mind_takes_back_the_words_it_was_learned_with_and_forgetting_takes_them_all() {
    let (_dir, store, ada) = ada().await;
    let m = messages(&store, &ada, 1).await[0];
    // Learned from its headers alone, then again once its body had come.
    committed!(store, w => learn(&mut w, &ada, m, &words(&["prize"]), Judged::Spam).await.unwrap());
    let (turned, _) = committed!(store, w =>
        learn(&mut w, &ada, m, &words(&["prize", "winner"]), Judged::Ham).await.unwrap());
    assert_eq!(turned, Learned::Turned);
    // Only "prize" was ever counted as spam, so only it was taken back.
    assert_eq!(held(&store, &ada, &["prize", "winner"]).await, both(0, 1));

    let (wrong, _) = committed!(store, w => forget(&mut w, &ada, m, Judged::Spam).await.unwrap());
    assert!(!wrong, "forgetting as the wrong verdict does nothing");
    let (right, _) = committed!(store, w => forget(&mut w, &ada, m, Judged::Ham).await.unwrap());
    assert!(right);
    assert_eq!(held(&store, &ada, &["prize", "winner"]).await, both(0, 0));
    let (again, _) = committed!(store, w => forget(&mut w, &ada, m, Judged::Ham).await.unwrap());
    assert!(!again);

    let (learned, _) = committed!(store, w =>
        learn(&mut w, &ada, m, &words(&["prize"]), Judged::Spam).await.unwrap());
    assert_eq!(learned, Learned::New, "learned again, it is new");
}

#[tokio::test]
async fn a_message_that_is_not_there_cannot_be_learned() {
    let (_dir, store, ada) = ada().await;
    let mut write = store.write().await.unwrap();
    let ghost = learn(
        &mut write,
        &ada,
        MessageId::generate(),
        &words(&["x"]),
        Judged::Ham,
    )
    .await;
    assert!(
        matches!(ghost, Err(StoreError::Conflict { .. })),
        "{ghost:?}"
    );
}

#[tokio::test]
async fn counts_are_looked_up_for_more_words_than_one_statement_asks_about() {
    let (_dir, store, ada) = ada().await;
    let m = messages(&store, &ada, 1).await[0];
    let many: Vec<String> = (0..1200).map(|n| format!("word{n:04}")).collect();
    committed!(store, w => learn(&mut w, &ada, m, &many, Judged::Spam).await.unwrap());
    let mut ask = many.clone();
    ask.insert(0, "never".to_owned());
    let mut read = store.read().await.unwrap();
    let got = counts(&mut read, &ada, &ask).await.unwrap();
    assert_eq!((got.spam, got.ham, got.words.len()), (1, 0, 1200));
    assert_eq!(
        got.words[0],
        ("word0000".to_owned(), 1, 0),
        "in the order asked"
    );
    assert_eq!(got.words[1199].0, "word1199");
}

#[tokio::test]
async fn a_sender_is_spared_by_the_latest_word_on_them_and_taking_it_back_restores_the_one_before()
{
    let (_dir, store, ada) = ada().await;
    let thread = mail_domain::ThreadId::generate();
    let records = [
        fixture::record(&ada, thread, 1),
        fixture::record(&ada, thread, 2),
    ];
    fixture::put(&store, &records).await;
    let m = [records[0].id, records[1].id];
    let sender = records[0].from.clone().unwrap().email.as_str().to_owned();
    let spared = async || {
        let mut read = store.read().await.unwrap();
        sender_spared(&mut read, &sender.to_uppercase())
            .await
            .unwrap()
    };
    assert!(!spared().await);
    committed!(store, w => sender_judged(&mut w, m[0], Judged::Ham).await.unwrap());
    assert!(spared().await);
    committed!(store, w => sender_judged(&mut w, m[1], Judged::Spam).await.unwrap());
    assert!(!spared().await);
    committed!(store, w => forget(&mut w, &ada, m[1], Judged::Spam).await.unwrap());
    assert!(spared().await, "the spam press was taken back");
}
