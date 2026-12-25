//! The command line's half of `mail_ui_model::settings`: `mailo settings`, `mailo notify [on|off]`, and
//! `mailo --write-schema <dir>`, which writes the schema the desktop's Settings app reads.

use mail_ui_model::settings::{self, MailSettings, NewMail, SettingsFile};
use settings_types::schema::{KeyKind, KeySpec};

/// `mailo notify [on|off]`: set new-mail notifications, then say which they are. With no config
/// directory there is nowhere they are kept, and it says so rather than guess.
pub fn notify(
    file: Option<&SettingsFile>,
    set: Option<mail_logic::notify::Setting>,
) -> Result<String, String> {
    let Some(file) = file else {
        return Err("no config directory to keep the setting in: set HOME".to_owned());
    };
    let now = match set {
        Some(setting) => {
            settings::change(file, |settings| {
                settings.notifications.new_mail = NewMail::from(setting);
            })?
            .notifications
            .new_mail
        }
        None => settings::load(file).notifications.new_mail,
    };
    Ok(match now {
        NewMail::On => "notifications are on\n".to_owned(),
        NewMail::Off => {
            "notifications are off; `mailo notify on` to have `watch` raise them again\n".to_owned()
        }
    })
}

/// What `mailo settings <key>` does with the key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Set<'a> {
    /// Say what it is.
    Nothing,
    To(&'a str),
    /// What it is unless somebody chooses.
    Default,
}

/// `mailo settings [<key> [<value>]]`: every setting, those of one group (`reading`), or one,
/// changed first when `set` says to. The keys are the ones the Settings window draws.
pub fn settings(
    file: Option<&SettingsFile>,
    key: Option<&str>,
    set: Set<'_>,
) -> Result<String, String> {
    let Some(file) = file else {
        return Err("no config directory to keep the settings in: set HOME".to_owned());
    };
    let schema = settings::schema();
    let wanted = key.unwrap_or("").trim_end_matches('.');
    if let Some(spec) = schema.key.iter().find(|spec| spec.path.0 == wanted) {
        let value = match set {
            Set::Nothing => None,
            Set::To(typed) => Some(typed_as(spec, typed)?),
            Set::Default => Some(spec.default.clone()),
        };
        let now = match value {
            None => settings::load(file),
            Some(value) => changed(file, &spec.path.0, value)?,
        };
        return Ok(whole(spec, &settings::value_of(&values_of(&now)?, spec)));
    }
    let group: Vec<&KeySpec> = schema
        .key
        .iter()
        .filter(|spec| {
            wanted.is_empty()
                || spec
                    .path
                    .0
                    .strip_prefix(wanted)
                    .is_some_and(|rest| rest.starts_with('.'))
        })
        .collect();
    if group.is_empty() {
        return Err(format!(
            "there is no setting {wanted:?}; `mailo settings` lists them"
        ));
    }
    if set != Set::Nothing {
        return Err(format!(
            "{wanted} is a group of settings; `mailo settings {wanted}` lists them"
        ));
    }
    let values = values_of(&settings::load(file))?;
    Ok(group
        .iter()
        .map(|spec| {
            let value = shown(&settings::value_of(&values, spec));
            format!("{:<36} {value:<16} {}\n", spec.path.0, spec.label.0)
        })
        .collect())
}

/// Write `value` at `path`, or say why the setting does not take it.
fn changed(file: &SettingsFile, path: &str, value: toml::Value) -> Result<MailSettings, String> {
    let mut refused = None;
    let written = settings::change(file, |now| match settings::with_key(now, path, value) {
        Ok(next) => *now = next,
        Err(why) => refused = Some(why),
    })?;
    match refused {
        Some(why) => Err(format!("{path}: {why}")),
        None => Ok(written),
    }
}

fn values_of(settings: &MailSettings) -> Result<toml::Value, String> {
    toml::Value::try_from(settings).map_err(|e| e.to_string())
}

/// What `typed` says for the setting `spec`, or what the setting takes.
fn typed_as(spec: &KeySpec, typed: &str) -> Result<toml::Value, String> {
    let refused = || format!("{} takes {}", spec.path.0, takes(&spec.kind));
    match &spec.kind {
        KeyKind::Toggle => match typed {
            "on" | "true" => Ok(toml::Value::Boolean(true)),
            "off" | "false" => Ok(toml::Value::Boolean(false)),
            _ => Err(refused()),
        },
        KeyKind::Segmented { variants } | KeyKind::Menu { variants } => variants
            .iter()
            .find(|word| *word == typed)
            .map(|word| toml::Value::String(word.clone()))
            .ok_or_else(refused),
        KeyKind::Bounded { min, max, .. } => typed
            .parse()
            .ok()
            .filter(|number| (min..=max).contains(&number))
            .map(toml::Value::Integer)
            .ok_or_else(refused),
        KeyKind::Text | KeyKind::Colour | KeyKind::Shortcut | KeyKind::Provided { .. } => {
            Ok(toml::Value::String(typed.to_owned()))
        }
        KeyKind::List(_) => Ok(toml::Value::Array(
            typed
                .split(',')
                .map(str::trim)
                .filter(|one| !one.is_empty())
                .map(|one| toml::Value::String(one.to_owned()))
                .collect(),
        )),
        KeyKind::Fixed { .. } | KeyKind::Rows { .. } | KeyKind::Live { .. } => {
            Err(format!("{} is changed in the window", spec.path.0))
        }
    }
}

/// What a setting of `kind` takes, as a clause.
fn takes(kind: &KeyKind) -> String {
    match kind {
        KeyKind::Toggle => "on or off".to_owned(),
        KeyKind::Segmented { variants } | KeyKind::Menu { variants } => variants.join(", "),
        KeyKind::Bounded { min, max, unit } => format!(
            "a number from {min} to {max}{}",
            unit.as_ref()
                .map_or_else(String::new, |unit| format!(" ({unit})"))
        ),
        KeyKind::Fixed { variant } => format!("only {variant}"),
        KeyKind::List(_) => "a list, separated by commas".to_owned(),
        KeyKind::Rows { .. } | KeyKind::Live { .. } => "what the window writes".to_owned(),
        KeyKind::Text | KeyKind::Colour | KeyKind::Shortcut | KeyKind::Provided { .. } => {
            "text".to_owned()
        }
    }
}

/// A value as it is typed to `mailo settings`.
fn shown(value: &toml::Value) -> String {
    match value {
        toml::Value::String(text) if text.is_empty() => "\"\"".to_owned(),
        toml::Value::String(text) => text.clone(),
        toml::Value::Array(all) if all.is_empty() => "\"\"".to_owned(),
        toml::Value::Array(all) => all.iter().map(shown).collect::<Vec<_>>().join(","),
        toml::Value::Boolean(true) => "on".to_owned(),
        toml::Value::Boolean(false) => "off".to_owned(),
        other => other.to_string(),
    }
}

/// One setting: what it is, what it is for, and what it takes.
fn whole(spec: &KeySpec, value: &toml::Value) -> String {
    let mut out = format!("{} = {}\n  {}\n", spec.path.0, shown(value), spec.label.0);
    if !spec.help.0.is_empty() {
        putln!(out, "  {}", spec.help.0);
    }
    putln!(out, "  takes {}", takes(&spec.kind));
    putln!(out, "  {} unless chosen", shown(&spec.default));
    out
}

#[cfg(test)]
mod tests {
    use super::{Set, notify, settings, shown, takes};
    use mail_logic::notify::Setting;
    use mail_ui_model::settings::SettingsFile;

    #[test]
    fn notify_writes_settings_toml_and_says_what_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let root = SettingsFile::in_dir(dir.path());
        // (what is set, what it says)
        let cases = [
            (None, "notifications are on"),
            (Some(Setting::Off), "notifications are off"),
            (None, "notifications are off"),
            (Some(Setting::On), "notifications are on"),
        ];
        for (set, says) in cases {
            let said = notify(Some(&root), set).unwrap();
            assert!(said.starts_with(says), "{set:?}: {said}");
        }
        assert!(dir.path().join("settings.toml").exists());
    }

    #[test]
    fn with_no_config_directory_it_says_so() {
        let said = notify(None, None).unwrap_err();
        assert!(said.contains("no config directory"), "{said}");
    }

    #[test]
    fn a_setting_is_read_changed_and_put_back() {
        let dir = tempfile::tempdir().unwrap();
        let root = SettingsFile::in_dir(dir.path());
        let said = settings(Some(&root), Some("compose.spelling"), Set::Nothing).unwrap();
        assert!(said.starts_with("compose.spelling = on\n"), "{said}");
        let said = settings(Some(&root), Some("compose.spelling"), Set::To("off")).unwrap();
        assert!(said.starts_with("compose.spelling = off\n"), "{said}");
        let said = settings(Some(&root), Some("compose.spelling"), Set::Default).unwrap();
        assert!(said.starts_with("compose.spelling = on\n"), "{said}");

        let refused =
            settings(Some(&root), Some("compose.spelling"), Set::To("maybe")).unwrap_err();
        assert!(
            refused.contains("on") && refused.contains("off"),
            "{refused}"
        );
        settings(Some(&root), Some("compose.nothing"), Set::Nothing).unwrap_err();
        settings(Some(&root), Some("compose"), Set::To("off")).unwrap_err();
        settings(None, None, Set::Nothing).unwrap_err();
    }

    /// Every setting is listed, and takes back what it shows: the file is then what it was.
    #[test]
    fn every_setting_takes_the_value_it_shows() {
        let dir = tempfile::tempdir().unwrap();
        let root = SettingsFile::in_dir(dir.path());
        let listed = settings(Some(&root), None, Set::Nothing).unwrap();
        let before = mail_ui_model::settings::load(&root);
        for spec in mail_ui_model::settings::schema().key {
            let key = spec.path.0.as_str();
            assert!(listed.contains(key), "{key}");
            assert!(!takes(&spec.kind).is_empty(), "{key}");
            let typed = shown(&spec.default);
            let typed = if typed == "\"\"" { "" } else { &typed };
            settings(Some(&root), Some(key), Set::To(typed))
                .unwrap_or_else(|e| panic!("{key}: {e}"));
        }
        assert_eq!(mail_ui_model::settings::load(&root), before);
        assert_eq!(mail_ui_model::settings::damage(&root), None);
    }
}
