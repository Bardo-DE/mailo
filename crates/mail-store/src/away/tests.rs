use super::*;
use crate::rule::put_vacation;
use crate::testing;
use jiff::Timestamp;
use mail_domain::{DateRange, Vacation};

#[tokio::test]
async fn a_reply_switched_off_is_owed_to_the_server_until_it_is_sent_or_kept_again() {
    let folder = tempfile::tempdir().unwrap();
    let store = crate::Store::open(&folder.path().join("mail.db"))
        .await
        .unwrap();
    let ada = testing::id("ada");
    testing::add(&store, &ada, "ada@example.test").await;
    let reply = Vacation {
        account: ada.clone(),
        subject: "Away".into(),
        body: "Back on Monday.".into(),
        days: 7,
        addresses: vec!["ada@example.test".into()],
        from: None,
        during: DateRange::default(),
    };
    let keep = async |vacation: Option<&Vacation>| {
        let mut write = store.write().await.unwrap();
        put_vacation(&mut write, &ada, vacation, Timestamp::UNIX_EPOCH)
            .await
            .unwrap();
        write.commit().await.unwrap();
    };
    let owed = async || {
        let mut read = store.read().await.unwrap();
        off_unsent(&mut read, &ada).await.unwrap()
    };

    keep(None).await;
    assert!(
        !owed().await,
        "nothing was kept, so there is nothing to tell"
    );
    keep(Some(&reply)).await;
    assert!(!owed().await);
    keep(None).await;
    assert!(owed().await);
    keep(None).await;
    assert!(owed().await, "off twice is still owed");
    keep(Some(&reply)).await;
    assert!(!owed().await, "on again");
    keep(None).await;
    let mut write = store.write().await.unwrap();
    off_sent(&mut write, &ada).await.unwrap();
    write.commit().await.unwrap();
    assert!(!owed().await);
}
