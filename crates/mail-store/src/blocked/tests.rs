use mail_domain::{AccountId, Address, IsDefault, SenderPattern};
use mail_logic::rules::server::ServerCopy;

use super::*;
use crate::fixture::{self, at, committed, id, identity, open, plan};
use crate::{Store, account, owed};

#[tokio::test]
async fn a_sender_is_listed_once_and_every_account_is_owed_the_change() {
    let (_dir, store) = open().await;
    let (ada, bob) = (id("ada"), id("bob"));
    fixture::add(&store, &ada, "ada@example.test").await;
    fixture::add(&store, &bob, "bob@example.test").await;
    let spam = SenderPattern::parse("@spam.example").unwrap();
    let (first, _) = committed!(store, w => add(&mut w, &spam, at(1)).await);
    let (again, _) = committed!(store, w => add(&mut w, &spam, at(2)).await);
    assert_eq!(
        (first.unwrap(), again.unwrap()),
        (Added::New, Added::Already)
    );
    let mut read = store.read().await.unwrap();
    assert_eq!(list(&mut read).await.unwrap(), std::slice::from_ref(&spam));
    for account in [&ada, &bob] {
        assert!(
            owed::owed(&mut read, account, ServerCopy::Rules)
                .await
                .unwrap()
                .is_some(),
            "{account:?} is not owed the block"
        );
    }
    drop(read);

    let (removed, _) = committed!(store, w => remove(&mut w, &spam).await);
    removed.unwrap();
    assert!(
        list(&mut store.read().await.unwrap())
            .await
            .unwrap()
            .is_empty()
    );
}

/// Whether `account`'s server is owed its rules; and, having looked, that it takes them.
async fn took_what_was_owed(store: &Store, account: &AccountId) -> bool {
    let mut write = store.write().await.unwrap();
    let was = owed::owed(&mut write, account, ServerCopy::Rules)
        .await
        .unwrap()
        .is_some();
    if let Some(change) = owed::change(&mut write, account, ServerCopy::Rules)
        .await
        .unwrap()
    {
        owed::taken(&mut write, account, ServerCopy::Rules, change)
            .await
            .unwrap();
    }
    write.commit().await.unwrap();
    was
}

/// Which entries act, and who needs the list, follow the accounts and their identities.
#[tokio::test]
async fn a_change_of_accounts_or_aliases_owes_every_account_while_anyone_is_blocked() {
    let (_dir, store) = open().await;
    let (ada, bob) = (id("ada"), id("bob"));
    fixture::add(&store, &ada, "ada@example.test").await;
    let alias = identity(&ada, "ada@alias.example", IsDefault::Alternate);
    committed!(store, w => account::insert_identity(&mut w, &alias).await.unwrap());
    assert!(
        !took_what_was_owed(&store, &ada).await,
        "nobody is blocked: there is nothing to send"
    );

    let work = SenderPattern::parse("@work.example").unwrap();
    committed!(store, w => add(&mut w, &work, at(1)).await.unwrap());
    assert!(took_what_was_owed(&store, &ada).await);

    // An account added after the block needs the list.
    fixture::add(&store, &bob, "bob@example.test").await;
    assert!(took_what_was_owed(&store, &bob).await, "the new account");
    assert!(took_what_was_owed(&store, &ada).await);

    // An address of the person's own at a blocked domain stops that block on every account.
    let own = identity(&bob, "me@work.example", IsDefault::Alternate);
    committed!(store, w => account::insert_identity(&mut w, &own).await.unwrap());
    assert!(took_what_was_owed(&store, &ada).await, "an alias added");

    // Writing what is already there, or only a name, sends nothing.
    fixture::add(&store, &ada, "ada@example.test").await;
    committed!(store, w => account::update_plan(&mut w, &ada, &plan("ada@example.test"))
        .await
        .unwrap());
    let mut named = Address::new("me@work.example".parse().unwrap());
    named.name = Some("Me".to_owned());
    committed!(store, w => account::update_identity(&mut w, own.id, &named, None)
        .await
        .unwrap());
    assert!(!took_what_was_owed(&store, &ada).await, "nothing moved");

    let moved = Address::new("me@elsewhere.example".parse().unwrap());
    committed!(store, w => account::update_identity(&mut w, own.id, &moved, None)
        .await
        .unwrap());
    assert!(took_what_was_owed(&store, &ada).await, "an alias changed");
    committed!(store, w => account::remove_identity(&mut w, own.id).await.unwrap());
    assert!(took_what_was_owed(&store, &ada).await, "an alias removed");
    committed!(store, w => account::remove(&mut w, &bob).await.unwrap());
    assert!(took_what_was_owed(&store, &ada).await, "an account removed");
}
