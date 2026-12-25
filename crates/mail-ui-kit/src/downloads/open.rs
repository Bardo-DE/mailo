//! A saved file, opened in the app the system gives its kind, or shown in its folder, by the
//! `opener` crate: `open` on macOS, the Windows shell, `xdg-open` elsewhere; to show a file, the
//! file manager is asked to select it. On the UI kit desktop a file opens in anyview, the
//! desktop's viewer, which shows nearly every kind an attachment comes in, and in the system's
//! app when anyview does not answer.
//!
//! A program or a script is never opened from here: opening one runs it, so it is shown in its
//! folder instead, and the person can open it from there knowing what it is.
//!
//! Both may block while the system takes the request, so the window calls them off the thread
//! that draws. What they answer on failure is a [`NotOpened`]: a sentence the window shows as it
//! is, or a library's words it says plainly ([`NotOpened::told`]).

use mail_ui_model::copy::errors::moved_or_deleted;
use std::path::Path;

/// Why a file was not opened or shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotOpened {
    /// A sentence for the person, shown as it is: the file was moved or deleted, or a program was
    /// shown in its folder instead.
    Said(String),
    /// A library's or the system's own words, for the log: the window says its own sentence.
    Failed(String),
}

impl NotOpened {
    /// What the window says: the sentence, or `said` with the library's words in the log.
    #[track_caller]
    pub fn told(self, said: &str) -> String {
        match self {
            NotOpened::Said(sentence) => sentence,
            NotOpened::Failed(why) => crate::remedy::plainly(said, why),
        }
    }
}

/// Open `path` in the app the system associates with its kind.
pub fn open(path: &Path) -> Result<(), NotOpened> {
    opened(path, reveal, launch)
}

/// [`open`], with what shows a file in its folder and what opens it handed in.
fn opened(
    path: &Path,
    reveal: impl FnOnce(&Path) -> Result<(), NotOpened>,
    launch: impl FnOnce(&Path) -> Result<(), NotOpened>,
) -> Result<(), NotOpened> {
    if !path.exists() {
        return Err(gone(path));
    }
    if let Some(name) = runs_when_opened(path) {
        reveal(path)?;
        return Err(NotOpened::Said(mail_ui_model::copy::toasts::shown_not_run(
            &name,
        )));
    }
    launch(path)
}

/// `path` opened in its app: anyview, else the system's.
fn launch(path: &Path) -> Result<(), NotOpened> {
    #[cfg(all(feature = "desktop", not(any(target_os = "macos", windows))))]
    if in_anyview(path).is_ok() {
        return Ok(());
    }
    opener::open(path).map_err(failed)
}

/// `path`'s name, when it names a program or a script, which [`open`] shows in its folder
/// rather than runs.
fn runs_when_opened(path: &Path) -> Option<String> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
    name.filter(|name| mail_core::client::attach::runs_when_opened(name))
}

/// Show `path` in the file manager, selected where the desktop can do that; its folder opened
/// where it cannot.
pub fn reveal(path: &Path) -> Result<(), NotOpened> {
    if !path.exists() {
        return Err(gone(path));
    }
    opener::reveal(path).map_err(failed)
}

fn gone(path: &Path) -> NotOpened {
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    NotOpened::Said(moved_or_deleted(&name))
}

/// What `opener` could not do, whole (its cause and what a command wrote with it), for the log.
fn failed(why: opener::OpenError) -> NotOpened {
    NotOpened::Failed(format!("{why:?}"))
}

/// anyview's `Open` on the session bus (`io.github.PoHsuanLai.Anyview1`, which starts anyview when it is not
/// running): an array of absolute paths to files that exist.
#[cfg(all(feature = "desktop", not(any(target_os = "macos", windows))))]
fn in_anyview(path: &Path) -> Result<(), String> {
    let full = path.canonicalize().map_err(|e| e.to_string())?;
    let full = full
        .to_str()
        .ok_or_else(|| format!("{} is not a path anyview can be given", full.display()))?;
    // Opening is done on a thread that may wait, which waits on the runtime it belongs to.
    tokio::runtime::Handle::current().block_on(async {
        let connection = zbus::Connection::session()
            .await
            .map_err(|e| e.to_string())?;
        connection
            .call_method(
                Some("io.github.PoHsuanLai.Anyview1"),
                "/io/github/PoHsuanLai/Anyview1",
                Some("io.github.PoHsuanLai.Anyview1"),
                "Open",
                &(vec![full],),
            )
            .await
            .map(|_| ())
            .map_err(|e| e.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::{NotOpened, opened};
    use mail_ui_model::copy::errors::FILE_NOT_OPENED;
    use std::path::Path;

    fn never(_: &Path) -> Result<(), NotOpened> {
        panic!("nothing is launched for this file")
    }

    /// The sentences `open` writes for the person reach the toast as they are; only a library's
    /// words become the window's own sentence.
    #[test]
    fn what_open_says_for_the_person_reaches_the_toast_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("plans.pdf");
        let said = opened(&missing, never, never)
            .unwrap_err()
            .told(FILE_NOT_OPENED);
        assert_eq!(said, "plans.pdf was moved or deleted.");

        let program = dir.path().join("setup.exe");
        std::fs::write(&program, b"MZ").unwrap();
        let said = opened(&program, |_| Ok(()), never)
            .unwrap_err()
            .told(FILE_NOT_OPENED);
        assert_eq!(
            said,
            mail_ui_model::copy::toasts::shown_not_run("setup.exe")
        );
        assert!(said.contains("shown in its folder"), "{said}");

        let file = dir.path().join("notes.txt");
        std::fs::write(&file, b"hi").unwrap();
        let broke = |_: &Path| {
            Err(NotOpened::Failed(
                "No such file or directory (os error 2)".into(),
            ))
        };
        let said = opened(&file, never, broke)
            .unwrap_err()
            .told(FILE_NOT_OPENED);
        assert_eq!(said, FILE_NOT_OPENED);
    }
}
