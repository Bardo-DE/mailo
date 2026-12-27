//! History in the real window: what is listed keeps its order until the place is entered again.

use super::super::app::App;
use crate::ui::fixtures::{
    INSIDE_THE_SHELL, Seen, WAIT_BOUND, click, dispatching, listed_subjects, press,
    rebuild_settled, row_named, settle_quiet, settle_quiet_seen, settle_until_read, work,
};
use dioxus::core::VirtualDom;
use mail_core::client::Client;
use mail_core::client::query::{Conversations, Which};
use mail_domain::{Filter, PageReq, Property, Query, Sort, SortDir, ThreadId};
use mail_logic::scope::Scope;
use std::collections::BTreeSet;

/// Three conversations with subjects of their own, as `(id, subject)`.
async fn three(client: &Client) -> Vec<(ThreadId, String)> {
    let newest = Query {
        filter: Filter::All,
        sort: Sort {
            property: Property::Date,
            dir: SortDir::Desc,
        },
        page: PageReq {
            after: None,
            limit: 50,
        },
    };
    let found = client
        .read(Conversations {
            scope: Scope::All,
            which: Which::Matching(newest),
        })
        .await
        .expect("listed");
    let mut seen = BTreeSet::new();
    let three: Vec<(ThreadId, String)> = found
        .threads
        .into_iter()
        .filter(|row| !row.subject.trim().is_empty() && seen.insert(row.subject.clone()))
        .map(|row| (row.id, row.subject))
        .take(3)
        .collect();
    assert_eq!(three.len(), 3, "the fixture holds three conversations");
    three
}

/// The conversation History has newest, as a list entering it now would.
async fn last_opened(client: &Client) -> Option<ThreadId> {
    let found = client
        .read(Conversations {
            scope: Scope::All,
            which: Which::Opened(None),
        })
        .await
        .expect("listed");
    found.threads.first().map(|row| row.id)
}

/// Opening a row leaves the order as it was, so the keys go on to its neighbour; leaving the
/// place and coming back puts what was opened last first.
#[tokio::test]
async fn history_stays_in_order_until_it_is_entered_again() {
    dispatching();
    let built = work().await;
    let client = crate::ui::fixtures::client(&built.store);
    let threads = three(&client).await;
    let now = jiff::Timestamp::now();
    for (hours, (id, _)) in (1..).zip(&threads) {
        let at = now - jiff::SignedDuration::from_hours(hours);
        client.history().record(*id, at).await;
    }
    let subjects: Vec<String> = threads.iter().map(|(_, subject)| subject.clone()).collect();

    let mut dom = VirtualDom::new(App)
        .with_root_context(client.clone())
        .with_root_context(built.dirs.clone());
    let seen: Seen = rebuild_settled(&mut dom).await;
    let history = seen.one("data-place", "History");
    let elsewhere = seen.one("data-place", "Archive");
    let seen = seen.merge(click(&mut dom, history));
    let seen = seen.merge(settle_quiet_seen(&mut dom).await);
    assert_eq!(listed_subjects(&dioxus_ssr::render(&dom)), subjects);

    let row = row_named(&seen, &subjects[1]);
    click(&mut dom, row);
    settle_until_read(
        &mut dom,
        &mut Seen::default(),
        std::time::Duration::from_millis(20),
        WAIT_BOUND,
        async |_| last_opened(&client).await == Some(threads[1].0),
    )
    .await;
    assert_eq!(listed_subjects(&dioxus_ssr::render(&dom)), subjects);

    // Each key, and the conversation it opens: the neighbour of the one open, in the order
    // still shown.
    for (key, opens) in [("j", 2), ("k", 1), ("k", 0), ("j", 1), ("j", 2)] {
        press(&mut dom, key, INSIDE_THE_SHELL);
        settle_until_read(
            &mut dom,
            &mut Seen::default(),
            std::time::Duration::from_millis(20),
            WAIT_BOUND,
            async |_| last_opened(&client).await == Some(threads[opens].0),
        )
        .await;
    }
    assert_eq!(listed_subjects(&dioxus_ssr::render(&dom)), subjects);

    click(&mut dom, elsewhere);
    settle_quiet(&mut dom).await;
    click(&mut dom, history);
    settle_quiet(&mut dom).await;
    assert_eq!(
        listed_subjects(&dioxus_ssr::render(&dom)).first(),
        Some(&subjects[2]),
        "what was opened last is not first on coming back"
    );
}
