//! Why mailo could not start, in the words the window or the system's dialog says when it was
//! opened with no terminal to read. The command line says its own on stderr (`main.rs`).

use mail_core::profile::{self, ProfileError};
use mail_core::{CoreError, StoreError};
use mail_ui::ui::Stopped;
use mail_ui_model::copy::{errors, titles};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// What kept mailo from starting, by what the person can do about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// A newer mailo wrote what is here.
    Newer,
    /// No room left to write.
    Full,
    /// The file at this path is corrupt.
    Damaged(PathBuf),
    /// No directory to keep anything in.
    NoFolder,
    /// A file or folder that cannot be used for another reason.
    Unusable { path: PathBuf, why: String },
    /// The window could not be opened.
    NoWindow(String),
}

/// Why the database at `db` could not be opened.
pub fn of_store(error: &StoreError, db: &Path) -> Failure {
    match error {
        StoreError::TooNew { .. } => Failure::Newer,
        StoreError::Full => Failure::Full,
        StoreError::Damaged(_) => Failure::Damaged(db.to_owned()),
        StoreError::Io(why) if no_room(why.kind()) => Failure::Full,
        other => Failure::Unusable {
            path: db.to_owned(),
            why: other.to_string(),
        },
    }
}

/// Why the Profiles kept in `data_root` could not be read.
pub fn of_profiles(error: &CoreError, data_root: &Path) -> Failure {
    let registry = data_root.join(profile::FILE_NAME);
    match error {
        CoreError::Profile(ProfileError::TooNew { .. }) => Failure::Newer,
        CoreError::Json(_) => Failure::Damaged(registry),
        CoreError::Io { source, .. } if no_room(source.kind()) => Failure::Full,
        other => Failure::Unusable {
            path: registry,
            why: other.to_string(),
        },
    }
}

/// Why the folder at `path` could not be made.
pub fn of_folder(error: &std::io::Error, path: &Path) -> Failure {
    if no_room(error.kind()) {
        return Failure::Full;
    }
    Failure::Unusable {
        path: path.to_owned(),
        why: error.to_string(),
    }
}

fn no_room(kind: ErrorKind) -> bool {
    matches!(kind, ErrorKind::StorageFull | ErrorKind::QuotaExceeded)
}

/// What is said of `failure`: what is wrong and what to do, then the file or the reason where
/// there is one.
pub fn words(failure: &Failure) -> Stopped {
    let (message, detail) = match failure {
        Failure::Newer => (errors::STARTUP_NEWER, None),
        Failure::Full => (errors::STARTUP_FULL, None),
        Failure::Damaged(path) => (errors::STARTUP_DAMAGED, Some(path.display().to_string())),
        Failure::NoFolder => (errors::STARTUP_NO_FOLDER, None),
        Failure::Unusable { path, why } => (
            errors::STARTUP_UNUSABLE,
            Some(format!("{}\n{why}", path.display())),
        ),
        Failure::NoWindow(why) => (errors::STARTUP_NO_WINDOW, Some(why.clone())),
    };
    Stopped {
        title: titles::CANNOT_OPEN,
        message,
        detail,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn each_failure_is_told_apart() {
        let db = Path::new("/data/mail.db");
        let full = || std::io::Error::from(ErrorKind::StorageFull);
        let cases = [
            (
                "newer database",
                of_store(
                    &StoreError::TooNew {
                        found: 99,
                        latest: 14,
                    },
                    db,
                ),
                Failure::Newer,
            ),
            (
                "full database",
                of_store(&StoreError::Full, db),
                Failure::Full,
            ),
            (
                "full disk under the database",
                of_store(&StoreError::Io(Arc::new(full())), db),
                Failure::Full,
            ),
            (
                "damaged database",
                of_store(&StoreError::Damaged("not a database".to_owned()), db),
                Failure::Damaged(db.to_owned()),
            ),
            ("full folder", of_folder(&full(), db), Failure::Full),
        ];
        for (name, got, want) in cases {
            assert_eq!(got, want, "{name}");
        }
    }

    #[test]
    fn a_profile_list_that_cannot_be_read_is_told_apart() {
        let folder = tempfile::tempdir().expect("a scratch folder");
        let registry = folder.path().join(profile::FILE_NAME);
        let cases = [
            (r#"{"version":999}"#, Failure::Newer),
            ("{", Failure::Damaged(registry.clone())),
        ];
        for (written, want) in cases {
            std::fs::write(&registry, written).expect("the registry");
            let error = profile::enter(folder.path(), "default").expect_err(written);
            assert_eq!(of_profiles(&error, folder.path()), want, "{written}");
        }
    }

    #[test]
    fn the_words_name_the_file_only_where_it_helps() {
        let damaged = words(&Failure::Damaged(PathBuf::from("/data/mail.db")));
        assert_eq!(damaged.message, errors::STARTUP_DAMAGED);
        assert_eq!(damaged.detail.as_deref(), Some("/data/mail.db"));
        for (failure, message) in [
            (Failure::Newer, errors::STARTUP_NEWER),
            (Failure::Full, errors::STARTUP_FULL),
        ] {
            let said = words(&failure);
            assert_eq!((said.message, said.detail), (message, None), "{failure:?}");
        }
    }
}
