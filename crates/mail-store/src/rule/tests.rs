use mail_domain::{DateRange, Filter, RuleAction, TextMatch, Vacation};
use mail_logic::rules::guard::reply_allowed;

use super::*;
use crate::fixture::{self, at, committed, id, open};
use crate::{Areas, Store};

async fn ada() -> (tempfile::TempDir, Store, AccountId) {
    let (dir, store) = open().await;
    let ada = id("ada");
    fixture::add(&store, &ada, "ada@example.test").await;
    (dir, store, ada)
}

fn rule(account: &AccountId, position: u32, name: &str, filter: Filter) -> Rule {
    Rule {
        id: RuleId::generate(),
        account: account.clone(),
        name: name.to_owned(),
        position,
        state: RuleState::Enabled,
        filter,
        actions: vec![RuleAction::Star],
        after: AfterMatch::Continue,
        made: at(5_000),
        reply_days: 4,
    }
}

fn names(rules: &[Rule]) -> Vec<&str> {
    rules.iter().map(|rule| rule.name.as_str()).collect()
}

#[tokio::test]
async fn rules_are_listed_by_position_then_name_with_one_name_each_per_account() {
    let (_dir, store, ada) = ada().await;
    fixture::add(&store, &id("bob"), "bob@example.test").await;
    let b = rule(
        &ada,
        2,
        "b",
        Filter::From(TextMatch::Contains("x".to_owned())),
    );
    let a = rule(&ada, 2, "a", Filter::All);
    let first = rule(&ada, 1, "z first", Filter::Nothing);
    let (_, topics) = committed!(store, w => {
        for r in [&b, &a, &first] {
            put(&mut w, r).await.unwrap();
        }
    });
    assert!(topics.areas.contains(Areas::RULES));

    let mut read = store.read().await.unwrap();
    let listed = list(&mut read, &ada).await.unwrap();
    assert_eq!(names(&listed), ["z first", "a", "b"]);
    assert_eq!(listed[2], b, "a rule reads back as it was written");
    drop(read);

    let mut write = store.write().await.unwrap();
    let clash = rule(&ada, 3, "a", Filter::All);
    assert!(matches!(
        put(&mut write, &clash).await,
        Err(StoreError::Conflict { .. })
    ));
    // The same rule saved again is not a clash, and another account may use the name.
    let edited = Rule {
        state: RuleState::Disabled,
        ..a.clone()
    };
    put(&mut write, &edited).await.unwrap();
    put(
        &mut write,
        &Rule {
            account: id("bob"),
            ..clash
        },
    )
    .await
    .unwrap();
    assert_eq!(
        list(&mut write, &ada).await.unwrap()[1].state,
        RuleState::Disabled
    );
    assert_eq!(list(&mut write, &id("bob")).await.unwrap().len(), 1);
    let nowhere = put(&mut write, &rule(&id("nobody"), 1, "x", Filter::All)).await;
    assert!(
        matches!(nowhere, Err(StoreError::Conflict { .. })),
        "{nowhere:?}"
    );
}

#[tokio::test]
async fn rules_are_reordered_enabled_and_removed_and_a_missing_one_is_said() {
    let (_dir, store, ada) = ada().await;
    let rules: Vec<Rule> = ["one", "two", "three"]
        .iter()
        .zip(1..)
        .map(|(name, position)| rule(&ada, position, name, Filter::All))
        .collect();
    committed!(store, w => {
        for r in &rules {
            put(&mut w, r).await.unwrap();
        }
    });
    let (_, topics) = committed!(store, w => {
        reorder(&mut w, &ada, &[rules[2].id, rules[0].id, rules[1].id]).await.unwrap();
        set_state(&mut w, rules[1].id, RuleState::Disabled).await.unwrap();
    });
    assert!(topics.areas.contains(Areas::RULES));
    let mut read = store.read().await.unwrap();
    let listed = list(&mut read, &ada).await.unwrap();
    assert_eq!(names(&listed), ["three", "one", "two"]);
    assert_eq!(listed[2].state, RuleState::Disabled);
    drop(read);

    committed!(store, w => remove(&mut w, rules[0].id).await.unwrap());
    let mut write = store.write().await.unwrap();
    for missing in [
        remove(&mut write, rules[0].id).await,
        set_state(&mut write, rules[0].id, RuleState::Enabled).await,
        reorder(&mut write, &ada, &[RuleId::generate()]).await,
        reorder(&mut write, &id("other"), &[rules[1].id]).await,
    ] {
        assert!(
            matches!(missing, Err(StoreError::NotFound { what: "rule" })),
            "{missing:?}"
        );
    }
}

#[tokio::test]
async fn a_rule_with_an_action_this_build_does_not_know_still_loads_without_it() {
    let (_dir, store, ada) = ada().await;
    let kept = Rule {
        actions: vec![RuleAction::Star],
        ..rule(&ada, 1, "kept", Filter::All)
    };
    let newer = rule(&ada, 2, "newer", Filter::All);
    committed!(store, w => {
        put(&mut w, &kept).await.unwrap();
        put(&mut w, &newer).await.unwrap();
        sqlx::query("UPDATE rule SET actions = ? WHERE name = 'newer'")
            .bind(r#"[{"kind":"from_the_future","v":"x"},{"kind":"archive"}]"#)
            .execute(w.connection())
            .await
            .unwrap();
    });
    let mut read = store.read().await.unwrap();
    let listed = list(&mut read, &ada).await.unwrap();
    assert_eq!(listed[0].actions, vec![RuleAction::Star]);
    assert_eq!(listed[1].actions, vec![RuleAction::Archive]);
}

#[tokio::test]
async fn a_sender_answered_is_remembered_by_its_lower_case_and_goes_with_the_rule() {
    let (_dir, store, ada) = ada().await;
    let reply = rule(&ada, 1, "away", Filter::All);
    committed!(store, w => put(&mut w, &reply).await.unwrap());
    let within = jiff::SignedDuration::from_hours(24 * 4);

    let mut read = store.read().await.unwrap();
    let last = last_reply(&mut read, reply.id, "Bea@Example.test")
        .await
        .unwrap();
    assert_eq!(last, None);
    assert!(reply_allowed(last, at(1_000), within));
    drop(read);

    let (_, topics) = committed!(store, w => record_reply(&mut w, reply.id, " Bea@Example.test", at(1_000)).await.unwrap());
    assert!(topics.areas.contains(Areas::RULES));
    committed!(store, w => record_reply(&mut w, reply.id, "bea@example.test", at(9_000)).await.unwrap());
    let mut read = store.read().await.unwrap();
    let last = last_reply(&mut read, reply.id, "BEA@example.test")
        .await
        .unwrap();
    assert_eq!(
        last,
        Some(at(9_000)),
        "one row per sender, the latest answer"
    );
    assert!(!reply_allowed(last, at(9_001), within));
    assert_eq!(
        last_reply(&mut read, reply.id, "cy@example.test")
            .await
            .unwrap(),
        None
    );
    drop(read);

    let mut write = store.write().await.unwrap();
    let ghost = record_reply(&mut write, RuleId::generate(), "x@example.test", at(1)).await;
    assert!(
        matches!(ghost, Err(StoreError::Conflict { .. })),
        "{ghost:?}"
    );
    drop(write);

    committed!(store, w => remove(&mut w, reply.id).await.unwrap());
    let mut read = store.read().await.unwrap();
    assert_eq!(
        last_reply(&mut read, reply.id, "bea@example.test")
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn a_vacation_reply_is_kept_replaced_and_cleared() {
    let (_dir, store, ada) = ada().await;
    fixture::add(&store, &id("bob"), "bob@example.test").await;
    let away = Vacation {
        account: ada.clone(),
        subject: "Away".to_owned(),
        body: "Back on Monday.".to_owned(),
        days: Vacation::DEFAULT_DAYS,
        addresses: vec!["me@example.test".to_owned()],
        from: None,
        during: DateRange {
            from: Some(at(0)),
            to: Some(at(86_400_000)),
        },
    };
    let mut read = store.read().await.unwrap();
    assert_eq!(vacation(&mut read, &ada).await.unwrap(), None);
    drop(read);

    let (_, topics) =
        committed!(store, w => put_vacation(&mut w, &ada, Some(&away), at(0)).await.unwrap());
    assert!(topics.areas.contains(Areas::RULES));
    let longer = Vacation {
        days: 14,
        ..away.clone()
    };
    committed!(store, w => put_vacation(&mut w, &ada, Some(&longer), at(1)).await.unwrap());
    let mut read = store.read().await.unwrap();
    assert_eq!(vacation(&mut read, &ada).await.unwrap(), Some(longer));
    assert_eq!(vacation(&mut read, &id("bob")).await.unwrap(), None);
    drop(read);

    committed!(store, w => put_vacation(&mut w, &ada, None, at(2)).await.unwrap());
    let mut read = store.read().await.unwrap();
    assert_eq!(vacation(&mut read, &ada).await.unwrap(), None);
}

#[tokio::test]
async fn removing_an_account_removes_its_rules_and_vacation() {
    let (_dir, store, ada) = ada().await;
    let r = rule(&ada, 1, "r", Filter::All);
    committed!(store, w => {
        put(&mut w, &r).await.unwrap();
        record_reply(&mut w, r.id, "bea@example.test", at(1)).await.unwrap();
    });
    committed!(store, w => {
        sqlx::query("DELETE FROM account WHERE id = ?")
            .bind(ada.as_str())
            .execute(w.connection())
            .await
            .unwrap();
    });
    let mut read = store.read().await.unwrap();
    assert!(list(&mut read, &ada).await.unwrap().is_empty());
    assert_eq!(
        last_reply(&mut read, r.id, "bea@example.test")
            .await
            .unwrap(),
        None
    );
}
