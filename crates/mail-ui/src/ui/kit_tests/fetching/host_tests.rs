//! The link a fetched account starts from, read from a seeded store.

use mail_core::client::fetch::{Link, Live};

fn at(second: i64) -> jiff::Timestamp {
    jiff::civil::date(2026, 10, 1)
        .at(12, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp()
        + jiff::SignedDuration::from_secs(second)
}

#[tokio::test]
async fn mail_with_no_stamp_is_a_fetched_account_current_as_of_now() {
    let (store, _dir) = crate::ui::fixtures::seeded().await;
    let link = mail_core::client::testing::core::engine::schedule::probe(
        &store,
        &crate::ui::fixtures::acct_account(),
        at(0),
    )
    .await;
    assert_eq!(
        link,
        Link::Current {
            at: at(0),
            trouble: vec![],
            live: Live::Polling
        }
    );
}
