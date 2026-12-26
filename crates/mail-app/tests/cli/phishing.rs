//! Report Phishing over the store: what it marks and queues, and that its undo takes both back.

use crate::receipts::{ASKING, queued, raw_asking, seeded};
use mail_domain::*;

fn keywords(ops: &[ProtoOp]) -> Vec<Membership> {
    ops.iter()
        .filter_map(|op| match op {
            ProtoOp::SetKeyword {
                keyword: Keyword::Phishing,
                membership,
                ..
            } => Some(*membership),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_report_marks_and_tells_the_server_and_its_undo_takes_it_back() {
    let (store, _dir, thread) = seeded(Some(raw_asking(""))).await;
    mail_core::fixtures::seed::folders(&store, &crate::store::acct_account(), &["INBOX", "Junk"])
        .await;
    let done = mail_core::phishing::report(&store, thread).await.unwrap();
    assert_eq!(
        mail_core::phishing::reported(&store, &[ASKING])
            .await
            .unwrap(),
        [ASKING]
    );
    assert_eq!(keywords(&queued(&store).await), [Membership::In]);

    // Newest first, as the window takes a gesture back.
    for part in done.iter().rev() {
        assert!(
            mail_core::act::take_back(&store, part).await.is_ok(),
            "{part:?}"
        );
    }
    assert!(
        mail_core::phishing::reported(&store, &[ASKING])
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        keywords(&queued(&store).await),
        [Membership::In, Membership::Out]
    );
}
