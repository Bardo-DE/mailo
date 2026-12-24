//! `settings.toml` on disk: read, written whole and in turn, and watched.

use super::MailSettings;
use super::text::{self, Found};
use crate::damage;
use crate::watched::{self, Watched};
use mail_core::client::config::write_text;
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The file's name in mailo's config directory.
const NAME: &str = "settings.toml";

/// Beside it, held while the file is changed. It stays: removing it would let a second writer lock
/// a new one while the first still holds the old.
const TURN: &str = ".settings.toml.lock";

/// The longest a writer waits for its turn. A turn is one read and one rename, so past this the
/// holder is stuck, and the waiter says so instead of being stuck too.
const PATIENCE: Duration = Duration::from_secs(5);

/// The one `settings.toml` of a config directory. Every window, the command line and `watch` read
/// and write it through this.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsFile {
    dir: PathBuf,
}

impl SettingsFile {
    /// The one in `config`, mailo's config directory.
    pub fn in_dir(config: &Path) -> Self {
        SettingsFile {
            dir: config.to_path_buf(),
        }
    }

    /// The person's own, in the directory `mail_core::client::config::config_dir()` names. `None`
    /// where the machine has no config directory.
    pub fn person() -> Option<Self> {
        mail_core::client::config::config_dir().map(|dir| SettingsFile { dir })
    }

    /// The directory it is in.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn path(&self) -> PathBuf {
        self.dir.join(NAME)
    }

    /// The file as it is: the defaults when there is none.
    ///
    /// # Errors
    /// Why a file that is there cannot be read at all.
    pub fn read(&self) -> Result<Found<MailSettings>, String> {
        match std::fs::read_to_string(self.path()) {
            Ok(text) => text::read(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Found::default()),
            Err(e) => Err(e.to_string()),
        }
    }

    /// Write `settings`, leaving the comments and the keys this build does not know as they are. A
    /// file that cannot be read at all is moved aside first.
    ///
    /// # Errors
    /// Why it was not written.
    pub fn save(&self, settings: &MailSettings) -> Result<(), String> {
        self.in_turn(|| self.write(settings))
    }

    /// Change what the file holds with `edit`, no other writer coming in between.
    ///
    /// # Errors
    /// Why it was not written. A file that cannot be used as it is stays as it is, since writing
    /// would put the defaults in place of what it held.
    pub fn change(&self, edit: impl FnOnce(&mut MailSettings)) -> Result<MailSettings, String> {
        self.in_turn(|| {
            let mut settings = usable(self.read())?.value;
            edit(&mut settings);
            self.write(&settings)?;
            Ok(settings)
        })
    }

    /// Follow the file: the settings as they are now, and each time they change. A file that stops
    /// being readable changes nothing, and one that goes away is the defaults.
    ///
    /// # Errors
    /// Why the directory cannot be watched.
    pub fn watch(&self) -> Result<Watched<MailSettings>, String> {
        let file = self.clone();
        watched::watch(&self.path(), MailSettings::default(), move || {
            match file.read() {
                Ok(found) => Some(found.value),
                Err(why) => {
                    log::warn!(
                        "{}: {why}; the settings stay as they were",
                        file.path().display()
                    );
                    None
                }
            }
        })
        .map_err(|e| e.to_string())
    }

    fn write(&self, settings: &MailSettings) -> Result<(), String> {
        // Through a link, so a file kept elsewhere is written there and stays linked. One that is
        // not there is written where it belongs.
        let path = self.path().canonicalize().unwrap_or_else(|_| self.path());
        let laid = match std::fs::read_to_string(&path) {
            Ok(there) => text::laid_over(&there, settings),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                toml::to_string(settings).map_err(|e| e.to_string())
            }
            Err(e) => Err(e.to_string()),
        };
        let body = match laid {
            Ok(body) => body,
            Err(_) => {
                damage::keep_aside(&path, "bad").map_err(|e| e.to_string())?;
                toml::to_string(settings).map_err(|e| e.to_string())?
            }
        };
        let dir = path.parent().unwrap_or(&self.dir);
        let name = path.file_name().and_then(|name| name.to_str());
        write_text(dir, name.unwrap_or(NAME), &body).map_err(|e| e.to_string())
    }

    /// Run `body` while no other writer of the file, in this process or another, runs its own.
    fn in_turn<T>(&self, body: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let turn = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.dir.join(TURN))
            .map_err(|e| e.to_string())?;
        let asked = Instant::now();
        loop {
            match turn.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) if asked.elapsed() < PATIENCE => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => return Err(e.to_string()),
            }
        }
        // Closing the file at the end of this scope ends the turn.
        body()
    }
}

/// `read` when every value in it is one its setting takes, else why not: the whole file, or each
/// key as "key: reason". A key this build does not know is no damage.
pub(super) fn usable(
    read: Result<Found<MailSettings>, String>,
) -> Result<Found<MailSettings>, String> {
    let found = read?;
    if found.invalid.is_empty() {
        return Ok(found);
    }
    let said: Vec<String> = found
        .invalid
        .iter()
        .map(|invalid| format!("{}: {}", invalid.key, invalid.reason))
        .collect();
    Err(said.join("; "))
}
