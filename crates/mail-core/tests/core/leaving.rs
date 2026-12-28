//! Ending the Undo wait of what has not left (`Client::leave_now`), and what counts as not left.

use crate::support::account;
use jiff::Timestamp;
use mail_core::Store;
use mail_core::client::{Client, ClientConfig};
use mail_core::compose;
use mail_core::fixtures::{in_write, seed};
use mail_domain::*;
use mail_logic::compose::Leaves;
use std::sync::Arc;

fn at(n: i64) -> Timestamp {
    Timestamp::from_second(1_700_000_000 + n).unwrap()
}

/// A draft to Bea queued to leave as `leaves` says, `now` being when its Undo wait ends.
async fn queued(store: &Store, leaves: Leaves, now: Timestamp) -> DraftId {
    let draft = in_write!(store, |write| {
        let draft = compose::draft_new(
            &mut write,
            account(),
            &[Address::new("bea@example.test".parse().unwrap())],
            "lunch on friday",
            "Shall we say one o'clock?",
            at(1),
            &mail_logic::compose::Writing::PLAIN,
        )
        .await
        .unwrap();
        compose::save(&mut write, &draft).await.unwrap();
        draft
    });
    compose::queue(
        store,
        &mail_core::Vault::unavailable(),
        &mail_logic::protection::no_passphrase,
        draft.id,
        leaves,
        now,
    )
    .await
    .unwrap();
    draft.id
}

/// The drafts whose submissions the outbox hands out at `now`.
async fn due(store: &Store, now: Timestamp) -> Vec<DraftId> {
    mail_store::testing::outbox_due(store, &account(), now)
        .await
        .into_iter()
        .filter_map(|entry| match entry.op {
            ProtoOp::Submit { draft, .. } => Some(draft),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn send_now_ends_the_undo_wait_and_leaves_a_send_for_later_alone() {
    let (_dir, store) = seed::open().await;
    seed::add(&store, &account(), "me@example.test").await;
    seed::add_identity(&store, &account(), "me@example.test", IsDefault::Default).await;
    let store = Arc::new(store);
    let waiting = queued(&store, Leaves::Now, at(100)).await;
    let later = queued(&store, Leaves::At(at(10_000)), at(10)).await;
    let client = Client::open(
        store.clone(),
        ClientConfig::new(tokio::runtime::Handle::current()),
    );

    assert_eq!(client.leaving().await.unwrap(), [waiting]);
    assert_eq!(due(&store, at(20)).await, []);

    client.leave_now(&[waiting, later], at(20)).await.unwrap();

    assert_eq!(due(&store, at(20)).await, [waiting]);
}
