//! Where mailo keeps what is not mail, and how it reads and writes it.
//!
//! Config, state and cache directories, and the JSON files the switches (notifications,
//! offline mode, brand logos, server search, ...) are kept in. Config, not mail: it lives
//! under `$XDG_CONFIG_HOME/mailo/` (`~/.config/mailo/` when unset) on Linux and in the system's
//! per-user folder on macOS and Windows (`crate::secrets::places`), never in the mail database.
//! A cosmetic choice must not be a write to the file that holds someone's mail, or be able to
//! fail a migration.

use crate::error::CoreError;
use crate::secrets::places::{self, Place};
use mail_domain::providers::Providers;
use std::path::{Path, PathBuf};

/// Read `file_name` from `dir`.
///
/// A missing file, or one that is not this type's JSON, is `T::default`: a
/// damaged preference must not stop the window opening.
pub fn read_json<T>(dir: &Path, file_name: &str) -> T
where
    T: serde::de::DeserializeOwned + Default,
{
    let path = dir.join(file_name);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        // No file is the ordinary first run, and not worth a line.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return T::default(),
        Err(e) => {
            log::warn!("{}: {e}; using the defaults", path.display());
            return T::default();
        }
    };
    serde_json::from_slice(&bytes).unwrap_or_else(|e| {
        log::warn!("{}: {e}; using the defaults", path.display());
        T::default()
    })
}

/// Why `dir/file_name` cannot be read as a `T`: `None` when it is missing or reads. A file that
/// is there and cannot be used is the person's, so a caller asks before putting the defaults in
/// its place, and never writes over it.
pub fn json_damage<T: serde::de::DeserializeOwned>(dir: &Path, file_name: &str) -> Option<String> {
    let bytes = match std::fs::read(dir.join(file_name)) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => return Some(e.to_string()),
    };
    serde_json::from_slice::<T>(&bytes)
        .err()
        .map(|e| e.to_string())
}

/// The providers mailo knows, with the ones the person's `providers.toml` in `dir` adds.
///
/// A missing file adds none. One that cannot be read, or has a row that is refused, adds none
/// either, and says which and why: half a file in force would be harder to notice.
pub fn providers(dir: &Path) -> Providers {
    let path = dir.join("providers.toml");
    let added = match std::fs::read_to_string(&path) {
        Ok(text) => Providers::with(&text).map_err(|why| why.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Providers::default(),
        Err(e) => Err(e.to_string()),
    };
    added.unwrap_or_else(|why| {
        log::warn!("{}: {why}; none of its providers is used", path.display());
        Providers::default()
    })
}

/// Write `value` as JSON to `dir/file_name`, creating `dir` if needed.
///
/// The bytes land in a temporary file in `dir` and are renamed into place, so a
/// crash mid-write cannot leave a half-written file for the next launch.
pub fn write_json(
    dir: &Path,
    file_name: &str,
    value: &impl serde::Serialize,
) -> Result<(), CoreError> {
    let mut body = serde_json::to_string(value)?;
    body.push('\n');
    write_text(dir, file_name, &body)
}

/// Write `body` to `dir/file_name` by a temporary file and a rename, creating `dir` if needed.
pub fn write_text(dir: &Path, file_name: &str, body: &str) -> Result<(), CoreError> {
    std::fs::create_dir_all(dir).map_err(CoreError::at(dir))?;
    let path = dir.join(file_name);
    crate::file::write_atomic(&path, body.as_bytes(), Some(0o600)).map_err(CoreError::at(&path))
}

/// Make `dir`, its owner's alone: [`places::make_private`].
///
/// # Errors
/// When the folder cannot be made or its mode cannot be set.
pub fn make_private(dir: &Path) -> std::io::Result<()> {
    places::make_private(dir)
}

/// The user's home directory.
pub fn home_dir() -> Option<PathBuf> {
    places::home()
}

/// mailo's config directory: `$XDG_CONFIG_HOME/mailo`, else `$HOME/.config/mailo`, on Linux;
/// the system's per-user folder on macOS and Windows (`crate::secrets::places`); else None.
pub fn config_dir() -> Option<PathBuf> {
    places::dir(Place::Config)
}

/// mailo's data directory: `$XDG_DATA_HOME/mailo`, else `$HOME/.local/share/mailo`, on Linux; the
/// local application data folder on macOS and Windows (`crate::secrets::places`); else None.
pub fn data_dir() -> Option<PathBuf> {
    places::dir(Place::Data)
}

/// `$XDG_STATE_HOME/mailo`, else `$HOME/.local/state/mailo`, on Linux; the local
/// application data folder on macOS and Windows; else None.
///
/// Today lives here, not beside appearance: it is a list of what was opened,
/// and it expires, so it is state rather than a preference.
pub fn state_dir() -> Option<PathBuf> {
    places::dir(Place::State)
}

/// `$XDG_CACHE_HOME/mailo`, else `$HOME/.cache/mailo`, on Linux; the system's cache folder
/// on macOS and Windows; else None.
///
/// Provider icons live here, under `providers/`. They are not config and not the
/// mail database: a missing cache is the letter on the chip, not a lost account.
pub fn cache_dir() -> Option<PathBuf> {
    places::dir(Place::Cache)
}

/// Why the settings could not be kept.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ConfigError {
    #[error("no config directory (neither XDG_CONFIG_HOME nor HOME is set)")]
    NoConfigDir,
    /// A setting's file that is there and cannot be read, left as it is rather than written over.
    #[error("{} cannot be read: {why}", .path.display())]
    Damaged { path: PathBuf, why: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_persons_providers_are_read_and_a_file_with_a_bad_row_adds_none() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(providers(dir.path()), Providers::default());
        let row = |id: &str, domain: &str| {
            format!(
                "[[provider]]\nid = \"{id}\"\nname = \"{id} mail\"\naddresses = [\"{domain}\"]\n\
                 imap = {{ host = \"imap.{domain}\", port = 993, tls = \"implicit\" }}\n\
                 smtp = {{ host = \"smtp.{domain}\", port = 465, tls = \"implicit\" }}\n"
            )
        };
        let keep = |text: &str| std::fs::write(dir.path().join("providers.toml"), text).unwrap();
        keep(&row("home", "home.example"));
        assert!(providers(dir.path()).claiming("home.example").is_some());
        keep(&(row("home", "home.example") + &row("mine", "gmail.com")));
        assert_eq!(providers(dir.path()), Providers::default());
    }

    #[test]
    fn the_directories_are_mailos() {
        // The XDG resolution itself moved to `ui_settings::dirs`, with its tests; what is
        // left to hold here is that mailo asks for its own name.
        for dir in [config_dir(), state_dir(), cache_dir()]
            .into_iter()
            .flatten()
        {
            assert_eq!(
                dir.file_name().and_then(|n| n.to_str()),
                Some("mailo"),
                "{dir:?}"
            );
        }
    }
}
