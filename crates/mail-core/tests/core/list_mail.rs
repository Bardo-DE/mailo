//! Mail held before its list headers were kept: read from the stored bytes.

use crate::support::{account, now, store};
use mail_core::Store;
use mail_core::fixtures::seed;
use mail_core::list_mail::read_held;
use mail_domain::{Filter, ThreadId, Via};
use mail_store::message::{self, Body, Record};
use mail_store::thread::{Place, Scope};
use tokio_util::sync::CancellationToken;

/// A message held whole as `raw`.
async fn held(store: &Store, n: u32, raw: &str) -> Record {
    let blob = seed::put_blob(store, raw.as_bytes()).await;
    let mut record = seed::record(&account(), ThreadId::generate(), n);
    record.body = Body::Whole {
        raw: blob,
        text: None,
    };
    seed::put(store, std::slice::from_ref(&record)).await;
    record
}

#[tokio::test]
async fn mail_already_held_is_read_once_and_then_found_by_its_list() {
    let (_dir, store) = store().await;
    let listed = held(&store, 1, "List-Unsubscribe: <mailto:u@x.test>\r\n\r\nhi").await;
    let direct = held(&store, 2, "From: a@x.test\r\n\r\nhi").await;
    let everywhere = Scope {
        account: None,
        place: Place::Everywhere,
    };
    let count = async |filter: &Filter| {
        let mut read = store.read().await.unwrap();
        mail_store::filter::count(&mut read, filter, &everywhere, now())
            .await
            .unwrap()
    };
    let not = Filter::Not(Box::new(Filter::MailingList));
    assert_eq!(count(&Filter::MailingList).await, 0);
    assert_eq!(count(&not).await, 0, "unknown is neither");

    let go = CancellationToken::new();
    assert_eq!(read_held(&store, usize::MAX, &go).await.unwrap(), 2);
    assert_eq!(count(&Filter::MailingList).await, 1);
    assert_eq!(count(&not).await, 1);
    let mut read = store.read().await.unwrap();
    assert_eq!(
        message::via_of(&mut read, listed.id).await.unwrap(),
        Via::List
    );
    assert_eq!(
        message::via_of(&mut read, direct.id).await.unwrap(),
        Via::Direct
    );
    assert_eq!(read_held(&store, usize::MAX, &go).await.unwrap(), 0);
}
