use super::*;
use crate::rule::put_vacation;
use crate::testing;
use jiff::Timestamp;
use mail_domain::{DateRange, Vacation};

async fn open() -> (tempfile::TempDir, crate::Store, AccountId) {
    let folder = tempfile::tempdir().unwrap();
    let store = crate::Store::open(&folder.path().join("mail.db"))
        .await
        .unwrap();
    let ada = testing::id("ada");
    testing::add(&store, &ada, "ada@example.test").await;
    (folder, store, ada)
}

fn reply(account: &AccountId) -> Vacation {
    Vacation {
        account: account.clone(),
        subject: "Away".into(),
        body: "Back on Monday.".into(),
        days: 7,
        addresses: vec!["ada@example.test".into()],
        from: None,
        during: DateRange::default(),
    }
}

async fn keep(store: &crate::Store, account: &AccountId, vacation: Option<&Vacation>) {
    let mut write = store.write().await.unwrap();
    put_vacation(&mut write, account, vacation, Timestamp::UNIX_EPOCH)
        .await
        .unwrap();
    write.commit().await.unwrap();
}

async fn now_owed(store: &crate::Store, account: &AccountId) -> Option<Owed> {
    let mut read = store.read().await.unwrap();
    owed(&mut read, account, ServerCopy::Reply).await.unwrap()
}

async fn sent(store: &crate::Store, account: &AccountId) -> Change {
    let mut read = store.read().await.unwrap();
    change(&mut read, account, ServerCopy::Reply)
        .await
        .unwrap()
        .unwrap()
}

async fn take(store: &crate::Store, account: &AccountId, change: Change) {
    let mut write = store.write().await.unwrap();
    taken(&mut write, account, ServerCopy::Reply, change)
        .await
        .unwrap();
    write.commit().await.unwrap();
}

async fn refuse(store: &crate::Store, account: &AccountId, change: Change, again: Again) {
    let mut write = store.write().await.unwrap();
    let why = Refusal::Said("not now".to_owned());
    refused(&mut write, account, ServerCopy::Reply, change, &why, again)
        .await
        .unwrap();
    write.commit().await.unwrap();
}

#[tokio::test]
async fn a_reply_kept_or_switched_off_is_owed_until_the_server_takes_that_change() {
    let (_folder, store, ada) = open().await;
    let reply = reply(&ada);

    keep(&store, &ada, None).await;
    assert_eq!(
        now_owed(&store, &ada).await,
        None,
        "nothing was kept, so there is nothing to tell"
    );
    keep(&store, &ada, Some(&reply)).await;
    assert!(
        now_owed(&store, &ada).await.is_some(),
        "on, and not yet sent"
    );
    let on = sent(&store, &ada).await;
    take(&store, &ada, on).await;
    assert_eq!(now_owed(&store, &ada).await, None);

    keep(&store, &ada, None).await;
    let off = sent(&store, &ada).await;
    assert!(
        now_owed(&store, &ada).await.is_some(),
        "off, and not yet sent"
    );
    keep(&store, &ada, None).await;
    assert!(
        now_owed(&store, &ada).await.is_some(),
        "off twice is still owed"
    );

    // Changed while the server was being asked.
    keep(&store, &ada, Some(&reply)).await;
    take(&store, &ada, off).await;
    assert!(now_owed(&store, &ada).await.is_some());
    refuse(&store, &ada, off, Again::Never).await;
    let owed = now_owed(&store, &ada).await.unwrap();
    assert_eq!((owed.refused, owed.again), (None, Again::Now));
}

#[tokio::test]
async fn a_refusal_is_kept_until_a_change_or_a_sign_in() {
    let (_folder, store, ada) = open().await;
    let reply = reply(&ada);
    keep(&store, &ada, Some(&reply)).await;
    let on = sent(&store, &ada).await;
    let later = Again::At(Timestamp::from_second(60).unwrap());
    refuse(&store, &ada, on, later).await;
    refuse(&store, &ada, on, Again::Never).await;
    let owed = now_owed(&store, &ada).await.unwrap();
    assert_eq!(owed.failures, 2);
    assert_eq!(owed.again, Again::Never);
    assert_eq!(owed.refused, Some(Refusal::Said("not now".to_owned())));

    let mut write = store.write().await.unwrap();
    forgive(&mut write, &ada).await.unwrap();
    write.commit().await.unwrap();
    let owed = now_owed(&store, &ada).await.unwrap();
    assert_eq!(
        (owed.failures, owed.again, owed.refused),
        (0, Again::Now, None)
    );
}

/// Two sends at once: the slower, older one ends last and has written over the newer, so it is
/// owed again.
#[tokio::test]
async fn an_older_send_that_ends_last_leaves_the_newer_change_owed() {
    let (_folder, store, ada) = open().await;
    let reply = reply(&ada);
    keep(&store, &ada, Some(&reply)).await;
    let old = sent(&store, &ada).await;
    keep(&store, &ada, None).await;
    let new = sent(&store, &ada).await;
    take(&store, &ada, new).await;
    take(&store, &ada, old).await;
    assert!(now_owed(&store, &ada).await.is_some());
}

#[tokio::test]
async fn an_off_with_nothing_there_is_dropped_and_the_missing_service_is_remembered() {
    let (_folder, store, ada) = open().await;
    keep(&store, &ada, Some(&reply(&ada))).await;
    keep(&store, &ada, None).await;
    let off = sent(&store, &ada).await;
    let mut write = store.write().await.unwrap();
    nothing_there(&mut write, &ada, ServerCopy::Reply, off)
        .await
        .unwrap();
    write.commit().await.unwrap();
    assert_eq!(now_owed(&store, &ada).await, None);

    keep(&store, &ada, Some(&reply(&ada))).await;
    assert!(now_owed(&store, &ada).await.is_some());
    let mut read = store.read().await.unwrap();
    assert!(
        found_none(&mut read, &ada, ServerCopy::Reply)
            .await
            .unwrap()
    );
}
