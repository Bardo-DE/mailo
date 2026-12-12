use mail_domain::ThreadId;

use mail_logic::search::{Affinity, Command, MailHit, SenderStats, Top, run};

use super::StoreSource;
use crate::support_tests::{self as support, at};

fn thread_of(n: u128) -> ThreadId {
    ThreadId::from_uuid(uuid::Uuid::from_u128(0x7000 + n))
}

fn shown(top: &Option<Top>, mail: &[MailHit]) -> Vec<ThreadId> {
    let mut ids = Vec::new();
    if let Some(Top::Mail(hit)) = top {
        ids.push(hit.summary.id);
    }
    ids.extend(mail.iter().map(|hit| hit.summary.id));
    ids
}

#[tokio::test]
async fn empty_query_is_actions_and_five_recent_threads() {
    let (_dir, store) = support::sqlite_with(&[]).await;
    for n in 0..7 {
        support::remember(&store, n, &format!("note {n}"), "body", n as i64 * 100).await;
    }
    let commands = vec![
        Command {
            label: "compose".to_owned(),
        },
        Command {
            label: "archive".to_owned(),
        },
    ];
    let mut read = store.read().await.unwrap();
    let results = run(
        "",
        &mut StoreSource(&mut read),
        &Affinity::default(),
        &commands,
        at(10_000),
    )
    .await;
    assert_eq!(results.actions.len(), commands.len());
    assert!(results.people.is_empty());
    let ids = shown(&results.top, &results.mail);
    assert_eq!(
        ids,
        (2..7).rev().map(thread_of).collect::<Vec<_>>(),
        "the five newest, newest first, top not repeated"
    );
    let top = match &results.top {
        Some(Top::Mail(hit)) => hit.summary.id,
        other => panic!("top should be the newest thread, got {other:?}"),
    };
    assert!(results.mail.iter().all(|hit| hit.summary.id != top));
}

#[tokio::test]
async fn caps_hold() {
    let (_dir, store) = support::sqlite_with(&[]).await;
    for n in 0..10 {
        support::remember(&store, n, &format!("note {n}"), "alpha is here", n as i64).await;
    }
    let mut affinity = Affinity::default();
    for n in 0..5 {
        affinity.insert(
            format!("alpha{n}@b.c"),
            SenderStats {
                threads: 1,
                replied: false,
            },
        );
    }
    let commands = ["alpha", "alpha-two", "alpha-three", "compose"]
        .into_iter()
        .map(|label| Command {
            label: label.to_owned(),
        })
        .collect::<Vec<_>>();
    let mut read = store.read().await.unwrap();
    let results = run(
        "alpha",
        &mut StoreSource(&mut read),
        &affinity,
        &commands,
        at(100),
    )
    .await;
    assert_eq!(results.mail.len(), 6, "mail cap");
    assert_eq!(results.people.len(), 3, "people cap");
}

#[tokio::test]
async fn top_hit_is_not_duplicated_in_mail() {
    let (_dir, store) = support::sqlite_with(&[]).await;
    support::remember(&store, 1, "invoice", "invoice details", 0).await;
    support::remember(&store, 2, "other", "see the invoice", 0).await;
    support::remember(&store, 3, "notes", "invoice attached", 0).await;
    let commands = vec![Command {
        label: "compose".to_owned(),
    }];
    let mut read = store.read().await.unwrap();
    let results = run(
        "invoice",
        &mut StoreSource(&mut read),
        &Affinity::default(),
        &commands,
        at(10),
    )
    .await;
    let Some(Top::Mail(top)) = &results.top else {
        panic!("the subject hit should be the top, got {:?}", results.top);
    };
    assert_eq!(top.summary.id, thread_of(1));
    assert!(
        results
            .mail
            .iter()
            .all(|hit| hit.summary.id != top.summary.id),
        "mail repeated the top hit: {:?}",
        results
            .mail
            .iter()
            .map(|hit| hit.summary.id)
            .collect::<Vec<_>>()
    );
    assert!(
        !results.mail.is_empty(),
        "the other invoice threads should remain"
    );
}

#[tokio::test]
async fn a_query_that_is_a_command_opens_the_command() {
    let (_dir, store) = support::sqlite_with(&[
        ("alpha", "please compose this", 10),
        ("bravo", "compose the note", 20),
    ])
    .await;
    let commands = vec![Command {
        label: "compose".to_owned(),
    }];
    let mut read = store.read().await.unwrap();
    let results = run(
        "compose",
        &mut StoreSource(&mut read),
        &Affinity::default(),
        &commands,
        at(10_000),
    )
    .await;
    assert!(
        matches!(results.top, Some(Top::Action(_))),
        "compose should open the command, got {:?}",
        results.top
    );
    assert_eq!(
        shown(&None, &results.mail),
        vec![thread_of(1), thread_of(0)],
        "the mail under it, best first"
    );
}
