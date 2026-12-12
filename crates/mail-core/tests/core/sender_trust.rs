//! Sender trust against a real store: which `Authentication-Results` the app believes for an
//! account, read from the stored message, and "Block sender" as a rule.
//!
//! The account reads its mail from `pop.provider.example`, so the provider is
//! `provider.example`, and its receiving server writes `mx.provider.example`. Everything is in a
//! `TempDir`; nothing reaches a server.

use crate::support::{account, now};
use email_headers::AuthResult;
use mail_core::Store;
use mail_core::auth::results_of;
use mail_core::fixtures::{in_read, in_write, seed};
use mail_core::rules::block::block;
use mail_core::runtime::{Arrival, absorb};
use mail_domain::*;
use mail_logic::auth::{Standing, standing};
use mail_logic::rules::block::Blocked;
use mail_logic::rules::block::condition;
use mail_store::account::{self, NewAccount};
use tempfile::TempDir;

async fn seeded() -> (TempDir, Store) {
    let (dir, store) = seed::open().await;
    let plan = mail_domain::presets::manual_pop3(
        "me@provider.example",
        &mail_domain::presets::ManualPop3 {
            pop3: mail_domain::Endpoint {
                host: "pop.provider.example".to_owned(),
                port: 995,
                tls: mail_domain::Tls::Implicit,
            },
            smtp: mail_domain::Endpoint {
                host: "smtp.provider.example".to_owned(),
                port: 465,
                tls: mail_domain::Tls::Implicit,
            },
            login: None,
        },
    )
    .plan;
    in_write!(store, |write| account::put(
        &mut write,
        &NewAccount {
            id: &account(),
            plan: &plan,
            caps: None,
            at: now(),
        },
    )
    .await
    .unwrap());
    seed::folders(&store, &account(), &["INBOX"]).await;
    (dir, store)
}

/// Store a message from `from` with `headers` above its own, and return it.
async fn arrive(store: &Store, n: u32, from: &str, headers: &str) -> Message {
    let raw = format!(
        "{headers}From: {from}\r\nTo: me@provider.example\r\nSubject: note {n}\r\n\
         Date: Fri, 25 Sep 2026 10:00:0{n} +0000\r\nMessage-ID: <note{n}@sender.example>\r\n\r\n\
         Hello.\r\n"
    );
    absorb(
        store,
        account(),
        MailboxRef {
            account: account(),
            path: "INBOX".to_owned(),
        },
        Some(SyncCursor::Pop),
        vec![Arrival {
            remote: RemoteRef::Pop {
                uidl: format!("note{n}"),
            },
            raw: raw.into_bytes(),
        }],
        false,
        jiff::Timestamp::now(),
    )
    .await
    .unwrap();
    let rfc = RfcMessageId::parse(&format!("note{n}@sender.example")).unwrap();
    in_read!(store, |read| {
        let id = mail_store::message::by_rfc_id(&mut read, &account(), &rfc)
            .await
            .unwrap()
            .expect("the message is stored");
        mail_core::read::message(&mut read, id)
            .await
            .unwrap()
            .unwrap()
    })
}

/// The rules of the account, in the store.
async fn rules(store: &Store) -> Vec<Rule> {
    in_read!(store, |read| mail_store::rule::list(&mut read, &account())
        .await
        .unwrap())
}

#[tokio::test]
async fn the_providers_field_is_believed_and_a_forged_one_below_it_is_not() {
    let (_dir, store) = seeded().await;
    let message = arrive(
        &store,
        1,
        "Bank <alerts@bank.example>",
        "Authentication-Results: mx.provider.example; spf=fail smtp.mailfrom=bank.example;\r\n \
         dkim=none; dmarc=fail header.from=bank.example\r\n\
         Received: from attacker.example by mx.provider.example; Fri, 25 Sep 2026 10:00:00 +0000\r\n\
         Authentication-Results: mx.provider.example; spf=pass; dkim=pass header.d=bank.example;\r\n \
         dmarc=pass header.from=bank.example\r\n",
    )
    .await;
    let results = in_read!(store, |read| results_of(&mut read, &message).await)
        .expect("the provider's field is read");
    assert_eq!(
        results.dmarc.as_ref().map(|c| c.result),
        Some(AuthResult::Fail)
    );
    assert_eq!(standing(&results), Standing::Failed);
}

#[tokio::test]
async fn a_senders_own_field_is_never_a_pass() {
    let (_dir, store) = seeded().await;
    // The provider wrote none; the only field is one the sender put in its own message.
    let message = arrive(
        &store,
        2,
        "Bank <alerts@bank.example>",
        "Received: from attacker.example by mx.provider.example; Fri, 25 Sep 2026 10:00:00 +0000\r\n\
         Authentication-Results: mx.bank.example; spf=pass; dkim=pass; dmarc=pass\r\n",
    )
    .await;
    assert_eq!(
        in_read!(store, |read| results_of(&mut read, &message).await),
        None
    );
}

#[tokio::test]
async fn blocking_makes_exactly_one_rule_and_unblocking_takes_it_back() {
    let (_dir, store) = seeded().await;
    arrive(&store, 3, "Pest <pest@spam.example>", "").await;
    let before = rules(&store).await;

    let Blocked::Made(rule) = block(&store, account(), "pest@spam.example").await.unwrap() else {
        panic!("a first block made no rule");
    };
    let after = rules(&store).await;
    assert_eq!(after.len(), before.len() + 1);
    let kept = after
        .iter()
        .find(|r| r.id == rule.id)
        .expect("the rule is stored");
    assert_eq!(kept.filter, condition("pest@spam.example"));
    assert_eq!(kept.actions, vec![RuleAction::Spam]);
    assert_eq!(kept.after, AfterMatch::Stop);
    assert_eq!(kept.state, RuleState::Enabled);
    // The rule is about their mail: it matches the conversation they sent.
    let matching = in_read!(store, |read| mail_store::filter::count(
        &mut read,
        &Filter::And(vec![Filter::Account(account()), kept.filter.clone()]),
        &mail_store::thread::Scope {
            account: None,
            place: mail_store::thread::Place::Everywhere,
        },
        jiff::Timestamp::now(),
    )
    .await
    .unwrap());
    assert_eq!(matching, 1);

    // Blocking them again, in another case, writes nothing more.
    assert!(matches!(
        block(&store, account(), "Pest@Spam.Example").await.unwrap(),
        Blocked::Already(had) if had.id == rule.id
    ));
    assert_eq!(rules(&store).await.len(), before.len() + 1);

    // Taking a block back is forgetting the rule it made.
    in_write!(store, |write| mail_store::rule::remove(&mut write, rule.id)
        .await
        .unwrap());
    assert_eq!(rules(&store).await, before);
}

#[tokio::test]
async fn a_block_runs_before_the_rules_already_there() {
    let (_dir, store) = seeded().await;
    let archive = Rule {
        id: RuleId::generate(),
        account: account(),
        name: "Archive the lot".to_owned(),
        position: 1,
        state: RuleState::Enabled,
        filter: Filter::From(TextMatch::Contains("spam.example".to_owned())),
        actions: vec![RuleAction::Archive],
        after: AfterMatch::Stop,
        made: Default::default(),
        reply_days: 4,
    };
    in_write!(store, |write| mail_store::rule::put(&mut write, &archive)
        .await
        .unwrap());
    let Blocked::Made(rule) = block(&store, account(), "pest@spam.example").await.unwrap() else {
        panic!("no rule made");
    };
    let listed = rules(&store).await;
    let order: Vec<RuleId> = rule::ordered(&listed).iter().map(|r| r.id).collect();
    assert_eq!(order, vec![rule.id, archive.id]);
}
