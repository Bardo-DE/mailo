use mail_domain::{
    AccountCaps, ArchiveMeans, FolderRoles, IsDefault, MailboxRole, ServerLabels, Signature,
    SignatureId, SignatureUse, SpecialUse,
};

use super::*;
use crate::fixture::{self, at, committed, id, identity, open, plan};
use crate::{Areas, Store, folder};

/// `ada` at `ada@example.test`, with one default identity.
async fn with_ada() -> (tempfile::TempDir, Store, AccountId, mail_domain::Identity) {
    let (dir, store) = open().await;
    let ada = id("ada");
    let mut plan = plan("ada@example.test");
    let main = identity(&ada, "ada@example.test", IsDefault::Default);
    plan.identities = vec![main.clone()];
    let caps = fixture::caps();
    committed!(store, w => put(&mut w, &NewAccount { id: &ada, plan: &plan, caps: Some(&caps), at: at(10) })
        .await
        .unwrap());
    (dir, store, ada, main)
}

#[tokio::test]
async fn an_account_is_written_whole_read_back_by_id_and_address_and_listed_oldest_first() {
    let (_dir, store, ada, main) = with_ada().await;
    fixture::add(&store, &id("bob"), "bob@example.test").await;
    let mut read = store.read().await.unwrap();

    let stored = get(&mut read, &ada).await.unwrap().unwrap();
    assert_eq!(stored.id, ada);
    assert_eq!(stored.plan.address, "ada@example.test");
    assert_eq!(stored.plan.identities, vec![main]);
    assert_eq!(stored.caps, Some(fixture::caps()));
    assert_eq!(stored.created_at, at(10));
    assert_eq!(stored.syncing, Syncing::On);
    assert_eq!(stored.description, None);
    assert_eq!(stored.notify_from, None);
    assert_eq!(stored.passes, Passes::default());
    assert_eq!(
        by_address(&mut read, "ada@example.test").await.unwrap(),
        Some(stored.clone())
    );
    assert_eq!(
        by_address(&mut read, "nobody@example.test").await.unwrap(),
        None
    );
    assert_eq!(get(&mut read, &id("nobody")).await.unwrap(), None);
    let listed: Vec<_> = list(&mut read)
        .await
        .unwrap()
        .into_iter()
        .map(|a| a.id)
        .collect();
    assert_eq!(
        listed,
        vec![id("bob"), ada],
        "bob was created at 1, ada at 10"
    );
}

#[tokio::test]
async fn an_address_already_here_keeps_its_id_its_age_and_its_identities_and_takes_the_new_plan() {
    let (_dir, store, ada, main) = with_ada().await;
    let mut newer = plan("ada@example.test");
    newer.incoming = mail_domain::Incoming::Local;
    let another = identity(&ada, "ada@elsewhere.test", IsDefault::Alternate);
    newer.identities = vec![main.clone(), another.clone()];
    committed!(store, w => put(&mut w, &NewAccount { id: &ada, plan: &newer, caps: None, at: at(99) })
        .await
        .unwrap());
    let mut read = store.read().await.unwrap();
    let stored = get(&mut read, &ada).await.unwrap().unwrap();
    assert_eq!(stored.plan.incoming, mail_domain::Incoming::Local);
    assert_eq!(stored.created_at, at(10));
    assert_eq!(
        stored.caps,
        Some(fixture::caps()),
        "no caps given keeps the ones held"
    );
    assert_eq!(stored.plan.identities, vec![main, another]);
    assert_eq!(list(&mut read).await.unwrap().len(), 1);
}

#[tokio::test]
async fn an_identity_that_cannot_go_with_its_account_refuses_the_write() {
    let (_dir, store, _ada, _) = with_ada().await;
    // The address is ada's, so the upsert takes her row; eve has no row for her identity to hang on.
    let mut theirs = plan("ada@example.test");
    theirs.identities = vec![identity(&id("eve"), "eve@example.test", IsDefault::Default)];
    let mut write = store.write().await.unwrap();
    let refused = put(
        &mut write,
        &NewAccount {
            id: &id("eve"),
            plan: &theirs,
            caps: None,
            at: at(1),
        },
    )
    .await;
    assert!(
        matches!(refused, Err(StoreError::Conflict { .. })),
        "{refused:?}"
    );
    drop(write);

    let mut two = plan("two@example.test");
    two.identities = vec![
        identity(&id("two"), "a@example.test", IsDefault::Default),
        identity(&id("two"), "b@example.test", IsDefault::Default),
    ];
    let mut write = store.write().await.unwrap();
    let refused = put(
        &mut write,
        &NewAccount {
            id: &id("two"),
            plan: &two,
            caps: None,
            at: at(1),
        },
    )
    .await;
    assert!(
        matches!(refused, Err(StoreError::Conflict { .. })),
        "one default each: {refused:?}"
    );
    drop(write);
    let mut read = store.read().await.unwrap();
    assert_eq!(
        get(&mut read, &id("two")).await.unwrap(),
        None,
        "the dropped write left nothing"
    );
}

#[tokio::test]
async fn the_one_default_identity_is_the_schemas_and_set_default_moves_it() {
    let (_dir, store, ada, main) = with_ada().await;
    let alias = identity(&ada, "alias@example.test", IsDefault::Alternate);
    committed!(store, w => insert_identity(&mut w, &alias).await.unwrap());

    let second_default = identity(&ada, "other@example.test", IsDefault::Default);
    let mut write = store.write().await.unwrap();
    let refused = insert_identity(&mut write, &second_default).await;
    assert!(
        matches!(refused, Err(StoreError::Conflict { .. })),
        "{refused:?}"
    );
    drop(write);

    let ((), topics) =
        committed!(store, w => set_default_identity(&mut w, alias.id).await.unwrap());
    assert!(topics.accounts.contains(&ada));
    let mut read = store.read().await.unwrap();
    let all = identities(&mut read, &ada).await.unwrap();
    assert_eq!(
        all.iter().map(|i| (i.id, i.default)).collect::<Vec<_>>(),
        vec![
            (alias.id, IsDefault::Default),
            (main.id, IsDefault::Alternate)
        ],
        "the default comes first"
    );
}

#[tokio::test]
async fn an_alias_is_added_edited_found_and_removed_and_the_default_cannot_be() {
    let (_dir, store, ada, main) = with_ada().await;
    let alias = identity(&ada, "Alias@Example.Test", IsDefault::Alternate);
    let ((), topics) = committed!(store, w => insert_identity(&mut w, &alias).await.unwrap());
    assert!(topics.accounts.contains(&ada));

    let mut write = store.write().await.unwrap();
    let same_address = identity(&ada, "alias@example.test", IsDefault::Alternate);
    let refused = insert_identity(&mut write, &same_address).await;
    assert!(
        matches!(refused, Err(StoreError::Conflict { .. })),
        "ignoring case: {refused:?}"
    );
    let ghost = identity(&id("nobody"), "x@example.test", IsDefault::Default);
    assert!(matches!(
        insert_identity(&mut write, &ghost).await,
        Err(StoreError::NotFound { what: "account" })
    ));
    let clash = update_identity(&mut write, alias.id, &main.from, None).await;
    assert!(
        matches!(clash, Err(StoreError::Conflict { .. })),
        "{clash:?}"
    );
    drop(write);

    let renamed = mail_domain::Address::named("Ada L", "ada.l@example.test".parse().unwrap());
    let reply = mail_domain::Address::named("Replies", "replies@example.test".parse().unwrap());
    committed!(store, w => update_identity(&mut w, alias.id, &renamed, Some(&reply)).await.unwrap());
    let mut read = store.read().await.unwrap();
    let edited = identity::identity(&mut read, alias.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(edited.from, renamed);
    assert_eq!(edited.reply_to, Some(reply));
    assert_eq!(edited.default, IsDefault::Alternate);
    assert_eq!(
        identity_for_address(&mut read, " ADA.L@example.test ")
            .await
            .unwrap()
            .map(|i| i.id),
        Some(alias.id)
    );
    assert_eq!(
        identity_addresses(&mut read).await.unwrap(),
        vec!["ada.l@example.test", "ada@example.test"]
    );
    drop(read);

    let mut write = store.write().await.unwrap();
    assert!(matches!(
        remove_identity(&mut write, main.id).await,
        Err(StoreError::Conflict { .. })
    ));
    drop(write);
    let ((), topics) = committed!(store, w => remove_identity(&mut w, alias.id).await.unwrap());
    assert!(topics.accounts.contains(&ada));
    let mut write = store.write().await.unwrap();
    assert!(matches!(
        remove_identity(&mut write, alias.id).await,
        Err(StoreError::NotFound { what: "identity" })
    ));
}

fn signature(
    identity: mail_domain::IdentityId,
    name: &str,
    new_mail: bool,
    replies: bool,
) -> Signature {
    Signature {
        id: SignatureId::generate(),
        identity,
        name: name.to_owned(),
        html: None,
        text: format!("-- {name}"),
        new_mail: crate::codec::default_of(new_mail),
        replies: crate::codec::default_of(replies),
    }
}

#[tokio::test]
async fn signatures_are_listed_oldest_first_rewritten_in_place_and_one_default_per_use() {
    let (_dir, store, ada, main) = with_ada().await;
    let long = signature(main.id, "Long", true, false);
    let short = signature(main.id, "Short", false, true);
    let (_, topics) = committed!(store, w => {
        put_signature(&mut w, &long).await.unwrap();
        put_signature(&mut w, &short).await.unwrap();
    });
    assert!(topics.accounts.contains(&ada));

    let mut read = store.read().await.unwrap();
    let ids = |all: Vec<Signature>| all.into_iter().map(|s| s.id).collect::<Vec<_>>();
    assert_eq!(
        ids(signatures(&mut read, main.id).await.unwrap()),
        vec![long.id, short.id]
    );
    assert_eq!(
        default_signature(&mut read, main.id, SignatureUse::NewMail)
            .await
            .unwrap()
            .map(|s| s.id),
        Some(long.id)
    );
    drop(read);

    // The short one becomes the default for both: the flag leaves the long one.
    let both = Signature {
        new_mail: IsDefault::Default,
        ..short.clone()
    };
    let reworded = Signature {
        text: "-- Long, reworded".to_owned(),
        new_mail: IsDefault::Alternate,
        ..long.clone()
    };
    committed!(store, w => {
        put_signature(&mut w, &both).await.unwrap();
        put_signature(&mut w, &reworded).await.unwrap();
    });
    let mut read = store.read().await.unwrap();
    assert_eq!(
        ids(signatures(&mut read, main.id).await.unwrap()),
        vec![long.id, short.id]
    );
    assert_eq!(
        signature::signature(&mut read, long.id).await.unwrap(),
        Some(reworded)
    );
    for purpose in [SignatureUse::NewMail, SignatureUse::Replies] {
        let default = default_signature(&mut read, main.id, purpose)
            .await
            .unwrap();
        assert_eq!(default.map(|s| s.id), Some(short.id));
    }
}

#[tokio::test]
async fn a_removed_signature_is_gone_and_one_for_no_identity_is_refused() {
    let (_dir, store, _ada, main) = with_ada().await;
    let one = signature(main.id, "One", true, true);
    committed!(store, w => put_signature(&mut w, &one).await.unwrap());
    committed!(store, w => remove_signature(&mut w, one.id).await.unwrap());
    let mut write = store.write().await.unwrap();
    assert!(matches!(
        remove_signature(&mut write, one.id).await,
        Err(StoreError::NotFound { what: "signature" })
    ));
    let orphan = signature(mail_domain::IdentityId::generate(), "Orphan", false, false);
    assert!(matches!(
        put_signature(&mut write, &orphan).await,
        Err(StoreError::NotFound { what: "identity" })
    ));
}

#[tokio::test]
async fn an_identitys_signature_is_its_default_for_new_mail_and_set_signature_writes_it() {
    let (_dir, store, ada, _main) = with_ada().await;
    let mut signed = identity(&ada, "signed@example.test", IsDefault::Alternate);
    signed.signature = Some("-- Ada".to_owned());
    committed!(store, w => insert_identity(&mut w, &signed).await.unwrap());
    let mut read = store.read().await.unwrap();
    let all = signatures(&mut read, signed.id).await.unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(
        (all[0].new_mail, all[0].replies),
        (IsDefault::Default, IsDefault::Default)
    );
    assert_eq!(
        identity::identity(&mut read, signed.id)
            .await
            .unwrap()
            .unwrap()
            .signature
            .as_deref(),
        Some("-- Ada")
    );
    drop(read);

    committed!(store, w => set_signature(&mut w, signed.id, Some("-- Ada L")).await.unwrap());
    committed!(store, w => set_signature(&mut w, signed.id, Some("-- Ada Lovelace")).await.unwrap());
    let mut read = store.read().await.unwrap();
    assert_eq!(
        signatures(&mut read, signed.id).await.unwrap().len(),
        1,
        "written over, not added"
    );
    assert_eq!(
        identity::identity(&mut read, signed.id)
            .await
            .unwrap()
            .unwrap()
            .signature
            .as_deref(),
        Some("-- Ada Lovelace")
    );
    drop(read);

    committed!(store, w => set_signature(&mut w, signed.id, None).await.unwrap());
    let mut read = store.read().await.unwrap();
    assert!(signatures(&mut read, signed.id).await.unwrap().is_empty());
    assert_eq!(
        identity::identity(&mut read, signed.id)
            .await
            .unwrap()
            .unwrap()
            .signature,
        None
    );
}

#[tokio::test]
async fn the_plan_is_replaced_and_an_account_that_is_not_there_is_said() {
    let (_dir, store, ada, _) = with_ada().await;
    let mut local = plan("ada@example.test");
    local.outgoing = mail_domain::Outgoing::Nowhere;
    let ((), topics) = committed!(store, w => update_plan(&mut w, &ada, &local).await.unwrap());
    assert!(topics.accounts.contains(&ada));
    let mut read = store.read().await.unwrap();
    assert_eq!(
        get(&mut read, &ada).await.unwrap().unwrap().plan.outgoing,
        mail_domain::Outgoing::Nowhere
    );
    drop(read);
    let mut write = store.write().await.unwrap();
    assert!(matches!(
        update_plan(&mut write, &id("nobody"), &local).await,
        Err(StoreError::NotFound { what: "account" })
    ));
}

#[tokio::test]
async fn what_the_person_says_of_an_account_is_kept_and_published() {
    let (_dir, store, ada, _) = with_ada().await;
    let ((), topics) = committed!(store, w => {
        set_description(&mut w, &ada, Some("  Work  ")).await.unwrap();
        set_syncing(&mut w, &ada, Syncing::Paused).await.unwrap();
        set_keep_labels(&mut w, &ada, true).await.unwrap();
        put_send_limit(&mut w, &ada, Some(25_000_000)).await.unwrap();
    });
    assert!(topics.accounts.contains(&ada));
    assert!(!topics.accounts.contains(&id("bob")));
    let mut read = store.read().await.unwrap();
    let stored = get(&mut read, &ada).await.unwrap().unwrap();
    assert_eq!(stored.description.as_deref(), Some("Work"));
    assert_eq!(
        (stored.syncing, stored.keep_labels, stored.send_limit),
        (Syncing::Paused, true, Some(25_000_000))
    );
    assert_eq!(send_limit(&mut read, &ada).await.unwrap(), Some(25_000_000));
    drop(read);

    committed!(store, w => {
        set_description(&mut w, &ada, Some("   ")).await.unwrap();
        put_send_limit(&mut w, &ada, None).await.unwrap();
    });
    let mut read = store.read().await.unwrap();
    assert_eq!(
        get(&mut read, &ada).await.unwrap().unwrap().description,
        None
    );
    assert_eq!(send_limit(&mut read, &ada).await.unwrap(), None);
    drop(read);

    let mut write = store.write().await.unwrap();
    let nobody = id("nobody");
    assert!(matches!(
        set_description(&mut write, &nobody, None).await,
        Err(StoreError::NotFound { .. })
    ));
    assert!(matches!(
        set_syncing(&mut write, &nobody, Syncing::On).await,
        Err(StoreError::NotFound { .. })
    ));
    assert!(matches!(
        set_keep_labels(&mut write, &nobody, true).await,
        Err(StoreError::NotFound { .. })
    ));
    assert!(matches!(
        put_send_limit(&mut write, &nobody, None).await,
        Err(StoreError::NotFound { .. })
    ));
}

#[tokio::test]
async fn caps_come_back_with_the_folders_roles_and_the_persons_choices_laid_over() {
    let (_dir, store, ada, _) = with_ada().await;
    let mut observed = fixture::caps();
    observed.labels = ServerLabels::Keywords;
    observed.archive = ArchiveMeans::MoveToFolder("Archive".to_owned());
    // Roles in the caps are not kept: the folder table has them.
    observed.folders = FolderRoles(vec![("Ignored".to_owned(), MailboxRole::Sent)]);
    let (_, topics) = committed!(store, w => {
        put_caps(&mut w, &ada, &observed).await.unwrap();
        folder::replace_listing(&mut w, &ada, &[
            folder::Listed { folder: fixture::folder(&ada, "Sent Items", Some(SpecialUse::Sent)), role: Some(MailboxRole::Sent) },
            folder::Listed { folder: fixture::folder(&ada, "Archive", Some(SpecialUse::Archive)), role: Some(MailboxRole::Archive) },
            folder::Listed { folder: fixture::folder(&ada, "Old mail", None), role: None },
        ]).await.unwrap();
    });
    assert!(topics.accounts.contains(&ada));

    let mut read = store.read().await.unwrap();
    let caps = caps(&mut read, &ada).await.unwrap().unwrap();
    assert_eq!(
        caps.folders,
        FolderRoles(vec![
            ("Archive".to_owned(), MailboxRole::Archive),
            ("Sent Items".to_owned(), MailboxRole::Sent)
        ])
    );
    assert_eq!(
        caps.labels,
        ServerLabels::LocalOnly,
        "labels stay here until the person says"
    );
    drop(read);

    committed!(store, w => {
        set_keep_labels(&mut w, &ada, true).await.unwrap();
        folder::pick_role(&mut w, &ada, MailboxRole::Archive, Some("Old mail")).await.unwrap();
    });
    let mut read = store.read().await.unwrap();
    let caps = caps_of(&mut read, &ada).await;
    assert_eq!(caps.labels, ServerLabels::Keywords);
    assert_eq!(
        caps.archive,
        ArchiveMeans::MoveToFolder("Old mail".to_owned())
    );
    assert_eq!(caps.folders.path(MailboxRole::Archive), Some("Old mail"));
    assert_eq!(caps.observed_at, at(1_000));
    assert_eq!(super::caps(&mut read, &id("nobody")).await.unwrap(), None);
}

async fn caps_of(read: &mut crate::Read, account: &AccountId) -> AccountCaps {
    super::caps(read, account).await.unwrap().unwrap()
}

#[tokio::test]
async fn the_notify_floor_is_armed_once_and_arming_again_publishes_nothing() {
    let (_dir, store, ada, _) = with_ada().await;
    let (first, topics) =
        committed!(store, w => arm_notify_floor(&mut w, &ada, at(500)).await.unwrap());
    assert_eq!(first, at(500));
    assert!(topics.accounts.contains(&ada));
    let (again, topics) =
        committed!(store, w => arm_notify_floor(&mut w, &ada, at(900)).await.unwrap());
    assert_eq!(again, at(500));
    assert!(topics.is_empty());
    let mut write = store.write().await.unwrap();
    assert!(matches!(
        arm_notify_floor(&mut write, &id("nobody"), at(1)).await,
        Err(StoreError::NotFound { .. })
    ));
}

#[tokio::test]
async fn a_finish_clears_a_failure_and_a_failure_keeps_the_finish() {
    let (_dir, store, ada, _) = with_ada().await;
    let mut read = store.read().await.unwrap();
    assert_eq!(
        passes(&mut read, &ada).await.unwrap(),
        Some(Passes::default())
    );
    assert_eq!(passes(&mut read, &id("nobody")).await.unwrap(), None);
    drop(read);

    let ((), topics) = committed!(store, w => pass_finished(&mut w, &ada, at(100)).await.unwrap());
    assert!(topics.accounts.contains(&ada));
    committed!(store, w => pass_failed(&mut w, &ada, at(200), "the server said no").await.unwrap());
    let mut read = store.read().await.unwrap();
    assert_eq!(
        passes(&mut read, &ada).await.unwrap(),
        Some(Passes {
            finished: Some(at(100)),
            failed: Some(PassFailed {
                at: at(200),
                why: "the server said no".to_owned()
            })
        })
    );
    drop(read);
    committed!(store, w => pass_finished(&mut w, &ada, at(300)).await.unwrap());
    let mut read = store.read().await.unwrap();
    assert_eq!(
        get(&mut read, &ada).await.unwrap().unwrap().passes,
        Passes {
            finished: Some(at(300)),
            failed: None
        }
    );
    drop(read);
    let mut write = store.write().await.unwrap();
    assert!(matches!(
        pass_finished(&mut write, &id("nobody"), at(1)).await,
        Err(StoreError::NotFound { .. })
    ));
    assert!(matches!(
        pass_failed(&mut write, &id("nobody"), at(1), "x").await,
        Err(StoreError::NotFound { .. })
    ));
}

#[tokio::test]
async fn a_relay_is_set_registered_with_and_subscribed_through_and_a_new_key_forgets_the_subscription()
 {
    let (_dir, store, ada, _) = with_ada().await;
    let mut read = store.read().await.unwrap();
    assert_eq!(
        graph_push(&mut read, &ada).await.unwrap(),
        GraphPush::default()
    );
    drop(read);

    let key = Registered {
        relay: "https://relay.example.test".to_owned(),
        key: "k1".to_owned(),
    };
    let sub = Subscribed {
        id: "sub-1".to_owned(),
        expires: at(5_000),
    };
    let (_, topics) = committed!(store, w => {
        set_push_relay(&mut w, &ada, Some("https://relay.example.test")).await.unwrap();
        push_registered(&mut w, &ada, &key).await.unwrap();
        push_subscribed(&mut w, &ada, Some(&sub)).await.unwrap();
    });
    assert!(topics.accounts.contains(&ada));
    let mut read = store.read().await.unwrap();
    assert_eq!(
        graph_push(&mut read, &ada).await.unwrap(),
        GraphPush {
            relay: Some("https://relay.example.test".to_owned()),
            registered: Some(key),
            subscription: Some(sub)
        }
    );
    drop(read);

    let other = Registered {
        relay: "https://other.example.test".to_owned(),
        key: "k2".to_owned(),
    };
    committed!(store, w => push_registered(&mut w, &ada, &other).await.unwrap());
    let mut read = store.read().await.unwrap();
    let held = graph_push(&mut read, &ada).await.unwrap();
    assert_eq!((held.registered, held.subscription), (Some(other), None));
    assert_eq!(
        held.relay.as_deref(),
        Some("https://relay.example.test"),
        "the relay set is kept"
    );
    drop(read);

    let mut write = store.write().await.unwrap();
    assert!(matches!(
        set_push_relay(&mut write, &id("nobody"), None).await,
        Err(StoreError::NotFound { .. })
    ));
    assert!(matches!(
        push_registered(&mut write, &id("nobody"), &held_key()).await,
        Err(StoreError::NotFound { .. })
    ));
}

fn held_key() -> Registered {
    Registered {
        relay: "r".to_owned(),
        key: "k".to_owned(),
    }
}

#[tokio::test]
async fn deleting_an_account_takes_what_hangs_on_it_and_says_so() {
    let (_dir, store, ada, main) = with_ada().await;
    fixture::add(&store, &id("bob"), "bob@example.test").await;
    committed!(store, w => {
        put_signature(&mut w, &signature(main.id, "Sig", true, true)).await.unwrap();
        set_push_relay(&mut w, &ada, Some("https://relay.example.test")).await.unwrap();
        folder::put(&mut w, &ada, &fixture::folder(&ada, "INBOX", Some(SpecialUse::Inbox))).await.unwrap();
        crate::label::create(&mut w, &ada, "Receipts").await.unwrap();
        folder::put(&mut w, &id("bob"), &fixture::folder(&id("bob"), "INBOX", None)).await.unwrap();
    });
    let (gone, topics) = committed!(store, w => remove(&mut w, &ada).await.unwrap());
    assert!(gone);
    assert!(topics.accounts.contains(&ada));
    assert!(topics.areas.contains(Areas::FOLDERS | Areas::LABELS));

    let mut read = store.read().await.unwrap();
    assert_eq!(get(&mut read, &ada).await.unwrap(), None);
    assert!(identities(&mut read, &ada).await.unwrap().is_empty());
    assert!(signatures(&mut read, main.id).await.unwrap().is_empty());
    assert!(folder::list(&mut read, &ada).await.unwrap().is_empty());
    assert!(
        crate::label::list(&mut read, &ada)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        graph_push(&mut read, &ada).await.unwrap(),
        GraphPush::default()
    );
    assert_eq!(
        folder::list(&mut read, &id("bob")).await.unwrap().len(),
        1,
        "bob's stay"
    );
    drop(read);

    let (again, topics) = committed!(store, w => remove(&mut w, &ada).await.unwrap());
    assert!(!again);
    assert!(topics.is_empty());
}
