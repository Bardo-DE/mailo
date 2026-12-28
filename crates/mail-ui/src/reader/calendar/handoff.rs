//! A calendar that is the person's default calendar application: where there is no calendar store
//! to put an event in (Windows, a desktop with none), the event is written as an `.ics` file and
//! the system is asked to open it, which the application it belongs to turns into its own import.
//!
//! It is a [`CalendarStore`] so the window has one path for every platform, with the limits that
//! say: it has one "calendar" (the application), it cannot find an event it handed over, and it
//! cannot take one back. The opening is a seam ([`Opens`]) so a test never launches anything.

use mail_domain::calendar::{CalendarError, CalendarRef, CalendarStore, Event, Stored};
use mail_ui_model::copy::errors;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The id of the one calendar a handoff has.
pub const APPLICATION: &str = "default-application";

/// What opens a file with the application the system keeps for it.
pub trait Opens: Send + Sync {
    /// Ask the system to open `path`. Returns when it has been asked, not when the application
    /// has finished with it.
    fn open(&self, path: &Path) -> Result<(), String>;
}

/// The system's opener.
#[derive(Debug, Clone, Copy)]
pub struct System;

impl Opens for System {
    fn open(&self, path: &Path) -> Result<(), String> {
        opener::open(path).map_err(|e| e.to_string())
    }
}

/// The system's opener, to hand to [`Handoff::new`].
pub fn default_application() -> Arc<dyn Opens> {
    Arc::new(System)
}

/// A calendar that is the default calendar application.
#[derive(Clone)]
pub struct Handoff {
    opens: Arc<dyn Opens>,
    root: PathBuf,
}

impl std::fmt::Debug for Handoff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Handoff").field("root", &self.root).finish()
    }
}

impl Handoff {
    /// A handoff that opens through `opens`, writing its files under the temporary directory.
    pub fn new(opens: Arc<dyn Opens>) -> Self {
        Self::under(opens, std::env::temp_dir())
    }

    /// A handoff that writes its files under `root`.
    pub fn under(opens: Arc<dyn Opens>, root: PathBuf) -> Self {
        Self { opens, root }
    }
}

/// A file name for `uid`: its letters and digits, so no UID can name a path, and a hash of the
/// whole UID, so two UIDs that differ only in what was dropped or cut do not share a file.
fn file_name(uid: &str) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let stem: String = uid
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .take(48)
        .collect();
    // `DefaultHasher::new` is keyed the same every time, so a UID keeps its file name.
    let mut hasher = DefaultHasher::new();
    uid.hash(&mut hasher);
    format!("{stem}-{:016x}.ics", hasher.finish())
}

/// A new folder under `root` with a name no one can guess, which only its owner may enter: the
/// temporary directory is shared, and a fixed name there is one another user could make first. It
/// is left behind, since the application may read the file at any time.
fn private_folder(root: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(root)?;
    let mut builder = tempfile::Builder::new();
    builder.prefix("mailo-events-");
    #[cfg(unix)]
    builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
    Ok(builder.tempdir_in(root)?.keep())
}

/// Write `bytes` to a new file at `path` that only its owner can read.
fn write_new(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(bytes)
}

impl CalendarStore for Handoff {
    fn answers(&self) -> bool {
        false
    }

    async fn calendars(&self) -> Result<Vec<CalendarRef>, CalendarError> {
        Ok(vec![CalendarRef {
            id: APPLICATION.to_owned(),
            name: mail_ui_model::copy::fields::DEFAULT_CALENDAR_APPLICATION.to_owned(),
            color: None,
            writable: true,
        }])
    }

    async fn find(&self, _calendar: &str, _uid: &str) -> Result<Option<Stored>, CalendarError> {
        // An application that was handed a file says nothing back.
        Ok(None)
    }

    async fn put(&self, calendar: &str, event: &Event) -> Result<Stored, CalendarError> {
        let path = private_folder(&self.root)
            .map_err(|e| CalendarError::service(errors::EVENTS_FOLDER_NOT_MADE, e))?
            .join(file_name(&event.uid));
        write_new(&path, event.ics.as_bytes())
            .map_err(|e| CalendarError::service(errors::EVENT_FILE_NOT_WRITTEN, e))?;
        // The system may take its time to answer, and this is polled on the window's own thread.
        let (opens, file) = (self.opens.clone(), path.clone());
        tokio::task::spawn_blocking(move || opens.open(&file))
            .await
            .unwrap_or_else(|stopped| Err(stopped.to_string()))
            .map_err(|why| CalendarError::service_failed(errors::event_file_not_opened(&why)))?;
        Ok(Stored {
            calendar: calendar.to_owned(),
            uid: event.uid.clone(),
            id: path.display().to_string(),
            version: None,
            ics: None,
        })
    }

    async fn remove(&self, _calendar: &str, _uid: &str) -> Result<bool, CalendarError> {
        // Nothing here to take back: the application has the event, not this process.
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::calendar::When;
    use std::sync::Mutex;

    /// Remembers what it was asked to open, and opens nothing.
    #[derive(Default)]
    struct Remembers(Mutex<Vec<PathBuf>>);

    impl Opens for Remembers {
        fn open(&self, path: &Path) -> Result<(), String> {
            self.0.lock().unwrap().push(path.to_owned());
            Ok(())
        }
    }

    struct Refuses;

    impl Opens for Refuses {
        fn open(&self, _: &Path) -> Result<(), String> {
            Err("no application".to_owned())
        }
    }

    fn event(uid: &str) -> Event {
        Event {
            uid: uid.to_owned(),
            ics: "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n".to_owned(),
            summary: "Review".to_owned(),
            when: When::Timed {
                start: jiff::Timestamp::from_second(1_790_000_000).expect("a time jiff holds"),
                end: jiff::Timestamp::from_second(1_790_003_600).expect("a time jiff holds"),
            },
            location: None,
            description: None,
        }
    }

    #[tokio::test]
    async fn an_event_is_written_as_a_file_named_for_its_uid_and_handed_to_the_opener() {
        let dir = tempfile::tempdir().unwrap();
        let opened = Arc::new(Remembers::default());
        let handoff = Handoff::under(opened.clone(), dir.path().to_owned());
        let calendars = handoff.calendars().await.unwrap();
        assert_eq!(calendars.len(), 1);
        assert_eq!(calendars[0].id, APPLICATION);

        // A UID is a stranger's text: it cannot name a path.
        handoff
            .put(APPLICATION, &event("../../etc/x@example.test"))
            .await
            .unwrap();

        let opened = opened.0.lock().unwrap();
        assert_eq!(opened.len(), 1);
        assert_eq!(opened[0].parent().and_then(Path::parent), Some(dir.path()));
        assert!(opened[0].extension().is_some_and(|e| e == "ics"));
        assert!(
            std::fs::read_to_string(&opened[0])
                .unwrap()
                .starts_with("BEGIN:VCALENDAR")
        );
    }

    #[test]
    fn uids_that_differ_only_in_what_is_dropped_have_their_own_files() {
        assert_ne!(file_name("a@b"), file_name("a-b"));
        assert_eq!(file_name("a@b"), file_name("a@b"));
        let long = "x".repeat(200);
        assert_ne!(
            file_name(&format!("{long}1")),
            file_name(&format!("{long}2"))
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_folder_and_the_file_are_their_owners_alone_and_no_name_is_reused() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let handoff = Handoff::under(Arc::new(Remembers::default()), dir.path().to_owned());
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let first = PathBuf::from(handoff.put(APPLICATION, &event("a")).await.unwrap().id);
        let second = PathBuf::from(handoff.put(APPLICATION, &event("a")).await.unwrap().id);
        assert_eq!(mode(first.parent().unwrap()), 0o700);
        assert_eq!(mode(&first), 0o600);
        assert_ne!(first.parent(), second.parent());
    }

    #[tokio::test]
    async fn it_cannot_find_or_take_back_an_event_and_says_so_when_nothing_opens_it() {
        let dir = tempfile::tempdir().unwrap();
        let handoff = Handoff::under(Arc::new(Refuses), dir.path().to_owned());
        assert!(matches!(handoff.find(APPLICATION, "a").await, Ok(None)));
        assert!(matches!(handoff.remove(APPLICATION, "a").await, Ok(false)));
        assert!(handoff.put(APPLICATION, &event("a")).await.is_err());
    }
}
