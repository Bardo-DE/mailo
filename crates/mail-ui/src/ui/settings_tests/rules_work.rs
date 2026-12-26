//! The Rules sheet's functions against a store: a condition the rules cannot read refused in a
//! sentence of its own, and a rule run over the mail already here.

use std::sync::{Arc, Mutex};

use mail_domain::*;

use crate::settings::rules::work::{self, Draft};
use crate::ui::fixtures::{acct_account, realistic, seeded};

fn draft(name: &str, query: &str, actions: Vec<RuleAction>) -> Draft {
    Draft {
        name: name.to_owned(),
        query: query.to_owned(),
        actions,
        ..Draft::blank()
    }
}

#[tokio::test]
async fn a_condition_the_rules_cannot_read_is_refused_and_not_kept() {
    let (store, _dir) = seeded().await;
    let client = crate::ui::fixtures::client(&store);
    // Each kind of refusal core's `rules::manage` tells apart, said in a sentence of its own.
    const CASES: &[&str] = &[
        "frm:bank.example",
        "from:bank.example before:yesterday",
        "label:nowhere",
        "is:important",
        "in:elsewhere",
        "subject:",
        "   ",
    ];
    let mut said = std::collections::HashSet::new();
    for typed in CASES {
        let refused = work::read_condition(
            typed,
            &client.rules_manage().labels(acct_account()).await,
            &jiff::tz::TimeZone::UTC,
        );
        match refused {
            Err(why) => assert!(said.insert(why.clone()), "{typed:?}: {why} said twice"),
            Ok(filter) => panic!("{typed:?} was read as {filter:?}"),
        }
        let saved = work::save(
            &client,
            acct_account(),
            &draft("Bad", typed, vec![RuleAction::Archive]),
            &jiff::tz::TimeZone::UTC,
        )
        .await;
        assert!(saved.is_err(), "{typed:?} was kept");
    }
    assert!(
        client
            .stored()
            .rules(acct_account())
            .await
            .unwrap()
            .is_empty(),
        "a refused rule was kept"
    );
}

#[tokio::test]
async fn running_a_rule_acts_on_what_matches_and_counts_to_the_end() {
    let (store, _dir) = realistic().await;
    let client = crate::ui::fixtures::client(&store);
    let receipt = crate::ui::fixtures::thread_like(&store, "Your receipt from").await;
    let others: Vec<ThreadId> = client
        .stored()
        .threads(
            &mail_ui_kit::space::Scope::All,
            &crate::ui::fixtures::inbox_query(),
            jiff::Timestamp::now(),
        )
        .await
        .unwrap()
        .items
        .into_iter()
        .map(|t| t.id)
        .filter(|id| *id != receipt)
        .collect();
    let starred = async |id: ThreadId| client.stored().thread(id).await.unwrap().summary.star;
    assert_eq!(starred(receipt).await, Star::Unstarred);
    for id in &others {
        assert_eq!(starred(*id).await, Star::Unstarred);
    }

    let rule = work::save(
        &client,
        acct_account(),
        &draft(
            "Receipts",
            "from:receipts@stripe.test",
            vec![RuleAction::Star],
        ),
        &jiff::tz::TimeZone::UTC,
    )
    .await
    .unwrap();
    let total = client
        .rules_manage()
        .conversations(acct_account(), jiff::Timestamp::now())
        .await;
    assert_eq!(total, others.len() + 1);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let said = work::run(&client, &rule, jiff::Timestamp::now(), {
        let seen = seen.clone();
        move |done| seen.lock().unwrap().push(done)
    })
    .await
    .unwrap();

    assert_eq!(
        starred(receipt).await,
        Star::Starred,
        "the match was not starred"
    );
    for id in &others {
        assert_eq!(
            starred(*id).await,
            Star::Unstarred,
            "a conversation that does not match was starred"
        );
    }
    let seen = seen.lock().unwrap().clone();
    assert_eq!(
        seen.last(),
        Some(&total),
        "the progress stopped short: {seen:?}"
    );
    assert!(
        said.starts_with("“Receipts” looked at 7 messages and acted on 1."),
        "{said}"
    );
}
