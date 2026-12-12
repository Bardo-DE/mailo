//! Accounts, identities and the lookups beside them: what a caller asks the store for instead of
//! reading its tables.

use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::id::{account_id_from_uuid, new_account_id};
use mail_domain::presets::{self, Manual};
use mail_domain::{
    Address, Draft, DraftId, Identity, IdentityId, IsDefault, LabelOrigin, ThreadId,
};
use mail_store_legacy::testing::{in_memory, seed_default_identity};
use mail_store_legacy::{FollowUpHold, NewAccount, StoreError};

fn at(day: u32) -> Timestamp {
    jiff::civil::date(2026, 9, i8::try_from(day).unwrap())
        .at(12, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp()
}

fn preset(address: &str, host: &str) -> presets::Preset {
    presets::manual(
        address,
        &Manual {
            imap: mail_domain::Endpoint {
                host: format!("imap.{host}"),
                port: 993,
                tls: mail_domain::Tls::Implicit,
            },
            smtp: mail_domain::Endpoint {
                host: format!("smtp.{host}"),
                port: 465,
                tls: mail_domain::Tls::Implicit,
            },
            login: None,
        },
        at(1),
    )
}

fn identity(account: &AccountId, email: &str, default: IsDefault) -> Identity {
    Identity {
        id: IdentityId::generate(),
        account: account.clone(),
        from: Address {
            name: None,
            email: email.parse().unwrap(),
        },
        reply_to: None,
        signature: None,
        default,
    }
}

fn add(
    store: &mail_store_legacy::SqliteStore,
    id: &AccountId,
    preset: &presets::Preset,
    identities: &[Identity],
    day: u32,
) -> Result<(), StoreError> {
    store.upsert_account(&NewAccount {
        id,
        address: &preset.plan.address,
        plan: &preset.plan,
        caps: &preset.expected_caps,
        identities,
        at: at(day),
    })
}

/// A store holding one account, ada@example.test, with no identity yet.
fn with_ada() -> (mail_store_legacy::SqliteStore, AccountId) {
    let store = in_memory();
    let id = new_account_id();
    add(
        &store,
        &id,
        &preset("ada@example.test", "example.test"),
        &[],
        1,
    )
    .unwrap();
    (store, id)
}

#[test]
fn an_account_is_written_whole_and_read_back_by_id_and_by_address() {
    let store = in_memory();
    let id = new_account_id();
    let preset = preset("ada@example.test", "example.test");
    let me = identity(&id, "ada@example.test", IsDefault::Default);
    add(&store, &id, &preset, std::slice::from_ref(&me), 1).unwrap();

    let by_id = store.account(id.clone()).unwrap().expect("by id");
    let by_address = store
        .account_by_address("ada@example.test")
        .unwrap()
        .expect("by address");
    assert_eq!(by_id.id, id);
    assert_eq!(by_address.id, id);
    assert_eq!(by_id.plan.as_ref().unwrap(), &preset.plan);
    assert_eq!(
        by_id.caps.as_ref().unwrap().as_ref().unwrap(),
        &preset.expected_caps
    );
    assert_eq!(
        store.account_caps(id.clone()).unwrap(),
        Some(preset.expected_caps)
    );
    assert_eq!(store.identities(id).unwrap(), vec![me]);
}

#[test]
fn an_address_already_here_keeps_its_id_and_its_identity_and_takes_the_new_plan() {
    let store = in_memory();
    let id = new_account_id();
    let first = preset("ada@example.test", "example.test");
    let mut mine = identity(&id, "ada@example.test", IsDefault::Default);
    add(&store, &id, &first, std::slice::from_ref(&mine), 1).unwrap();
    store.set_signature(mine.id, Some("Ada")).unwrap();
    mine.signature = Some("Ada".to_owned());

    // Added again with a better host, and an identity of the same id that knows nothing of the
    // signature set since.
    let better = preset("ada@example.test", "better.example.test");
    let bare = Identity {
        signature: None,
        ..mine.clone()
    };
    add(&store, &id, &better, &[bare], 9).unwrap();

    let stored = store.account(id.clone()).unwrap().unwrap();
    assert_eq!(stored.plan.unwrap(), better.plan);
    assert_eq!(store.list_accounts().unwrap().len(), 1);
    assert_eq!(
        store.identities(id).unwrap(),
        vec![mine],
        "the signature the user set survives an account being added again"
    );
}

#[test]
fn an_account_whose_identity_cannot_be_written_is_not_written_at_all() {
    // One transaction: the account row, its identities and its capabilities go together. Here
    // the address is held by an account with another id, so the row is updated in place and the
    // identity, written under the new id that no account has, is refused; the update must not
    // outlive it.
    let store = in_memory();
    let held = new_account_id();
    let original = preset("ada@example.test", "example.test");
    add(&store, &held, &original, &[], 1).unwrap();

    let stranger = new_account_id();
    let replacement = preset("ada@example.test", "other.example.test");
    let orphan = identity(&stranger, "ada@example.test", IsDefault::Default);
    let refused = add(&store, &stranger, &replacement, &[orphan], 2);
    assert!(
        matches!(refused, Err(StoreError::Conflict(_))),
        "{refused:?}"
    );

    let stored = store.account(held.clone()).unwrap().unwrap();
    assert_eq!(
        stored.plan.unwrap(),
        original.plan,
        "the plan was replaced though the account was refused"
    );
    assert!(store.identities(held).unwrap().is_empty());
}

#[test]
fn a_plan_that_no_longer_reads_still_lists_the_account() {
    let store = in_memory();
    let id = account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000a1"));
    mail_store_legacy::testing::seed_account(&store, id.clone(), "old@example.test");

    let listed = store.list_accounts().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].address, "old@example.test");
    assert!(
        matches!(listed[0].plan, Err(StoreError::Decode { .. })),
        "{:?}",
        listed[0].plan
    );
    assert!(listed[0].caps.is_none(), "nothing has connected");
}

#[test]
fn accounts_are_listed_oldest_first() {
    let store = in_memory();
    let (newer, older) = (new_account_id(), new_account_id());
    add(&store, &newer, &preset("b@example.test", "b.test"), &[], 5).unwrap();
    add(&store, &older, &preset("a@example.test", "a.test"), &[], 2).unwrap();

    let order: Vec<AccountId> = store
        .list_accounts()
        .unwrap()
        .into_iter()
        .map(|account| account.id)
        .collect();
    assert_eq!(order, vec![older, newer]);
}

#[test]
fn setting_the_plan_replaces_it_and_says_so_of_an_account_not_there() {
    let (store, id) = with_ada();
    let next = preset("ada@example.test", "next.example.test").plan;
    store.set_account_plan(id.clone(), &next).unwrap();
    assert_eq!(store.account(id).unwrap().unwrap().plan.unwrap(), next);

    let ghost = new_account_id();
    match store.set_account_plan(ghost.clone(), &next) {
        Err(StoreError::NoAccount(id)) => assert_eq!(id, ghost),
        other => panic!("{other:?}"),
    }
}

#[test]
fn identities_come_default_first_then_by_id() {
    let (store, id) = with_ada();
    let alias = identity(&id, "alias@example.test", IsDefault::Alternate);
    let main = identity(&id, "ada@example.test", IsDefault::Default);
    store
        .upsert_account(&NewAccount {
            id: &id,
            address: "ada@example.test",
            plan: &preset("ada@example.test", "example.test").plan,
            caps: &preset("ada@example.test", "example.test").expected_caps,
            identities: &[alias.clone(), main.clone()],
            at: at(1),
        })
        .unwrap();

    let all = store.identities(id).unwrap();
    assert_eq!(all[0], main);
    assert_eq!(all[1], alias);
    assert_eq!(store.identity(alias.id).unwrap(), Some(alias.clone()));
    assert_eq!(
        store
            .identity_for_address(" ALIAS@example.test ")
            .unwrap()
            .map(|found| found.id),
        Some(alias.id),
        "found by address, whatever its case"
    );
    assert_eq!(store.identity(IdentityId::generate()).unwrap(), None);
}

#[test]
fn a_signature_is_set_and_cleared_on_its_identity() {
    let (store, id) = with_ada();
    let mine = seed_default_identity(&store, id.clone(), "ada@example.test", Some("Ada"));

    store
        .set_signature(mine, Some("Ada, sent from mailo"))
        .unwrap();
    assert_eq!(
        store.identity(mine).unwrap().unwrap().signature.as_deref(),
        Some("Ada, sent from mailo")
    );
    store.set_signature(mine, None).unwrap();
    assert_eq!(store.identity(mine).unwrap().unwrap().signature, None);
}

#[test]
fn a_label_the_user_names_twice_on_one_account_is_a_conflict() {
    let (store, id) = with_ada();

    let first = store.create_label(id.clone(), "travel").unwrap();
    assert!(matches!(
        store.create_label(id.clone(), "travel"),
        Err(StoreError::Conflict(_))
    ));
    let labels = mail_store_legacy::Store::labels(&store, id.clone()).unwrap();
    assert_eq!(labels.len(), 1);
    assert_eq!(labels[0].id, first);
    assert_eq!(labels[0].origin, LabelOrigin::User);

    // The same word on another account is another label.
    let other = new_account_id();
    add(
        &store,
        &other,
        &preset("bee@example.test", "bee.test"),
        &[],
        2,
    )
    .unwrap();
    store.create_label(other, "travel").unwrap();
}

#[test]
fn the_send_limit_is_kept_beside_the_caps_and_survives_their_rewrite() {
    use mail_store_legacy::Store;
    let (store, id) = with_ada();
    assert_eq!(
        store.send_limit(id.clone()).unwrap(),
        None,
        "stated before asked"
    );

    store.put_send_limit(id.clone(), Some(35_882_577)).unwrap();
    assert_eq!(store.send_limit(id.clone()).unwrap(), Some(35_882_577));

    // A sync writes the whole capabilities row again; what the submission heard stays.
    let caps = preset("ada@example.test", "example.test").expected_caps;
    store.put_caps(id.clone(), &caps, at(2)).unwrap();
    assert_eq!(store.send_limit(id.clone()).unwrap(), Some(35_882_577));

    store.put_send_limit(id.clone(), None).unwrap();
    assert_eq!(store.send_limit(id.clone()).unwrap(), None, "cleared");

    // An account with nowhere to keep it is not an error, and keeps nothing.
    let stranger = new_account_id();
    store.put_send_limit(stranger.clone(), Some(1)).unwrap();
    assert_eq!(store.send_limit(stranger).unwrap(), None);
}

#[test]
fn the_notify_floor_is_armed_once_and_then_read_back() {
    let (store, id) = with_ada();

    assert_eq!(store.arm_notify_floor(id.clone(), at(3)).unwrap(), at(3));
    assert_eq!(
        store.arm_notify_floor(id, at(20)).unwrap(),
        at(3),
        "the first writer wins"
    );
}

#[test]
fn arming_the_notify_floor_again_wakes_no_one_who_reads_the_accounts() {
    let (store, id) = with_ada();
    let rx = store.subscribe();

    store.arm_notify_floor(id.clone(), at(3)).unwrap();
    assert_eq!(rx.try_iter().count(), 1, "the first arming is a change");

    store.arm_notify_floor(id, at(20)).unwrap();
    assert_eq!(rx.try_iter().count(), 0, "a floor already armed is not");
}

#[test]
fn a_hold_is_kept_replaced_listed_and_let_go() {
    let (store, id) = with_ada();
    let draft = DraftId::generate();
    let mut hold = FollowUpHold {
        draft,
        account: id,
        message_id: mail_domain::RfcMessageId::parse("m1@example.test").unwrap(),
        thread: Some(ThreadId::generate()),
        at: at(10),
        set: at(4),
    };
    store.hold_follow_up(&hold).unwrap();
    hold.message_id = mail_domain::RfcMessageId::parse("m2@example.test").unwrap();
    hold.thread = None;
    store.hold_follow_up(&hold).unwrap();

    assert_eq!(store.follow_up_holds().unwrap(), vec![hold]);
    store.release_follow_up(draft).unwrap();
    assert!(store.follow_up_holds().unwrap().is_empty());
    store.release_follow_up(draft).unwrap();
}

#[test]
fn a_message_is_found_by_the_message_id_it_came_with() {
    use mail_store_legacy::Store;
    let (store, id) = with_ada();

    assert_eq!(
        store
            .message_by_rfc_id(
                id.clone(),
                &mail_domain::RfcMessageId::parse("nope@example.test").unwrap()
            )
            .unwrap(),
        None
    );
    assert_eq!(
        store
            .thread_by_rfc_id(
                id.clone(),
                &mail_domain::RfcMessageId::parse("nope@example.test").unwrap()
            )
            .unwrap(),
        None
    );

    let raw = store.blobs().put(b"raw").unwrap();
    let message = mail_domain::Message {
        id: mail_domain::MessageId::generate(),
        thread: ThreadId::generate(),
        account: id.clone(),
        key: mail_domain::MessageKey::Rfc(
            mail_domain::RfcMessageId::parse("m1@example.test").unwrap(),
        ),
        date: at(2),
        from: Some(Address {
            name: None,
            email: "bee@example.test".parse().unwrap(),
        }),
        subject: "hello".to_owned(),
        rfc_message_id: mail_domain::RfcMessageId::parse("m1@example.test"),
        body: mail_domain::Body::Present { text: None, raw },
        ..crate::support::message(0)
    };
    let (mid, tid) = (message.id, message.thread);
    store
        .apply(
            id.clone(),
            &mail_domain::Patch {
                id: mail_domain::ChangeId::generate(),
                changes: vec![mail_domain::Change::MessageUpsert(Box::new(message))],
            },
            jiff::Timestamp::now(),
        )
        .unwrap();

    assert_eq!(
        store
            .message_by_rfc_id(
                id.clone(),
                &mail_domain::RfcMessageId::parse("m1@example.test").unwrap()
            )
            .unwrap(),
        Some(mid)
    );
    assert_eq!(
        store
            .thread_by_rfc_id(
                id,
                &mail_domain::RfcMessageId::parse("m1@example.test").unwrap()
            )
            .unwrap(),
        Some(tid)
    );
}

#[test]
fn blobs_are_read_and_written_without_naming_a_connection() {
    let store = in_memory();
    let small = store.blobs().put(b"hello").unwrap();
    assert_eq!(store.blobs().put(b"hello").unwrap(), small);
    assert_eq!(store.blobs().get(small).unwrap(), b"hello");
    assert_eq!(store.blobs().head(small, 2).unwrap(), b"he");
    assert_eq!(store.blobs().size(small).unwrap(), 5);
    assert!(store.blobs().get(mail_domain::BlobId::generate()).is_err());
}

#[test]
fn an_alias_is_added_edited_and_removed_and_its_drafts_go_to_the_default() {
    let (store, id) = with_ada();
    let main = identity(&id, "ada@example.test", IsDefault::Default);
    store.add_identity(&main).unwrap();
    let alias = Identity {
        reply_to: Some(Address {
            name: None,
            email: "replies@example.test".parse().unwrap(),
        }),
        ..identity(&id, "ada@lovelace.test", IsDefault::Alternate)
    };
    store.add_identity(&alias).unwrap();
    assert_eq!(
        store.identities(id.clone()).unwrap(),
        [main.clone(), alias.clone()]
    );

    // An address the account already sends as, in any case, is refused, and nothing is added.
    let twice = identity(&id, "ADA@lovelace.test", IsDefault::Alternate);
    assert!(matches!(
        store.add_identity(&twice),
        Err(StoreError::AddressTaken(_))
    ));
    // On an account that is not here, too.
    let stray = identity(&new_account_id(), "who@example.test", IsDefault::Alternate);
    assert!(matches!(
        store.add_identity(&stray),
        Err(StoreError::NoAccount(_))
    ));
    assert_eq!(store.identities(id.clone()).unwrap().len(), 2);

    // Edited: a name, a new address, no Reply-To; its own address in another case is not taken.
    let named = Address {
        name: Some("Ada L.".to_owned()),
        email: "countess@lovelace.test".parse().unwrap(),
    };
    store.edit_identity(alias.id, &named, None).unwrap();
    let edited = store.identity(alias.id).unwrap().unwrap();
    assert_eq!(edited.from, named);
    assert_eq!(edited.reply_to, None);
    assert_eq!(edited.default, IsDefault::Alternate);
    let same = Address {
        name: None,
        email: "COUNTESS@lovelace.test".parse().unwrap(),
    };
    store.edit_identity(alias.id, &same, None).unwrap();
    assert!(matches!(
        store.edit_identity(alias.id, &main.from, None),
        Err(StoreError::AddressTaken(_))
    ));
    assert!(matches!(
        store.edit_identity(IdentityId::generate(), &named, None),
        Err(StoreError::NoIdentity(_))
    ));

    // A draft written as the alias outlives it, from the default.
    let draft = Draft {
        account: id.clone(),
        ..Draft::blank(&edited, at(2))
    };
    mail_store_legacy::Store::apply(
        &store,
        id.clone(),
        &mail_domain::Patch {
            id: mail_domain::ChangeId::generate(),
            changes: vec![mail_domain::Change::DraftUpsert(Box::new(draft.clone()))],
        },
        jiff::Timestamp::now(),
    )
    .unwrap();
    store.remove_identity(alias.id).unwrap();
    assert_eq!(
        store.identities(id.clone()).unwrap(),
        std::slice::from_ref(&main)
    );
    assert_eq!(
        mail_store_legacy::Store::draft(&store, draft.id)
            .unwrap()
            .identity,
        main.id
    );

    // The default stays: without it the account has nothing to send as.
    assert!(matches!(
        store.remove_identity(main.id),
        Err(StoreError::Conflict(_))
    ));
    assert!(matches!(
        store.remove_identity(alias.id),
        Err(StoreError::NoIdentity(_))
    ));
}
