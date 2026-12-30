use mail_domain::{
    AccountId, Holds, Label, LabelId, LabelOrigin, MailboxRole, SpecialUse, Subscription,
};

use crate::transaction::sealed::Sealed;

use super::*;
use crate::fixture::{self, committed, folder as folder_of, id, open};
use crate::{Areas, Store};

fn listed(
    account: &AccountId,
    path: &str,
    special: Option<SpecialUse>,
    role: Option<MailboxRole>,
) -> Listed {
    Listed {
        folder: folder_of(account, path, special),
        role,
    }
}

async fn ada() -> (tempfile::TempDir, Store, AccountId) {
    let (dir, store) = open().await;
    let ada = id("ada");
    fixture::add(&store, &ada, "ada@example.test").await;
    (dir, store, ada)
}

async fn paths(store: &Store, account: &AccountId) -> Vec<String> {
    let mut read = store.read().await.unwrap();
    list(&mut read, account)
        .await
        .unwrap()
        .into_iter()
        .map(|f| f.folder.path)
        .collect()
}

#[tokio::test]
async fn a_listing_is_stored_and_read_back_in_path_order_with_its_roles() {
    let (_dir, store, ada) = ada().await;
    let mut shared = folder_of(&ada, "Shared", None);
    shared.delimiter = None;
    shared.subscription = Subscription::Unsubscribed;
    shared.holds = Holds::FoldersOnly;
    let (_, topics) = committed!(store, w => replace_listing(&mut w, &ada, &[
        listed(&ada, "Sent", Some(SpecialUse::Sent), Some(MailboxRole::Sent)),
        listed(&ada, "INBOX", Some(SpecialUse::Inbox), Some(MailboxRole::Inbox)),
        Listed { folder: shared.clone(), role: None },
        listed(&ada, "[Gmail]/All Mail", Some(SpecialUse::All), None),
    ]).await.unwrap());
    assert!(topics.areas.contains(Areas::FOLDERS));
    assert!(!topics.areas.contains(Areas::LABELS));

    let mut read = store.read().await.unwrap();
    let all = list(&mut read, &ada).await.unwrap();
    assert_eq!(
        all.iter()
            .map(|f| f.folder.path.as_str())
            .collect::<Vec<_>>(),
        vec!["INBOX", "Sent", "Shared", "[Gmail]/All Mail"]
    );
    assert_eq!(all[0].role, Some(MailboxRole::Inbox));
    assert_eq!(
        all[0].folder,
        folder_of(&ada, "INBOX", Some(SpecialUse::Inbox))
    );
    assert_eq!(all[2].folder, shared);
    assert_eq!(
        (all[2].role, all[2].picked, all[2].listed),
        (None, false, true)
    );
    assert_eq!(all[3].folder.special, Some(SpecialUse::All));
    assert_eq!(
        roles(&mut read, &ada)
            .await
            .unwrap()
            .path(MailboxRole::Sent),
        Some("Sent")
    );
    assert_eq!(
        id_of(&mut read, &ada, "INBOX").await.unwrap(),
        Some(all[0].id)
    );
    assert_eq!(get(&mut read, &ada, "nope").await.unwrap(), None);
}

#[tokio::test]
async fn a_role_is_one_folders_per_account_in_the_schema_and_in_a_listing() {
    let (_dir, store, ada) = ada().await;
    fixture::add(&store, &id("bob"), "bob@example.test").await;
    // Two folders given one role: the first has it, and nothing is refused.
    committed!(store, w => replace_listing(&mut w, &ada, &[
        listed(&ada, "Spam", Some(SpecialUse::Junk), Some(MailboxRole::Spam)),
        listed(&ada, "Junk", Some(SpecialUse::Junk), Some(MailboxRole::Spam)),
    ]).await.unwrap());
    // Another account may have the same role.
    committed!(store, w => replace_listing(&mut w, &id("bob"), &[
        listed(&id("bob"), "Spam", None, Some(MailboxRole::Spam)),
    ]).await.unwrap());
    let mut read = store.read().await.unwrap();
    assert_eq!(
        roles(&mut read, &ada).await.unwrap().0,
        vec![("Spam".to_owned(), MailboxRole::Spam)]
    );
    assert_eq!(
        roles(&mut read, &id("bob")).await.unwrap().0,
        vec![("Spam".to_owned(), MailboxRole::Spam)]
    );
    drop(read);

    // The schema itself refuses a second holder.
    let mut write = store.write().await.unwrap();
    let refused =
        sqlx::query("UPDATE folder SET role = 'spam' WHERE account = 'ada' AND path = 'Junk'")
            .execute(write.connection())
            .await
            .map_err(StoreError::from);
    assert!(
        matches!(refused, Err(StoreError::Conflict { .. })),
        "{refused:?}"
    );
}

#[tokio::test]
async fn a_picked_role_survives_every_listing_and_taking_it_back_restores_the_servers() {
    let (_dir, store, ada) = ada().await;
    let listing = [
        listed(
            &ada,
            "INBOX",
            Some(SpecialUse::Inbox),
            Some(MailboxRole::Inbox),
        ),
        listed(
            &ada,
            "Archive",
            Some(SpecialUse::Archive),
            Some(MailboxRole::Archive),
        ),
        listed(&ada, "Old", None, None),
    ];
    committed!(store, w => replace_listing(&mut w, &ada, &listing).await.unwrap());

    let ((), topics) = committed!(store, w => pick_role(&mut w, &ada, MailboxRole::Archive, Some("Old")).await.unwrap());
    assert!(topics.areas.contains(Areas::FOLDERS));
    committed!(store, w => replace_listing(&mut w, &ada, &listing).await.unwrap());
    let mut read = store.read().await.unwrap();
    let roles_now = roles(&mut read, &ada).await.unwrap();
    assert_eq!(roles_now.path(MailboxRole::Archive), Some("Old"));
    assert_eq!(
        roles_now.role("Archive"),
        None,
        "the server's folder gave it up"
    );
    assert!(get(&mut read, &ada, "Old").await.unwrap().unwrap().picked);
    drop(read);

    committed!(store, w => pick_role(&mut w, &ada, MailboxRole::Archive, None).await.unwrap());
    let mut read = store.read().await.unwrap();
    let roles_now = roles(&mut read, &ada).await.unwrap();
    assert_eq!(
        roles_now.path(MailboxRole::Archive),
        Some("Archive"),
        "plays what the server called archive"
    );
    assert!(!get(&mut read, &ada, "Old").await.unwrap().unwrap().picked);
}

#[tokio::test]
async fn a_picked_folder_the_server_does_not_list_is_kept_unlisted_and_an_unpicked_one_goes() {
    let (_dir, store, ada) = ada().await;
    committed!(store, w => replace_listing(&mut w, &ada, &[
        listed(&ada, "INBOX", Some(SpecialUse::Inbox), Some(MailboxRole::Inbox)),
        listed(&ada, "Gone", None, None),
    ]).await.unwrap());
    // A pick of a path nothing lists yet.
    committed!(store, w => pick_role(&mut w, &ada, MailboxRole::Sent, Some("Mine")).await.unwrap());
    let mut read = store.read().await.unwrap();
    let mine = get(&mut read, &ada, "Mine").await.unwrap().unwrap();
    assert_eq!(
        (mine.role, mine.picked, mine.listed),
        (Some(MailboxRole::Sent), true, false)
    );
    assert_eq!(
        paths_of(list(&mut read, &ada).await.unwrap()),
        vec!["Gone", "INBOX"],
        "unlisted is not listed"
    );
    drop(read);

    committed!(store, w => replace_listing(&mut w, &ada, &[
        listed(&ada, "INBOX", Some(SpecialUse::Inbox), Some(MailboxRole::Inbox)),
    ]).await.unwrap());
    let mut read = store.read().await.unwrap();
    assert_eq!(get(&mut read, &ada, "Gone").await.unwrap(), None);
    assert!(get(&mut read, &ada, "Mine").await.unwrap().is_some());
    drop(read);

    let mut write = store.write().await.unwrap();
    assert!(matches!(
        pick_role(&mut write, &id("nobody"), MailboxRole::Sent, Some("x")).await,
        Err(StoreError::NotFound { what: "account" })
    ));
}

#[tokio::test]
async fn a_picked_folder_that_is_gone_leaves_its_role_to_the_servers_until_it_is_back() {
    let (_dir, store, ada) = ada().await;
    let servers = listed(
        &ada,
        "Sent",
        Some(SpecialUse::Sent),
        Some(MailboxRole::Sent),
    );
    let mine = listed(&ada, "Mine", None, None);
    let both = [servers.clone(), mine.clone()];
    committed!(store, w => replace_listing(&mut w, &ada, &both).await.unwrap());
    committed!(store, w => pick_role(&mut w, &ada, MailboxRole::Sent, Some("Mine")).await.unwrap());

    let sent = async || {
        let mut read = store.read().await.unwrap();
        let roles = roles(&mut read, &ada).await.unwrap();
        roles.path(MailboxRole::Sent).map(str::to_owned)
    };
    committed!(store, w => replace_listing(&mut w, &ada, std::slice::from_ref(&servers)).await.unwrap());
    assert_eq!(sent().await.as_deref(), Some("Sent"));
    let mut read = store.read().await.unwrap();
    assert_eq!(
        picks(&mut read, &ada).await.unwrap(),
        [(MailboxRole::Sent, "Mine".to_owned())],
        "the pick is kept"
    );
    assert_eq!(
        picked_path(&mut read, &ada, MailboxRole::Sent)
            .await
            .unwrap(),
        None
    );
    drop(read);

    committed!(store, w => replace_listing(&mut w, &ada, &both).await.unwrap());
    assert_eq!(sent().await.as_deref(), Some("Mine"));

    // Made again outside a listing: the pick takes its role back, one folder to a role.
    committed!(store, w => replace_listing(&mut w, &ada, std::slice::from_ref(&servers)).await.unwrap());
    committed!(store, w => put(&mut w, &ada, &mine.folder).await.unwrap());
    assert_eq!(sent().await.as_deref(), Some("Mine"));

    // With no folder of the server's own, the role is nobody's.
    committed!(store, w => replace_listing(&mut w, &ada, &[]).await.unwrap());
    assert_eq!(sent().await, None);
}

fn paths_of(all: Vec<StoredFolder>) -> Vec<String> {
    all.into_iter().map(|f| f.folder.path).collect()
}

#[tokio::test]
async fn a_rename_moves_the_folder_and_what_is_beneath_it_and_not_a_name_that_only_starts_alike() {
    let (_dir, store, ada) = ada().await;
    committed!(store, w => replace_listing(&mut w, &ada, &[
        listed(&ada, "Work", None, Some(MailboxRole::Archive)),
        listed(&ada, "Work/2026", None, None),
        listed(&ada, "Workshop", None, None),
        listed(&ada, "Home", None, None),
    ]).await.unwrap());
    let before = {
        let mut read = store.read().await.unwrap();
        id_of(&mut read, &ada, "Work").await.unwrap()
    };
    let ((), topics) =
        committed!(store, w => rename(&mut w, &ada, "Work", "Jobs", Some('/')).await.unwrap());
    assert!(topics.areas.contains(Areas::FOLDERS));
    assert!(
        !topics.areas.contains(Areas::LABELS),
        "no label carried a name"
    );

    let mut read = store.read().await.unwrap();
    assert_eq!(
        paths_of(list(&mut read, &ada).await.unwrap()),
        vec!["Home", "Jobs", "Jobs/2026", "Workshop"]
    );
    assert_eq!(
        id_of(&mut read, &ada, "Jobs").await.unwrap(),
        before,
        "the row, and what names it, stays"
    );
    assert_eq!(
        roles(&mut read, &ada)
            .await
            .unwrap()
            .path(MailboxRole::Archive),
        Some("Jobs")
    );
    drop(read);

    let mut write = store.write().await.unwrap();
    assert!(matches!(
        rename(&mut write, &ada, "Nope", "x", None).await,
        Err(StoreError::NotFound { what: "folder" })
    ));
    let clash = rename(&mut write, &ada, "Home", "Workshop", None).await;
    assert!(
        matches!(clash, Err(StoreError::Conflict { .. })),
        "{clash:?}"
    );
}

#[tokio::test]
async fn a_rename_renames_the_servers_labels_and_not_the_users() {
    let (_dir, store, ada) = ada().await;
    committed!(store, w => replace_listing(&mut w, &ada, &[listed(&ada, "Work", None, None)]).await.unwrap());
    let provider = Label {
        id: LabelId::generate(),
        account: ada.clone(),
        name: "Work".to_owned(),
        color: None,
        origin: LabelOrigin::Provider,
    };
    let user = Label {
        id: LabelId::generate(),
        account: ada.clone(),
        name: "Work/ideas".to_owned(),
        color: None,
        origin: LabelOrigin::User,
    };
    committed!(store, w => {
        crate::label::insert(&mut w, &provider).await.unwrap();
        crate::label::insert(&mut w, &user).await.unwrap();
    });
    let ((), topics) =
        committed!(store, w => rename(&mut w, &ada, "Work", "Jobs", Some('/')).await.unwrap());
    assert!(topics.areas.contains(Areas::FOLDERS | Areas::LABELS));
    let mut read = store.read().await.unwrap();
    let names: Vec<_> = crate::label::list(&mut read, &ada)
        .await
        .unwrap()
        .into_iter()
        .map(|l| l.name)
        .collect();
    assert_eq!(names, vec!["Jobs", "Work/ideas"]);
}

/// A label the server mirrors a folder as goes with the folder, unless mail still has it; the
/// person's own label of a name no folder has stays.
#[tokio::test]
async fn a_folder_that_goes_takes_the_label_it_was_mirrored_as() {
    let (_dir, store, ada) = ada().await;
    let label = |name: &str, origin| Label {
        id: LabelId::generate(),
        account: ada.clone(),
        name: name.to_owned(),
        color: None,
        origin,
    };
    let folders = ["Work", "Trips"].map(|path| listed(&ada, path, None, None));
    committed!(store, w => {
        replace_listing(&mut w, &ada, &folders).await.unwrap();
        for each in [
            label("Work", LabelOrigin::Provider),
            label("Trips", LabelOrigin::Provider),
            label("Mine", LabelOrigin::User),
        ] {
            crate::label::insert(&mut w, &each).await.unwrap();
        }
    });
    let ((), topics) =
        committed!(store, w => replace_listing(&mut w, &ada, &folders[..1]).await.unwrap());
    assert!(topics.areas.contains(Areas::LABELS));
    let mut read = store.read().await.unwrap();
    let left = crate::label::list(&mut read, &ada).await.unwrap();
    let left: Vec<_> = left.into_iter().map(|label| label.name).collect();
    assert_eq!(left, ["Mine", "Work"]);
}

#[tokio::test]
async fn put_keeps_the_role_and_remove_says_whether_there_was_a_folder() {
    let (_dir, store, ada) = ada().await;
    committed!(store, w => replace_listing(&mut w, &ada, &[
        listed(&ada, "INBOX", Some(SpecialUse::Inbox), Some(MailboxRole::Inbox)),
    ]).await.unwrap());
    let mut unsubscribed = folder_of(&ada, "INBOX", Some(SpecialUse::Inbox));
    unsubscribed.subscription = Subscription::Unsubscribed;
    let ((), topics) = committed!(store, w => put(&mut w, &ada, &unsubscribed).await.unwrap());
    assert!(topics.areas.contains(Areas::FOLDERS));
    let mut read = store.read().await.unwrap();
    let stored = get(&mut read, &ada, "INBOX").await.unwrap().unwrap();
    assert_eq!(
        (stored.folder, stored.role),
        (unsubscribed, Some(MailboxRole::Inbox))
    );
    drop(read);

    let (gone, topics) = committed!(store, w => remove(&mut w, &ada, "INBOX").await.unwrap());
    assert!(gone && topics.areas.contains(Areas::FOLDERS));
    let (gone, topics) = committed!(store, w => remove(&mut w, &ada, "INBOX").await.unwrap());
    assert!(!gone && topics.is_empty());
    assert!(paths(&store, &ada).await.is_empty());
}
