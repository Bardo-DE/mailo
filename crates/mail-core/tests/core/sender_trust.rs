//! Sender trust against a real store: which `Authentication-Results` the app believes for an
//! account, read from the stored message, and "Block sender".
//!
//! The account reads its mail from `pop.provider.example`, so the provider is
//! `provider.example`, and its receiving server writes `mx.provider.example`. Everything is in a
//! `TempDir`; nothing reaches a server.

use crate::support::{account, now};
use email_headers::AuthResult;
use mail_core::Store;
use mail_core::auth::results_of;
use mail_core::fixtures::{in_read, in_write, seed};
use mail_core::rules::block::{Listed, On, Unblocked, acting, block, listed, unblock, withdraw};
use mail_core::runtime::{Arrival, absorb};
use mail_domain::*;
use mail_logic::auth::{Standing, standing};
use mail_logic::rules::block::Blocked;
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

fn sender(typed: &str) -> SenderPattern {
    SenderPattern::parse(typed).expect(typed)
}

/// A second account, added to the store as the window adds one.
async fn add_account(store: &Store, id: &str, address: &str) -> AccountId {
    let id = AccountId::parse(id).unwrap();
    let first = in_read!(store, |read| account::get(
        &mut read,
        &crate::support::account()
    )
    .await
    .unwrap()
    .unwrap());
    let mut plan = first.plan;
    plan.address = address.to_owned();
    plan.identities.clear();
    in_write!(store, |write| account::put(
        &mut write,
        &NewAccount {
            id: &id,
            plan: &plan,
            caps: None,
            at: now(),
        },
    )
    .await
    .unwrap());
    id
}

/// A block is one entry for every account, writes no rule, and is not the person's own.
#[tokio::test]
async fn a_block_covers_every_account_and_never_the_persons_own() {
    let (_dir, store) = seeded().await;
    let pest = sender("pest@spam.example");
    assert_eq!(
        block(&store, &pest).await.unwrap(),
        Blocked::Made(pest.clone())
    );
    assert_eq!(
        block(&store, &sender("PEST@Spam.Example")).await.unwrap(),
        Blocked::Already(pest.clone())
    );
    assert!(rules(&store).await.is_empty(), "no rule is written");
    for own in ["me@provider.example", "@provider.example"] {
        assert!(block(&store, &sender(own)).await.is_err(), "{own}");
    }

    // An account added later is held to the list as it stands.
    add_account(&store, "later", "me@later.example").await;
    let acting_now = in_read!(store, |read| acting(&mut read).await.unwrap());
    assert_eq!(acting_now, std::slice::from_ref(&pest));

    // One added at a blocked domain stops that block from acting, and it stays listed.
    let domain = sender("@third.example");
    block(&store, &domain).await.unwrap();
    add_account(&store, "third", "me@third.example").await;
    let acting_now = in_read!(store, |read| acting(&mut read).await.unwrap());
    assert_eq!(acting_now, std::slice::from_ref(&pest));
    assert_eq!(listed(&store).await.unwrap().len(), 2);
}

#[tokio::test]
async fn a_blocked_senders_new_mail_goes_to_spam_and_a_lookalikes_does_not() {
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
    block(&store, &sender("@spam.example")).await.unwrap();
    let pest = arrive(&store, 3, "Pest <pest@spam.example>", "").await;
    let other = arrive(&store, 4, "Other <x@spam.example.evil.net>", "").await;
    in_write!(store, |write| mail_core::arrival::arrive(
        &mut write,
        &account(),
        true,
        &crate::support::caps(),
        &[pest.id, other.id],
        Default::default(),
        now()
    )
    .await
    .unwrap());
    let place = async |id| {
        in_read!(store, |read| mail_core::read::message(&mut read, id)
            .await
            .unwrap()
            .unwrap())
        .mailbox
    };
    assert_eq!(place(pest.id).await, MailboxRole::Spam);
    assert_eq!(place(other.id).await, MailboxRole::Archive);
}

/// A block made as a rule of one account is listed with the rest, and Remove deletes the rule.
#[tokio::test]
async fn a_block_rule_of_one_account_is_listed_and_removed_and_withdraw_leaves_it() {
    let (_dir, store) = seeded().await;
    let old = Rule {
        id: RuleId::generate(),
        account: account(),
        name: "Block old@spam.example".to_owned(),
        position: 0,
        state: RuleState::Enabled,
        filter: Filter::From(TextMatch::Exact("old@spam.example".to_owned())),
        actions: vec![RuleAction::Spam],
        after: AfterMatch::Stop,
        made: Default::default(),
        reply_days: 4,
    };
    in_write!(store, |write| mail_store::rule::put(&mut write, &old)
        .await
        .unwrap());
    let old_sender = sender("old@spam.example");
    assert_eq!(
        listed(&store).await.unwrap(),
        [Listed {
            sender: old_sender.clone(),
            on: On::Accounts(vec!["me@provider.example".to_owned()]),
        }]
    );

    // Blocking them again covers every account; taking that back leaves the rule.
    assert_eq!(
        block(&store, &old_sender).await.unwrap(),
        Blocked::Made(old_sender.clone())
    );
    withdraw(&store, &old_sender).await.unwrap();
    assert_eq!(rules(&store).await.len(), 1);

    assert_eq!(
        unblock(&store, &old_sender).await.unwrap(),
        Unblocked::Removed
    );
    assert!(rules(&store).await.is_empty());
    assert!(listed(&store).await.unwrap().is_empty());
    assert_eq!(
        unblock(&store, &old_sender).await.unwrap(),
        Unblocked::WasNot
    );
}
