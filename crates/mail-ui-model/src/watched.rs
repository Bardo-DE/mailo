//! A file followed as it changes.
//!
//! The directory is watched, not the file: an editor and an atomic write both put a new file in
//! the old one's place. A burst of events is let settle, and then the file is read once, whole, on
//! the watcher's own thread.

use notify_debouncer_mini::notify::{self, RecommendedWatcher, RecursiveMode};
use notify_debouncer_mini::{DebounceEventResult, Debouncer, new_debouncer};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};
use tokio::sync::watch;

/// How long a burst of events is let settle.
const SETTLE: Duration = Duration::from_millis(30);

/// A file being followed, until this is dropped.
pub struct Watched<T> {
    changes: watch::Receiver<T>,
    _watcher: Debouncer<RecommendedWatcher>,
}

impl<T: std::fmt::Debug> std::fmt::Debug for Watched<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Watched")
            .field(&*self.changes.borrow())
            .finish()
    }
}

impl<T: Clone> Watched<T> {
    /// What the file last held.
    pub fn current(&self) -> T {
        self.changes.borrow().clone()
    }

    /// Wait for what the file holds next.
    pub async fn changed(&mut self) -> Option<T> {
        // An error is a watcher that ended, and with it the changes.
        self.changes.changed().await.ok()?;
        Some(self.changes.borrow_and_update().clone())
    }
}

/// Follow the file at `path`, whose directory is made when it is missing. `read` says what it
/// holds, and `None` when that cannot be said, which leaves what was held before, `first` at the
/// start.
///
/// # Errors
/// Why the directory cannot be made or watched.
pub fn watch<T: PartialEq + Send + Sync + 'static>(
    path: &Path,
    first: T,
    read: impl Fn() -> Option<T> + Send + 'static,
) -> notify::Result<Watched<T>> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name().map(ToOwned::to_owned)) else {
        return Err(notify::Error::path_not_found().add_path(path.to_path_buf()));
    };
    std::fs::create_dir_all(dir)?;
    let (held, mut changes) = watch::channel(first);
    // One read at a time, so an older one never lands over a newer.
    let hold = Arc::new(Mutex::new(move || {
        if let Some(now) = read() {
            held.send_if_modified(|was| {
                let differs = *was != now;
                *was = now;
                differs
            });
        }
    }));
    let file = path.to_path_buf();
    // Reading the file is an event too, so only one that left it different is worth a read:
    // otherwise each read would ask for the next.
    let mut seen = stamp(&file);
    let heard = Arc::clone(&hold);
    let mut watcher = new_debouncer(SETTLE, move |events: DebounceEventResult| {
        let ours = match events {
            Ok(events) => events
                .iter()
                .any(|event| event.path.file_name() == Some(&name)),
            // Events were lost: look.
            Err(_) => true,
        };
        let now = stamp(&file);
        if ours && now != seen {
            seen = now;
            run(&heard);
        }
    })?;
    watcher.watcher().watch(dir, RecursiveMode::NonRecursive)?;
    // Read once the watch is on, so a write in between is heard and not missed.
    run(&hold);
    changes.mark_unchanged();
    Ok(Watched {
        changes,
        _watcher: watcher,
    })
}

/// Run `hold`, after any other run of it.
fn run(hold: &Mutex<impl Fn()>) {
    hold.lock().unwrap_or_else(PoisonError::into_inner)();
}

/// What changes when a file is written: when it was, and how long it is. `None` with no file.
pub(crate) fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    // A file that is not there, or cannot be looked at, has none.
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

#[cfg(test)]
mod tests {
    use super::{Watched, watch};
    use std::path::Path;
    use std::time::Duration;

    fn text_at(path: &Path) -> Watched<String> {
        let file = path.to_path_buf();
        watch(path, String::new(), move || {
            match std::fs::read_to_string(&file) {
                Ok(text) if text == "unreadable" => None,
                Ok(text) => Some(text),
                Err(_) => Some(String::new()),
            }
        })
        .unwrap()
    }

    async fn next(watched: &mut Watched<String>) -> String {
        tokio::time::timeout(Duration::from_secs(20), watched.changed())
            .await
            .expect("no change was heard")
            .expect("the watch ended")
    }

    #[tokio::test]
    async fn a_file_is_followed_through_a_write_a_replacement_and_its_removal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("made/kept.txt");
        let mut watched = text_at(&path);
        assert_eq!(watched.current(), "");

        std::fs::write(&path, "one").unwrap();
        assert_eq!(next(&mut watched).await, "one");

        let staged = path.with_extension("tmp");
        std::fs::write(&staged, "two, longer").unwrap();
        std::fs::rename(&staged, &path).unwrap();
        assert_eq!(next(&mut watched).await, "two, longer");

        std::fs::remove_file(&path).unwrap();
        assert_eq!(next(&mut watched).await, "");
    }

    #[tokio::test]
    async fn another_file_and_one_that_cannot_be_read_change_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kept.txt");
        std::fs::write(&path, "one").unwrap();
        let mut watched = text_at(&path);
        assert_eq!(watched.current(), "one", "what was there before the watch");

        std::fs::write(dir.path().join("other.txt"), "two").unwrap();
        std::fs::write(&path, "unreadable").unwrap();
        let heard = tokio::time::timeout(Duration::from_millis(300), watched.changed()).await;
        assert!(heard.is_err(), "{heard:?}");
        assert_eq!(watched.current(), "one");
    }
}
