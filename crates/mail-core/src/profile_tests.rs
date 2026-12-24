//! The registry reads no file into one default Profile and writes nothing, keeps what it is told,
//! by edits that run at once too, and never lets an id that is not one onto disk.

use super::*;
use crate::profile::ProfileError;
use mail_logic::profile::Home;
use std::collections::BTreeSet;

fn listing(dir: &Path) -> Vec<PathBuf> {
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    names.sort();
    names
}

#[test]
fn a_missing_registry_is_one_default_profile_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let before = listing(dir.path());

    let registry = Registry::load(dir.path()).unwrap();

    let [only] = registry.profiles() else {
        panic!("{:?}", registry.profiles());
    };
    assert!(only.id().is_default());
    assert_eq!(only.home(), Home::Legacy);
    assert_eq!(only.name(), None);
    assert!(registry.file.removing.is_empty());
    assert_eq!(listing(dir.path()), before);
}

#[test]
fn added_and_renamed_profiles_are_kept_with_fresh_valid_ids() {
    let dir = tempfile::tempdir().unwrap();
    let work = Registry::add(dir.path(), "Work").unwrap();
    let ids: BTreeSet<_> = (0..40)
        .map(|n| {
            Registry::add(dir.path(), &format!("Side {n}"))
                .unwrap()
                .id()
                .clone()
        })
        .chain([work.id().clone()])
        .collect();
    assert_eq!(ids.len(), 41, "every id is new");
    for id in &ids {
        assert!(!id.is_default());
        assert_eq!(id.as_str().parse::<ProfileId>().as_ref(), Ok(id));
    }
    Registry::rename(dir.path(), work.id(), "Office").unwrap();
    Registry::rename(dir.path(), &ProfileId::default(), "Home").unwrap();

    let again = Registry::load(dir.path()).unwrap();
    assert_eq!(again.profiles().len(), 42);
    assert_eq!(again.get(work.id()).unwrap().name(), Some("Office"));
    assert_eq!(again.profiles()[0].name(), Some("Home"));
}

#[test]
fn edits_made_at_once_all_survive() {
    let dir = tempfile::tempdir().unwrap();
    std::thread::scope(|scope| {
        for n in 0..8 {
            let dir = dir.path();
            scope.spawn(move || Registry::add(dir, &format!("Side {n}")).unwrap());
        }
    });
    let after = Registry::load(dir.path()).unwrap();
    assert_eq!(after.profiles().len(), 9, "{:?}", after.profiles());
}

#[test]
fn a_profile_is_found_by_its_id_or_its_name_in_any_case() {
    let dir = tempfile::tempdir().unwrap();
    let work = Registry::add(dir.path(), "Work").unwrap();
    let registry = Registry::load(dir.path()).unwrap();

    assert_eq!(registry.resolve(work.id().as_str()).unwrap(), &work);
    assert_eq!(
        registry
            .resolve(&work.id().as_str().to_uppercase())
            .unwrap(),
        &work
    );
    assert_eq!(registry.resolve("wORK").unwrap(), &work);
    assert!(registry.resolve("Default").unwrap().id().is_default());
    assert!(matches!(
        registry.resolve("Play"),
        Err(CoreError::Profile(ProfileError::Unknown(_)))
    ));

    // A name a lookup could not tell from an id, or from another Profile's, is refused.
    for name in ["", "  ", "default", "DEADBEEF"] {
        assert!(
            matches!(
                Registry::add(dir.path(), name),
                Err(CoreError::Profile(ProfileError::NameUnusable(_)))
            ),
            "{name:?}"
        );
    }
    assert!(matches!(
        Registry::add(dir.path(), " work "),
        Err(CoreError::Profile(ProfileError::NameTaken(_)))
    ));
    Registry::rename(dir.path(), work.id(), "WORK").unwrap();
}

#[test]
fn an_id_that_is_not_one_is_refused_when_read() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("profiles.json"),
        r#"{"version":1,"profiles":[{"id":"../elsewhere","name":"Work"}]}"#,
    )
    .unwrap();
    assert!(Registry::load(dir.path()).is_err());
}
