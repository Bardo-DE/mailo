//! Where the window's look is remembered.
//!
//! Config, not mail: it lives under `$XDG_CONFIG_HOME/mailo/` (`~/.config/mailo/` when unset)
//! on Linux and in the system's per-user folder on macOS and Windows
//! (`mail_core::client::places`), never in the mail database. A cosmetic choice must not be a write
//! to the file that holds someone's mail, or be able to fail a migration.
//!
//! What the window looks like is mailo's own (`appearance.*` in `settings.toml`,
//! `mail_ui_model::settings`), over what the system prefers ([`crate::look`]). `appearance.json` is
//! what mailo wrote before the UI kit. It is read, never written or deleted ([`legacy`]): its
//! theme is a Space's that was made before Spaces had one.

use mail_core::client::config::read_json;
use mail_ui_model::settings::ProviderMarks;
use serde::Deserialize;
use serde::de::Deserializer;
use std::path::{Path, PathBuf};
use ui_components::prelude::*;

/// What mailo wrote before the UI kit: theme, motion and marks in one JSON file.
pub const LEGACY_FILE_NAME: &str = "appearance.json";

/// What `appearance.json` said, read leniently and never written.
///
/// The theme is a Space's written before Spaces had one; the marks seed `settings.toml`. Its accent and motion are read by nobody.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(default)]
pub struct Legacy {
    /// Which palette the window resolved to.
    #[serde(deserialize_with = "de_theme")]
    pub theme: Theme,
    /// Provider marks: their icons, or the letter.
    #[serde(deserialize_with = "de_marks")]
    pub marks: ProviderMarks,
}

/// `dir/appearance.json`, or the first-run value when there is none or it cannot be read.
pub fn legacy(dir: &Path) -> Legacy {
    read_json(dir, LEGACY_FILE_NAME)
}

/// A stored word, or `None` when the value is some other shape (a number, a table).
fn word<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Stored {
        Word(String),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Stored::deserialize(deserializer)? {
        Stored::Word(word) => Some(word),
        Stored::Other(_) => None,
    })
}

fn de_theme<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Theme, D::Error> {
    Ok(word(deserializer)?
        .and_then(|word| Theme::parse(&word))
        .unwrap_or_default())
}

fn de_marks<'de, D: Deserializer<'de>>(deserializer: D) -> Result<ProviderMarks, D::Error> {
    Ok(word(deserializer)?
        .and_then(|word| serde_json::from_value(serde_json::Value::String(word)).ok())
        .unwrap_or_default())
}

/// Config and state directories the window reads and writes.
///
/// Tests pass a [`tempfile`] pair. A launch with no home directory passes none,
/// and the window keeps the choices in memory for the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowDirs {
    pub config: PathBuf,
    pub state: PathBuf,
}

#[cfg(test)]
mod tests {
    use super::{Legacy, legacy};
    use crate::view::Theme;
    use mail_ui_model::settings::ProviderMarks;

    #[test]
    fn the_old_appearance_json_keeps_each_field_it_can_read() {
        // The migration table. A field it cannot read is dropped on its own: a bad theme or
        // marks word, a retired `accent` or `motion`, a field it never knew. Every such row also
        // sets a theme or marks that is not the default, because a loader that threw the whole
        // file away would return the default too. Reading never rewrites the JSON.
        let cases: &[(&str, &str, Legacy)] = &[
            (
                "theme only",
                r#"{"theme":"dark"}"#,
                Legacy {
                    theme: Theme::Dark,
                    ..Legacy::default()
                },
            ),
            (
                "unknown theme keeps the marks",
                r#"{"theme":"sepia","marks":"letters"}"#,
                Legacy {
                    marks: ProviderMarks::Letters,
                    ..Legacy::default()
                },
            ),
            (
                "marks letters",
                r#"{"marks":"letters"}"#,
                Legacy {
                    marks: ProviderMarks::Letters,
                    ..Legacy::default()
                },
            ),
            (
                "unknown marks keeps the theme",
                r#"{"marks":"crests","theme":"dark"}"#,
                Legacy {
                    theme: Theme::Dark,
                    ..Legacy::default()
                },
            ),
            (
                "an old file with every field",
                r#"{"theme":"dark","accent":"pine","motion":"calm"}"#,
                Legacy {
                    theme: Theme::Dark,
                    marks: ProviderMarks::Icons,
                },
            ),
            (
                "an accent this build never knew",
                r#"{"accent":"rose","theme":"light"}"#,
                Legacy {
                    theme: Theme::Light,
                    ..Legacy::default()
                },
            ),
            (
                "an accent that is not a word",
                r#"{"accent":7,"marks":"letters"}"#,
                Legacy {
                    marks: ProviderMarks::Letters,
                    ..Legacy::default()
                },
            ),
            (
                "an unknown field is ignored",
                r#"{"theme":"light","future":true,"motion":"extra","marks":"letters"}"#,
                Legacy {
                    theme: Theme::Light,
                    marks: ProviderMarks::Letters,
                },
            ),
        ];
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let path = dir.path().join("appearance.json");
        for &(name, bytes, look) in cases {
            std::fs::write(&path, bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(legacy(dir.path()), look, "{name}: {bytes}");
            let raw = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(raw, bytes, "{name}: the JSON was rewritten");
        }
    }
}
