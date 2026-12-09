//! Sender trust against a real store: which `Authentication-Results` the app believes for an
//! account, read from the stored message, and "Block sender" as a rule.
//!
//! The account reads its mail from `pop.provider.example`, so the provider is
//! `provider.example`, and its receiving server writes `mx.provider.example`. Everything is in a
//! `TempDir`; nothing reaches a server.

use crate::support::account;
use email_headers::AuthResult;
use mail_core::auth::results_of;
use mail_core::rules::block::block;
use mail_core::runtime::{Arrival, absorb};
use mail_domain::*;
use mail_logic::auth::{Standing, standing};
use mail_logic::rules::block::Blocked;
use mail_logic::rules::block::condition;
use mail_store::{SqliteStore, Store};

fn seeded(dir: &std::path::Path) -> SqliteStore {
    std::fs::create_dir_all(dir.join("blobs")).unwrap();
    let store = SqliteStore::open(dir.join("mail.db"), dir.join("blobs")).unwrap();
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
    mail_store::testing::seed_account_plan(&store, account(), "me@provider.example", &plan, None);
    store
}

/// Store a message from `from` with `headers` above its own, and return it.
fn arrive(store: &SqliteStore, n: u32, from: &str, headers: &str) -> Message {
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
    .unwrap();
    let rfc = format!("note{n}@sender.example");
    let thread = store
        .threads(
            &Query {
                filter: Filter::Subject(TextMatch::Exact(format!("note {n}"))),
                sort: Sort {
                    property: Property::Date,
                    dir: SortDir::Desc,
                },
                page: PageReq {
                    after: None,
                    limit: 5,
                },
            },
            jiff::Timestamp::now(),
        )
        .unwrap()
        .items
        .remove(0);
    store
        .thread(thread.id)
        .unwrap()
        .messages
        .iter()
        .map(|id| store.message(*id).unwrap())
        .find(|message| message.rfc_message_id.as_ref().map(|id| id.as_str()) == Some(rfc.as_str()))
        .unwrap()
}

#[test]
fn the_providers_field_is_believed_and_a_forged_one_below_it_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let store = seeded(dir.path());
    let message = arrive(
        &store,
        1,
        "Bank <alerts@bank.example>",
        "Authentication-Results: mx.provider.example; spf=fail smtp.mailfrom=bank.example;\r\n \
         dkim=none; dmarc=fail header.from=bank.example\r\n\
         Received: from attacker.example by mx.provider.example; Fri, 25 Sep 2026 10:00:00 +0000\r\n\
         Authentication-Results: mx.provider.example; spf=pass; dkim=pass header.d=bank.example;\r\n \
         dmarc=pass header.from=bank.example\r\n",
    );
    let results = results_of(&store, &message).expect("the provider's field is read");
    assert_eq!(
        results.dmarc.as_ref().map(|c| c.result),
        Some(AuthResult::Fail)
    );
    assert_eq!(standing(&results), Standing::Failed);
}

#[test]
fn a_senders_own_field_is_never_a_pass() {
    let dir = tempfile::tempdir().unwrap();
    let store = seeded(dir.path());
    // The provider wrote none; the only field is one the sender put in its own message.
    let message = arrive(
        &store,
        2,
        "Bank <alerts@bank.example>",
        "Received: from attacker.example by mx.provider.example; Fri, 25 Sep 2026 10:00:00 +0000\r\n\
         Authentication-Results: mx.bank.example; spf=pass; dkim=pass; dmarc=pass\r\n",
    );
    assert_eq!(results_of(&store, &message), None);
}

#[test]
fn blocking_makes_exactly_one_rule_and_unblocking_takes_it_back() {
    let dir = tempfile::tempdir().unwrap();
    let store = seeded(dir.path());
    arrive(&store, 3, "Pest <pest@spam.example>", "");
    let before = store.rules(account()).unwrap();

    let Blocked::Made(rule) = block(&store, account(), "pest@spam.example").unwrap() else {
        panic!("a first block made no rule");
    };
    let after = store.rules(account()).unwrap();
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
    let matching = store
        .count(
            &Filter::And(vec![Filter::Account(account()), kept.filter.clone()]),
            jiff::Timestamp::now(),
        )
        .unwrap();
    assert_eq!(matching, 1);

    // Blocking them again, in another case, writes nothing more.
    assert!(matches!(
        block(&store, account(), "Pest@Spam.Example").unwrap(),
        Blocked::Already(had) if had.id == rule.id
    ));
    assert_eq!(store.rules(account()).unwrap().len(), before.len() + 1);

    // Taking a block back is forgetting the rule it made.
    store.delete_rule(rule.id).unwrap();
    assert_eq!(store.rules(account()).unwrap(), before);
}

#[test]
fn a_block_runs_before_the_rules_already_there() {
    let dir = tempfile::tempdir().unwrap();
    let store = seeded(dir.path());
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
    store.put_rule(&archive).unwrap();
    let Blocked::Made(rule) = block(&store, account(), "pest@spam.example").unwrap() else {
        panic!("no rule made");
    };
    let rules = store.rules(account()).unwrap();
    let order: Vec<RuleId> = rule::ordered(&rules).iter().map(|r| r.id).collect();
    assert_eq!(order, vec![rule.id, archive.id]);
}
