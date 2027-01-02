use super::*;
use crate::support_tests::account;
use jiff::Timestamp;
use mail_domain::{DraftId, IsDefault, Retry, SendState};
use mail_logic::notify::{Notification, Opens};
use std::sync::Mutex;

/// Records what it was asked to show.
#[derive(Default)]
struct Recorder(Mutex<Vec<Notification>>);

impl Notifier for Recorder {
    fn show(&self, notification: &Notification) {
        self.0.lock().unwrap().push(notification.clone());
    }
}

async fn draft(store: &Store) -> DraftId {
    let from =
        mail_store::testing::add_identity(store, &account(), "me@example.test", IsDefault::Default)
            .await;
    let draft = mail_store::testing::draft(&account(), from, "lunch", 1);
    let mut write = store.write().await.unwrap();
    mail_store::draft::put(&mut write, &draft).await.unwrap();
    write.commit().await.unwrap();
    draft.id
}

#[tokio::test]
async fn each_failure_is_said_once() {
    let (_dir, store) = mail_store::testing::open().await;
    mail_store::testing::add(&store, &account(), "me@example.test").await;
    let id = draft(&store).await;
    let failed = |retry| SendState::Failed {
        reason: "no".to_owned(),
        retry,
    };
    // (what the draft becomes, how many are said of it)
    let cases = [
        (failed(Retry::Now), 0),
        (failed(Retry::NeedsReauth), 1),
        // Tried again by itself after its wait, and failed the same way.
        (SendState::Sending, 0),
        (failed(Retry::NeedsReauth), 0),
        // Another way.
        (failed(Retry::Fatal), 1),
        // Sent again by the person, and refused again.
        (SendState::Queued, 0),
        (failed(Retry::Fatal), 1),
    ];
    for (n, (state, want)) in cases.into_iter().enumerate() {
        mail_store::testing::set_draft_state(&store, id, &state, Timestamp::UNIX_EPOCH).await;
        let recorder = Recorder::default();
        announce(&store, Some(&recorder)).await.unwrap();
        announce(&store, Some(&recorder)).await.unwrap();
        let said = recorder.0.into_inner().unwrap();
        assert_eq!(said.len(), want, "step {n}: {state:?}");
        assert!(
            said.iter()
                .all(|one| one.opens == Opens::Drafts(account()) && one.body == "lunch")
        );
    }
}

#[tokio::test]
async fn one_seen_in_the_window_is_not_said_later() {
    let (_dir, store) = mail_store::testing::open().await;
    mail_store::testing::add(&store, &account(), "me@example.test").await;
    let id = draft(&store).await;
    let state = SendState::Failed {
        reason: "no".to_owned(),
        retry: Retry::Fatal,
    };
    mail_store::testing::set_draft_state(&store, id, &state, Timestamp::UNIX_EPOCH).await;
    announce(&store, None).await.unwrap();
    let recorder = Recorder::default();
    announce(&store, Some(&recorder)).await.unwrap();
    assert_eq!(recorder.0.into_inner().unwrap(), []);
}
