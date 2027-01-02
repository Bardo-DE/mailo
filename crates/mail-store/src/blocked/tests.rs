use mail_domain::SenderPattern;
use mail_logic::rules::server::ServerCopy;

use super::*;
use crate::fixture::{self, at, committed, id, open};
use crate::owed;

#[tokio::test]
async fn a_sender_is_listed_once_and_every_account_is_owed_the_change() {
    let (_dir, store) = open().await;
    let (ada, bob) = (id("ada"), id("bob"));
    fixture::add(&store, &ada, "ada@example.test").await;
    fixture::add(&store, &bob, "bob@example.test").await;
    let spam = SenderPattern::parse("@spam.example").unwrap();
    let (first, _) = committed!(store, w => add(&mut w, &spam, at(1)).await);
    let (again, _) = committed!(store, w => add(&mut w, &spam, at(2)).await);
    assert_eq!(
        (first.unwrap(), again.unwrap()),
        (Added::New, Added::Already)
    );
    let mut read = store.read().await.unwrap();
    assert_eq!(list(&mut read).await.unwrap(), std::slice::from_ref(&spam));
    for account in [&ada, &bob] {
        assert!(
            owed::owed(&mut read, account, ServerCopy::Rules)
                .await
                .unwrap()
                .is_some(),
            "{account:?} is not owed the block"
        );
    }
    drop(read);

    let (removed, _) = committed!(store, w => remove(&mut w, &spam).await);
    removed.unwrap();
    assert!(
        list(&mut store.read().await.unwrap())
            .await
            .unwrap()
            .is_empty()
    );
}
