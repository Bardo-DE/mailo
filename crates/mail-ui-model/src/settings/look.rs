//! The look mailo wore before it kept its own, brought into `settings.toml` once.
//!
//! The window used to follow the bardo desktop's `appearance.toml` and `style.css`. The first
//! start whose `settings.toml` has no `[appearance]` table takes the values that were in force
//! then, so nobody's window changes. After that the desktop's files are not read again. They are
//! never written.

use super::{
    Accent, AppearanceSettings, CustomStyles, MailSettings, Reduce, RegionSettings, SettingsFile,
    Theme, change, text,
};
use crate::damage;
use mail_core::client::config::{read_json, write_text};
use serde::{Deserialize, Serialize};
use settings_types::HourCycle;
use std::path::Path;

const APPEARANCE: &str = "appearance.toml";
const STYLE: &str = "style.css";

/// The keys of the desktop's `appearance.toml` that mailo drew by.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Old {
    appearance: OldAppearance,
    region: OldRegion,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(default)]
struct OldAppearance {
    theme: Theme,
    accent: Accent,
    motion_level: OldLevel,
    transparency: OldLevel,
    custom_styles: bool,
}

impl Default for OldAppearance {
    fn default() -> Self {
        OldAppearance {
            theme: Theme::default(),
            accent: Accent::default(),
            motion_level: OldLevel::default(),
            transparency: OldLevel::default(),
            custom_styles: true,
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct OldRegion {
    hours: HourCycle,
}

/// Motion was `standard` or `reduced`, transparency `system` or `reduced`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum OldLevel {
    #[default]
    #[serde(alias = "system")]
    Standard,
    Reduced,
}

impl From<OldLevel> for Reduce {
    fn from(level: OldLevel) -> Self {
        match level {
            OldLevel::Standard => Reduce::Off,
            OldLevel::Reduced => Reduce::On,
        }
    }
}

/// Bring the look into `file`, once: from `desktop`, the bardo desktop's config directory, else
/// from the files mailo kept beside `settings.toml` before it followed the desktop's.
///
/// Nothing is brought, and nothing written, where `file` has a look already or cannot be read, or
/// where there is no look to bring.
///
/// # Errors
/// Why the look that was found was not kept. It is tried again at the next start.
pub fn bring_look(file: &SettingsFile, desktop: &Path) -> Result<(), String> {
    if has_look(file) {
        return Ok(());
    }
    let look = old_look(desktop)
        .or_else(|| old_look(file.dir()))
        .or_else(|| oldest_look(file.dir()));
    let style = std::fs::read_to_string(desktop.join(STYLE)).ok();
    if look.is_none() && style.is_none() {
        return Ok(());
    }
    // The style first: with the look written this is not tried again.
    if let Some(style) = style {
        bring_style(file.dir(), &style)?;
    }
    let (appearance, region) = look.unwrap_or_default();
    change(file, |settings: &mut MailSettings| {
        settings.appearance = appearance;
        settings.region = region;
    })?;
    Ok(())
}

/// Whether `file` has a look, or cannot be read and so cannot be said not to.
fn has_look(file: &SettingsFile) -> bool {
    match std::fs::read_to_string(file.path()) {
        Ok(text) => text
            .parse::<toml::Table>()
            .map_or(true, |keys| keys.contains_key("appearance")),
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    }
}

/// The look `appearance.toml` in `dir` says, when there is one that reads.
fn old_look(dir: &Path) -> Option<(AppearanceSettings, RegionSettings)> {
    // One that is missing or does not read drew nothing of its own.
    let text = std::fs::read_to_string(dir.join(APPEARANCE)).ok()?;
    let Old { appearance, region } = text::read::<Old>(&text).ok()?.value;
    Some((
        AppearanceSettings {
            theme: appearance.theme,
            accent: appearance.accent,
            reduce_motion: appearance.motion_level.into(),
            reduce_transparency: appearance.transparency.into(),
            custom_styles: match appearance.custom_styles {
                true => CustomStyles::On,
                false => CustomStyles::Off,
            },
        },
        RegionSettings {
            hours: region.hours,
        },
    ))
}

/// The theme `appearance.json` said, before there was a toml. Its accent and motion were retired.
fn oldest_look(dir: &Path) -> Option<(AppearanceSettings, RegionSettings)> {
    let theme = read_json::<serde_json::Value>(dir, "appearance.json")
        .get("theme")
        .cloned()?;
    let appearance = AppearanceSettings {
        // A word this build does not know is the desktop's theme.
        theme: serde_json::from_value(theme).unwrap_or_default(),
        ..AppearanceSettings::default()
    };
    Some((appearance, RegionSettings::default()))
}

/// Put `style` in `dir`. A different one there, which was not being drawn, is kept beside it.
fn bring_style(dir: &Path, style: &str) -> Result<(), String> {
    let path = dir.join(STYLE);
    match std::fs::read_to_string(&path) {
        Ok(there) if there == style => return Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        _ => damage::keep_aside(&path, "old").map_err(|e| e.to_string())?,
    }
    write_text(dir, STYLE, style).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::load;
    use super::*;
    use std::path::PathBuf;

    struct Homes {
        _root: tempfile::TempDir,
        mailo: PathBuf,
        desktop: PathBuf,
    }

    fn homes() -> Homes {
        let root = tempfile::tempdir().unwrap();
        let (mailo, desktop) = (root.path().join("mailo"), root.path().join("bardo"));
        std::fs::create_dir_all(&mailo).unwrap();
        std::fs::create_dir_all(&desktop).unwrap();
        Homes {
            _root: root,
            mailo,
            desktop,
        }
    }

    impl Homes {
        fn file(&self) -> SettingsFile {
            SettingsFile::in_dir(&self.mailo)
        }

        fn bring(&self) -> MailSettings {
            bring_look(&self.file(), &self.desktop).unwrap();
            load(&self.file())
        }
    }

    const DESKTOP: &str = "version = 1\n[appearance]\ntheme = \"dark\"\naccent = \"green\"\n\
        motion_level = \"reduced\"\ntransparency = \"system\"\nlook = \"standard\"\n\
        custom_styles = false\n[icons]\nstyle = \"colour\"\n[region]\nhours = \"24\"\n";

    #[test]
    fn the_desktops_look_is_brought_once_and_its_files_are_left_alone() {
        let homes = homes();
        std::fs::write(homes.desktop.join(APPEARANCE), DESKTOP).unwrap();
        std::fs::write(homes.desktop.join(STYLE), "body { color: red }").unwrap();

        let settings = homes.bring();
        assert_eq!(
            settings.appearance,
            AppearanceSettings {
                theme: Theme::Dark,
                accent: Accent::Green,
                reduce_motion: Reduce::On,
                reduce_transparency: Reduce::Off,
                custom_styles: CustomStyles::Off,
            }
        );
        assert_eq!(settings.region.hours, HourCycle::H24);
        let style = std::fs::read_to_string(homes.mailo.join(STYLE)).unwrap();
        assert_eq!(style, "body { color: red }");

        // mailo's from here on: neither file is read again, or was written.
        std::fs::write(
            homes.desktop.join(APPEARANCE),
            "[appearance]\ntheme = \"light\"\n",
        )
        .unwrap();
        std::fs::write(homes.desktop.join(STYLE), "body { color: blue }").unwrap();
        assert_eq!(homes.bring(), settings);
        assert_eq!(
            std::fs::read_to_string(homes.mailo.join(STYLE)).unwrap(),
            style
        );
        assert_eq!(std::fs::read_dir(&homes.desktop).unwrap().count(), 2);
    }

    #[test]
    fn a_look_joins_the_settings_already_there() {
        let homes = homes();
        std::fs::write(homes.desktop.join(APPEARANCE), DESKTOP).unwrap();
        let text = "# mine\n[reading]\nbrand_logos = \"on\"\n";
        std::fs::write(homes.file().path(), text).unwrap();
        assert_eq!(homes.bring().appearance.theme, Theme::Dark);
        let after = std::fs::read_to_string(homes.file().path()).unwrap();
        assert!(
            after.starts_with("# mine\n") && after.contains("brand_logos = \"on\""),
            "{after}"
        );
    }

    #[test]
    fn without_the_desktops_file_mailos_own_older_ones_are_read_newest_first() {
        let homes = homes();
        std::fs::write(homes.mailo.join("appearance.json"), r#"{"theme":"light"}"#).unwrap();
        std::fs::write(
            homes.mailo.join(APPEARANCE),
            "[appearance]\ntheme = \"dark\"\n",
        )
        .unwrap();
        assert_eq!(homes.bring().appearance.theme, Theme::Dark);

        let homes = super::tests::homes();
        let json = r#"{"theme":"dark","motion":"calm","marks":"sepia"}"#;
        std::fs::write(homes.mailo.join("appearance.json"), json).unwrap();
        let settings = homes.bring();
        assert_eq!(settings.appearance.theme, Theme::Dark);
        assert_eq!(settings.appearance.reduce_motion, Reduce::Off);
    }

    #[test]
    fn a_style_mailo_was_not_drawing_is_kept_beside_the_one_it_was() {
        let homes = homes();
        std::fs::write(homes.mailo.join(STYLE), "old").unwrap();
        std::fs::write(homes.desktop.join(STYLE), "drawn").unwrap();
        homes.bring();
        assert_eq!(
            std::fs::read_to_string(homes.mailo.join(STYLE)).unwrap(),
            "drawn"
        );
        let kept: Vec<_> = std::fs::read_dir(&homes.mailo)
            .unwrap()
            .map(|entry| entry.unwrap())
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("style.css.old-")
            })
            .collect();
        assert_eq!(kept.len(), 1);
        assert_eq!(std::fs::read_to_string(kept[0].path()).unwrap(), "old");
    }

    #[test]
    fn nothing_old_and_a_file_that_does_not_read_write_nothing() {
        let homes = homes();
        assert_eq!(homes.bring(), MailSettings::default());
        assert_eq!(std::fs::read_dir(&homes.mailo).unwrap().count(), 0);

        std::fs::write(homes.desktop.join(APPEARANCE), DESKTOP).unwrap();
        std::fs::write(homes.file().path(), "[reading\n").unwrap();
        homes.bring();
        assert_eq!(
            std::fs::read_to_string(homes.file().path()).unwrap(),
            "[reading\n"
        );
    }
}
