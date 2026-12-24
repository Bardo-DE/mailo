//! A Profile is removed only when nothing of it would be left behind or lost by surprise, and then
//! its own folder goes and nothing else.

use super::{LocalMail, Stage, leaving, remove};
use crate::account::{Credentials, add_with_password};
use crate::error::CoreError;
use crate::profile::{ProfileError, Registry, enter, in_use_lock};
use crate::support_tests::{now, pop3};
use email_crypto::openpgp::Fingerprint;
use mail_auth::{ClientRegistry, Vault};
use mail_domain::{KeySource, KeyTrust, PgpKey, SecretHeld};
use mail_logic::password::Password;
use mail_logic::profile::{Profile, ProfileId, Roots};
use mail_store::Store;
use tempfile::TempDir;

/// A data directory with the default Profile's mail and a second Profile, "Work", never run over.
struct Scratch {
    _dir: TempDir,
    roots: Roots,
    work: Profile,
}

fn scratch() -> Scratch {
    let dir = tempfile::tempdir().unwrap();
    let roots = Roots {
        data: dir.path().join("data"),
        config: dir.path().join("config"),
        state: dir.path().join("state"),
    };
    std::fs::create_dir_all(roots.data.join("blobs")).unwrap();
    std::fs::write(roots.data.join("mail.db"), "the default's").unwrap();
    let work = Registry::add(&roots.data, "Work").unwrap();
    Scratch {
        _dir: dir,
        roots,
        work,
    }
}

impl Scratch {
    /// "Work"'s store, made as a first run over it makes it.
    async fn run_over_work(&self) -> Store {
        std::fs::create_dir_all(self.work.blobs(&self.roots)).unwrap();
        Store::open(&self.work.db(&self.roots)).await.unwrap()
    }

    fn registry(&self) -> Registry {
        Registry::load(&self.roots.data).unwrap()
    }

    async fn refusal(&self, id: &ProfileId) -> ProfileError {
        match leaving(&self.roots, id, &ProfileId::default()).await {
            Err(CoreError::Profile(why)) => why,
            other => panic!("not refused: {other:?}"),
        }
    }

    async fn remove_work(&self) -> Result<super::Leaving, CoreError> {
        remove(
            &self.roots,
            self.work.id(),
            &ProfileId::default(),
            &Vault::in_memory(),
        )
        .await
    }
}

/// An account on a server, "ada@example.edu", signed in with a password.
async fn add_server_account(store: &Store) {
    let password = Password::new("secret".to_owned());
    add_with_password(
        store,
        "ada@example.edu",
        Some(&pop3(None)),
        false,
        false,
        now(),
        Credentials {
            password: Some(&password),
            saved: &ClientRegistry::default(),
            secrets: &Vault::in_memory(),
            environment: &crate::Environment::default(),
            on_url: &|url| panic!("a password account asked for a browser: {url}"),
            signed: None,
        },
    )
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_added_profile_is_run_over_by_its_name() {
    let s = scratch();
    let (profile, in_use) = enter(&s.roots.data, "work").unwrap();
    assert_eq!(profile, s.work);
    assert!(in_use.is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_default_and_the_current_profile_are_refused() {
    let s = scratch();
    let id = s.work.id();
    assert!(matches!(
        s.refusal(&ProfileId::default()).await,
        ProfileError::DefaultStays
    ));
    assert!(matches!(
        leaving(&s.roots, id, id).await,
        Err(CoreError::Profile(ProfileError::Current(_)))
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_profile_a_run_is_over_is_refused_until_the_run_ends() {
    let s = scratch();
    let (_, first) = enter(&s.roots.data, "Work").unwrap();
    let (_, second) = enter(&s.roots.data, "Work").unwrap();
    drop(first);
    assert!(matches!(
        s.refusal(s.work.id()).await,
        ProfileError::InUse(_)
    ));
    assert!(matches!(
        s.remove_work().await,
        Err(CoreError::Profile(ProfileError::InUse(_)))
    ));
    assert!(!s.registry().is_removing(s.work.id()));

    drop(second);

    s.remove_work().await.unwrap();
    assert_eq!(s.registry().get(s.work.id()), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_is_refused_while_a_removal_holds_the_profile() {
    let s = scratch();
    let held = crate::lock::exclude(&in_use_lock(&s.roots.data, s.work.id())).unwrap();
    assert!(matches!(
        enter(&s.roots.data, "Work"),
        Err(CoreError::Profile(ProfileError::Claimed(_)))
    ));
    drop(held);
    enter(&s.roots.data, "Work").unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_profile_with_an_account_on_a_server_is_refused() {
    let s = scratch();
    let store = s.run_over_work().await;
    add_server_account(&store).await;
    store.close().await;

    let why = s.remove_work().await.unwrap_err();

    assert!(
        matches!(
            &why,
            CoreError::Profile(ProfileError::HasAccounts { addresses, .. })
                if addresses == &["ada@example.edu"]
        ),
        "{why:?}"
    );
    assert!(s.work.db(&s.roots).exists());
    assert!(!s.registry().is_removing(s.work.id()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_profile_with_a_private_key_in_the_keyring_is_refused() {
    let s = scratch();
    let store = s.run_over_work().await;
    let mut write = store.write().await.unwrap();
    mail_store::key::pgp::put(
        &mut write,
        PgpKey {
            fingerprint: Fingerprint::V4([7; 20]),
            key_ids: Vec::new(),
            user_ids: Vec::new(),
            emails: vec!["ada@example.edu".to_owned()],
            key: vec![0x98],
            source: KeySource::Generated,
            first_seen: now(),
            last_seen: now(),
            trust: KeyTrust::Verified,
            secret: SecretHeld::Held,
            created: Some(now()),
            expires: None,
        },
    )
    .await
    .unwrap();
    write.commit().await.unwrap();
    store.close().await;

    let why = s.remove_work().await.unwrap_err();

    assert!(
        matches!(
            &why,
            CoreError::Profile(ProfileError::HasPrivateKeys { openpgp, .. }) if openpgp.len() == 1
        ),
        "{why:?}"
    );
    assert!(s.work.db(&s.roots).exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn removal_deletes_that_folder_alone_and_forgets_the_profile() {
    let s = scratch();
    let other = Registry::add(&s.roots.data, "Play").unwrap();
    std::fs::create_dir_all(other.data_dir(&s.roots)).unwrap();
    let store = s.run_over_work().await;
    crate::account::local(&store, now()).await.unwrap();
    store.close().await;

    let gone = s.remove_work().await.unwrap();

    // Local folders do not hold it back, and are told of.
    assert!(
        matches!(gone.local.as_slice(), [LocalMail { messages: 0, .. }]),
        "{:?}",
        gone.local
    );
    assert!(!s.work.data_dir(&s.roots).exists());
    assert!(other.data_dir(&s.roots).exists());
    assert!(s.roots.data.join("mail.db").exists());
    assert!(s.roots.data.join("blobs").exists());
    let after = Registry::load(&s.roots.data).unwrap();
    assert_eq!(after.get(s.work.id()), None);
    assert_eq!(after.get(other.id()), Some(&other));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removal_stopped_half_way_is_not_run_over_and_is_finished_by_removing_again() {
    let s = scratch();
    // Half gone: a database that no longer opens.
    std::fs::create_dir_all(s.work.data_dir(&s.roots)).unwrap();
    std::fs::write(s.work.db(&s.roots), "half a database").unwrap();
    Registry::begin_remove(&s.roots.data, s.work.id()).unwrap();
    assert!(matches!(
        enter(&s.roots.data, "Work"),
        Err(CoreError::Profile(ProfileError::BeingRemoved { .. }))
    ));

    let gone = s.remove_work().await.unwrap();

    assert_eq!(gone.stage, Stage::Begun);
    assert!(!s.work.data_dir(&s.roots).exists());
    let after = s.registry();
    assert_eq!(after.get(s.work.id()), None);
    assert!(!after.is_removing(s.work.id()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removal_begun_is_still_refused_while_the_database_names_an_account() {
    let s = scratch();
    let store = s.run_over_work().await;
    add_server_account(&store).await;
    store.close().await;
    Registry::begin_remove(&s.roots.data, s.work.id()).unwrap();

    let why = s.remove_work().await.unwrap_err();

    assert!(
        matches!(why, CoreError::Profile(ProfileError::HasAccounts { .. })),
        "{why:?}"
    );
    assert!(s.work.db(&s.roots).exists());
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_symlink_where_the_folder_should_be_is_not_followed() {
    let s = scratch();
    let elsewhere = s.roots.data.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::fs::write(elsewhere.join("kept"), "kept").unwrap();
    std::fs::create_dir_all(s.roots.data.join("profiles")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, s.work.data_dir(&s.roots)).unwrap();

    let why = s.remove_work().await.unwrap_err();

    assert!(
        matches!(why, CoreError::Profile(ProfileError::NotAFolder(_))),
        "{why:?}"
    );
    assert!(elsewhere.join("kept").exists());
    assert!(s.work.data_dir(&s.roots).is_symlink());
    assert!(!s.registry().is_removing(s.work.id()));
}
