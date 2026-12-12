use mail_domain::{ArchiveMeans, Hue, Label, LabelId, LabelOrigin, ServerLabels};

use super::*;
use crate::fixture::{self, committed, id, open};
use crate::{Areas, Store};

async fn ada() -> (tempfile::TempDir, Store, AccountId) {
    let (dir, store) = open().await;
    let ada = id("ada");
    fixture::add(&store, &ada, "ada@example.test").await;
    (dir, store, ada)
}

fn label(account: &AccountId, name: &str, origin: LabelOrigin) -> Label {
    Label {
        id: LabelId::generate(),
        account: account.clone(),
        name: name.to_owned(),
        color: None,
        origin,
    }
}

#[tokio::test]
async fn a_label_is_written_and_read_back_by_id_name_and_account_by_name() {
    let (_dir, store, ada) = ada().await;
    fixture::add(&store, &id("bob"), "bob@example.test").await;
    let receipts = Label {
        color: Some(Hue::Green),
        ..label(&ada, "Receipts", LabelOrigin::User)
    };
    let inbox = label(&ada, "Archive", LabelOrigin::Provider);
    let ((), topics) = committed!(store, w => {
        insert(&mut w, &receipts).await.unwrap();
        insert(&mut w, &inbox).await.unwrap();
        // The same name on another account is another label.
        insert(&mut w, &label(&id("bob"), "Receipts", LabelOrigin::User)).await.unwrap();
    });
    assert!(topics.areas.contains(Areas::LABELS));

    let mut read = store.read().await.unwrap();
    assert_eq!(
        get(&mut read, receipts.id).await.unwrap(),
        Some(receipts.clone())
    );
    assert_eq!(
        by_name(&mut read, &ada, "Receipts").await.unwrap(),
        Some(receipts.clone())
    );
    assert_eq!(
        by_name(&mut read, &ada, "receipts").await.unwrap(),
        None,
        "names are compared as written"
    );
    assert_eq!(list(&mut read, &ada).await.unwrap(), vec![inbox, receipts]);
    assert_eq!(get(&mut read, LabelId::generate()).await.unwrap(), None);
}

#[tokio::test]
async fn a_name_twice_on_one_account_is_a_conflict() {
    let (_dir, store, ada) = ada().await;
    committed!(store, w => insert(&mut w, &label(&ada, "Receipts", LabelOrigin::User)).await.unwrap());
    let mut write = store.write().await.unwrap();
    let again = insert(&mut write, &label(&ada, "Receipts", LabelOrigin::Provider)).await;
    assert!(
        matches!(again, Err(StoreError::Conflict { .. })),
        "{again:?}"
    );
    let named = create(&mut write, &ada, "Receipts").await;
    assert!(
        matches!(named, Err(StoreError::Conflict { .. })),
        "{named:?}"
    );
    let nowhere = insert(&mut write, &label(&id("nobody"), "x", LabelOrigin::User)).await;
    assert!(
        matches!(nowhere, Err(StoreError::Conflict { .. })),
        "{nowhere:?}"
    );
}

#[tokio::test]
async fn a_label_is_renamed_and_coloured_and_one_that_is_not_there_is_said() {
    let (_dir, store, ada) = ada().await;
    let (id_, topics) = committed!(store, w => create(&mut w, &ada, "Recipts").await.unwrap());
    assert!(topics.areas.contains(Areas::LABELS));
    let (_, topics) = committed!(store, w => {
        rename(&mut w, id_, "Receipts").await.unwrap();
        set_hue(&mut w, id_, Some(Hue::Purple)).await.unwrap();
    });
    assert!(topics.areas.contains(Areas::LABELS));
    let mut read = store.read().await.unwrap();
    let held = get(&mut read, id_).await.unwrap().unwrap();
    assert_eq!(
        (held.name.as_str(), held.color, held.origin),
        ("Receipts", Some(Hue::Purple), LabelOrigin::User)
    );
    drop(read);

    committed!(store, w => set_hue(&mut w, id_, None).await.unwrap());
    let mut write = store.write().await.unwrap();
    let ghost = LabelId::generate();
    assert!(matches!(
        rename(&mut write, ghost, "x").await,
        Err(StoreError::NotFound { what: "label" })
    ));
    assert!(matches!(
        set_hue(&mut write, ghost, None).await,
        Err(StoreError::NotFound { what: "label" })
    ));
}

#[tokio::test]
async fn a_label_whose_keyword_another_makes_is_refused_where_labels_are_kept_there() {
    let (_dir, store, ada) = ada().await;
    let mut observed = fixture::caps();
    observed.labels = ServerLabels::Keywords;
    observed.archive = ArchiveMeans::LocalOnly;
    committed!(store, w => {
        crate::account::put_caps(&mut w, &ada, &observed).await.unwrap();
        create(&mut w, &ada, "Project X").await.unwrap();
    });
    // Labels stay here until the person keeps them on the server: a near name is then fine.
    committed!(store, w => create(&mut w, &ada, "Project_X").await.unwrap());
    committed!(store, w => {
        remove_by_name(&mut w, &ada, "Project_X").await;
        crate::account::set_keep_labels(&mut w, &ada, true).await.unwrap();
    });
    let mut write = store.write().await.unwrap();
    let refused = create(&mut write, &ada, "project_x").await;
    assert!(
        matches!(refused, Err(StoreError::Conflict { .. })),
        "{refused:?}"
    );
    assert!(create(&mut write, &ada, "Project Y").await.is_ok());
}

async fn remove_by_name(write: &mut Write, account: &AccountId, name: &str) {
    let found = by_name(write, account, name).await.unwrap().unwrap();
    assert!(remove(write, found.id).await.unwrap());
}

#[tokio::test]
async fn removing_a_label_says_whether_there_was_one() {
    let (_dir, store, ada) = ada().await;
    let (made, _) = committed!(store, w => create(&mut w, &ada, "Receipts").await.unwrap());
    let (gone, topics) = committed!(store, w => remove(&mut w, made).await.unwrap());
    assert!(gone && topics.areas.contains(Areas::LABELS));
    let (gone, topics) = committed!(store, w => remove(&mut w, made).await.unwrap());
    assert!(!gone && topics.is_empty());
    let mut read = store.read().await.unwrap();
    assert!(list(&mut read, &ada).await.unwrap().is_empty());
}

#[test]
fn a_keyword_made_twice_is_the_same_keyword_however_it_is_spelled() {
    let held = [
        label(&id("ada"), "Project X", LabelOrigin::User),
        label(&id("ada"), "!!!", LabelOrigin::User),
    ];
    assert!(makes_a_keyword_already_made("Project_X", &held));
    assert!(makes_a_keyword_already_made("project x", &held));
    assert!(!makes_a_keyword_already_made("Project Y", &held));
    assert!(
        !makes_a_keyword_already_made("!!!", &held),
        "a name that makes no keyword makes none twice"
    );
}

#[tokio::test]
async fn the_messages_of_a_label_are_those_that_carry_it_and_go_with_the_label() {
    let (_dir, store, ada) = ada().await;
    let travel = fixture::label(&store, &ada, "Travel").await;
    let work = fixture::label(&store, &ada, "Work").await;
    let thread = mail_domain::ThreadId::generate();
    let mut first = fixture::record(&ada, thread, 1);
    first.labels = vec![travel];
    let mut second = fixture::record(&ada, thread, 2);
    second.labels = vec![travel, work];
    let third = fixture::record(&ada, thread, 3);
    fixture::put(&store, &[first.clone(), second.clone(), third]).await;

    let mut carrying = vec![first.id, second.id];
    carrying.sort_by_key(|id| *id.as_uuid());
    let mut read = store.read().await.unwrap();
    assert_eq!(messages(&mut read, travel).await.unwrap(), carrying);
    assert_eq!(messages(&mut read, work).await.unwrap(), [second.id]);
    assert!(
        messages(&mut read, LabelId::generate())
            .await
            .unwrap()
            .is_empty()
    );
    drop(read);

    committed!(store, w => remove(&mut w, travel).await.unwrap());
    let mut read = store.read().await.unwrap();
    assert!(messages(&mut read, travel).await.unwrap().is_empty());
    assert_eq!(messages(&mut read, work).await.unwrap(), [second.id]);
}

#[tokio::test]
async fn the_names_of_labels_are_those_of_the_account_asked() {
    let (_dir, store, ada) = ada().await;
    let bob = id("bob");
    fixture::add(&store, &bob, "bob@example.test").await;
    let travel = fixture::label(&store, &ada, "Travel").await;
    let theirs = fixture::label(&store, &bob, "Theirs").await;
    let mut read = store.read().await.unwrap();
    let named = names(&mut read, &ada, &[travel, theirs, LabelId::generate()])
        .await
        .unwrap();
    assert_eq!(named.len(), 1);
    assert_eq!(named[&travel], "Travel");
    assert!(names(&mut read, &ada, &[]).await.unwrap().is_empty());
}
