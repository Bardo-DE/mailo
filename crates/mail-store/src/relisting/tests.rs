use super::*;
use crate::{remote, testing};
use mail_domain::{RemoteRef, ThreadId};

#[tokio::test]
async fn only_what_the_new_listing_did_not_name_is_left_over() {
    let folder = tempfile::tempdir().unwrap();
    let store = crate::Store::open(&folder.path().join("mail.db"))
        .await
        .unwrap();
    let ada = testing::id("ada");
    testing::add(&store, &ada, "ada@example.test").await;
    let records = [
        testing::record(&ada, ThreadId::generate(), 1),
        testing::record(&ada, ThreadId::generate(), 2),
        testing::record(&ada, ThreadId::generate(), 3),
    ];
    testing::put(&store, &records).await;
    testing::folders(&store, &ada, &["INBOX"]).await;
    let at = |id: &str| RemoteRef::Graph {
        mailbox: "INBOX".to_owned(),
        id: id.to_owned(),
    };
    testing::remote_at(&store, &ada, &at("one"), records[0].id).await;
    testing::remote_at(&store, &ada, &at("two"), records[1].id).await;
    let inbox = MailboxRef {
        account: ada.clone(),
        path: "INBOX".to_owned(),
    };

    let mut write = store.write().await.unwrap();
    begin(&mut write, &inbox).await.unwrap();
    remote::reset_folder(&mut write, &ada, "INBOX")
        .await
        .unwrap();
    remote::put(&mut write, &ada, &at("one again"), records[0].id)
        .await
        .unwrap();
    write.commit().await.unwrap();

    let mut write = store.write().await.unwrap();
    assert!(waits(&mut write, &inbox).await.unwrap());
    // The second is gone; the third was never in the folder.
    assert_eq!(left(&mut write, &inbox).await.unwrap(), [records[1].id]);
    assert!(!waits(&mut write, &inbox).await.unwrap());
}
