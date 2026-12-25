//! What only the program decides from its command line and its desktop: the profile flag, the
//! look and the hours the person keeps, and which log records reach stderr. The runtime, the environment and
//! the Profile `main` records are `mail_os::process`'s, below the command line
//! as well as `main`.

use mail_logic::when::HourCycle;
use mail_ui_kit::TRACE;
use mail_ui_model::settings::{self, SettingsFile, bring_look as bring};
use std::ffi::OsString;
use std::path::PathBuf;

/// The profile named by a leading `--profile <x>` or `--profile=<x>`, and the arguments without
/// it, so everything that reads the command line afterwards reads what it always read.
///
/// The flag is the program's own and goes ahead of the verb (`mailo --profile work open <thread>`,
/// `mailo --profile work mailto:…`, `mailo --profile work`); after the verb the words are the
/// verb's. A flag with no value is an error, and given twice the last one counts.
pub fn take_profile_flag(
    args: impl IntoIterator<Item = String>,
) -> Result<(Vec<String>, Option<String>), String> {
    let mut rest = args.into_iter().peekable();
    let mut profile = None;
    loop {
        let value = match rest.peek().map(String::as_str) {
            Some("--profile") => {
                rest.next();
                rest.next()
            }
            Some(arg) if arg.starts_with("--profile=") => rest
                .next()
                .and_then(|arg| arg.strip_prefix("--profile=").map(str::to_owned)),
            _ => break,
        };
        match value.filter(|value| !value.is_empty()) {
            Some(value) => profile = Some(value),
            None => {
                return Err(
                    "--profile needs a profile id or name: mailo --profile <id-or-name> <command>"
                        .to_owned(),
                );
            }
        }
    }
    Ok((rest.collect(), profile))
}

/// Bring the look mailo had from the bardo desktop into `file`, once
/// (`mail_ui_model::settings::bring_look`). `var` is the environment: the desktop keeps its files in
/// `$XDG_CONFIG_HOME/bardo`, else `$HOME/.config/bardo`, on every system.
pub fn bring_look(file: &SettingsFile, var: impl Fn(&str) -> Option<OsString>) {
    let absolute = |name: &str| var(name).map(PathBuf::from).filter(|dir| dir.is_absolute());
    let config = absolute("XDG_CONFIG_HOME").or_else(|| Some(absolute("HOME")?.join(".config")));
    if let Some(config) = config
        && let Err(why) = bring(file, &config.join("bardo"))
    {
        log::warn!("the window's look was not carried over: {why}");
    }
}

/// How the person keeps the hours of the day, for what the command line
/// write (`main` hands it down as `Environment::hours`): `region.hours`, Automatic
/// settled by the session's locale.
///
/// Read once, as the process starts. The window does not ask here: it follows the same setting
/// live (`mail_ui_kit::clock::hours`).
pub fn hour_cycle(file: Option<&SettingsFile>) -> HourCycle {
    let hours = file.map(settings::load).unwrap_or_default().region.hours;
    mail_ui_kit::clock::hour_cycle_from(hours.resolve(mail_ui_kit::clock::time_locale()))
}

/// Libraries whose warnings are about the input they were handed, not about a fault: an HTML
/// parser warns of malformed markup, which is what most mail is, and nothing anyone can act on.
const INPUT_PARSERS: &[&str] = &["html5ever", "markup5ever", "xml5ever"];

/// Whether the one logger (`main`'s) writes a record at `level` from `target` to stderr: the
/// warnings and errors, but not an HTML parser's, and the window's [`TRACE`]s at info.
pub fn logged(level: log::Level, target: &str) -> bool {
    if target == TRACE {
        return level <= log::Level::Info;
    }
    let root = target.split("::").next().unwrap_or_default();
    level <= log::Level::Warn && !INPUT_PARSERS.contains(&root)
}

/// The crates whose records are kept for a problem report: mailo's own. What another library
/// says may quote the mail it was handed, which no cleaning can be sure to recognise.
const OWN: &[&str] = &[
    "mailo",
    "mail_app",
    "mail_appkit",
    "mail_auth",
    "mail_backends",
    "mail_core",
    "mail_discover",
    "mail_domain",
    "mail_logic",
    "mail_net",
    "mail_os",
    "mail_proto",
    "mail_store",
    "mail_ui",
    "mail_ui_kit",
    "mail_ui_model",
];

/// Whether the one logger keeps a record at `level` from `target` in memory for a problem
/// report: info and above, from mailo itself.
pub fn kept(level: log::Level, target: &str) -> bool {
    let root = target.split("::").next().unwrap_or_default(); // a split always has a first part
    level <= log::Level::Info && OWN.contains(&root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_keeps_mailos_own_records_at_info_and_above() {
        assert!(kept(log::Level::Info, "mail_core::client"));
        assert!(kept(log::Level::Error, "mailo"));
        assert!(!kept(log::Level::Debug, "mail_core::client"));
        assert!(!kept(log::Level::Error, "mail_parser::decoders"));
        assert!(!kept(log::Level::Warn, "html5ever::tree_builder"));
    }

    fn taken(words: &[&str]) -> Result<(Vec<String>, Option<String>), String> {
        take_profile_flag(words.iter().map(|word| (*word).to_owned()))
    }

    #[test]
    fn the_window_traces_reach_stderr_and_other_info_does_not() {
        assert!(logged(log::Level::Info, TRACE));
        assert!(!logged(log::Level::Debug, TRACE));
        assert!(!logged(log::Level::Info, "mail_ui::ui::handoff"));
        assert!(logged(log::Level::Warn, "mail_ui::ui::handoff"));
        assert!(!logged(log::Level::Warn, "html5ever::tree_builder"));
    }

    #[test]
    fn the_profile_flag_is_taken_ahead_of_the_verb_and_nothing_else_moves() {
        const CASES: &[(&[&str], &[&str], Option<&str>)] = &[
            (&[], &[], None),
            (&["list"], &["list"], None),
            (&["--profile", "work"], &[], Some("work")),
            (&["--profile=work"], &[], Some("work")),
            (
                &["--profile", "work", "list", "inbox"],
                &["list", "inbox"],
                Some("work"),
            ),
            (
                &["--profile=work", "open", "t1"],
                &["open", "t1"],
                Some("work"),
            ),
            (
                &["--profile", "work", "mailto:a@example.test"],
                &["mailto:a@example.test"],
                Some("work"),
            ),
            // Twice: the last one.
            (
                &["--profile", "a", "--profile=b", "sync"],
                &["sync"],
                Some("b"),
            ),
            // After the verb it is the verb's, which says what it makes of it.
            (
                &["list", "--profile", "work"],
                &["list", "--profile", "work"],
                None,
            ),
            (&["search", "--profile=x"], &["search", "--profile=x"], None),
            // A word that merely starts like it is not it.
            (&["--profiles", "x"], &["--profiles", "x"], None),
        ];
        for (words, rest, profile) in CASES {
            let (got_rest, got) = taken(words).unwrap();
            assert_eq!(&got_rest, rest, "{words:?}");
            assert_eq!(got.as_deref(), *profile, "{words:?}");
        }
    }

    #[test]
    fn a_profile_flag_with_no_value_is_refused() {
        for words in [
            &["--profile"][..],
            &["--profile="],
            &["--profile", "", "list"],
        ] {
            let error = taken(words).unwrap_err();
            assert!(error.contains("--profile needs"), "{words:?}: {error}");
        }
    }

    #[test]
    fn the_setting_and_the_locale_say_which_clock_the_person_keeps() {
        use settings_types::{HourCycle as Setting, time_locale};
        const AUTO: Setting = Setting::Auto;
        type Case = (
            Setting,
            Option<&'static str>,
            Option<&'static str>,
            Option<&'static str>,
            HourCycle,
        );
        const CASES: &[Case] = &[
            (AUTO, None, None, Some("en_US.UTF-8"), HourCycle::H12),
            (AUTO, None, None, Some("de_DE.UTF-8"), HourCycle::H23),
            // French Canada writes twenty-four hours though Canada is a twelve-hour country.
            (AUTO, None, None, Some("fr_CA.UTF-8"), HourCycle::H23),
            (AUTO, None, None, Some("C"), HourCycle::H23),
            (AUTO, None, None, None, HourCycle::H23),
            // LC_ALL beats LC_TIME, which beats LANG; an empty one is not set.
            (
                AUTO,
                Some("de_DE.UTF-8"),
                Some("en_US.UTF-8"),
                Some("en_US.UTF-8"),
                HourCycle::H23,
            ),
            (
                AUTO,
                None,
                Some("en_US.UTF-8"),
                Some("de_DE.UTF-8"),
                HourCycle::H12,
            ),
            (
                AUTO,
                Some(""),
                Some(""),
                Some("en_US.UTF-8"),
                HourCycle::H12,
            ),
            // The person's choice beats the locale.
            (
                Setting::H24,
                None,
                None,
                Some("en_US.UTF-8"),
                HourCycle::H23,
            ),
            (
                Setting::H12,
                None,
                None,
                Some("de_DE.UTF-8"),
                HourCycle::H12,
            ),
        ];
        for (hours, all, time, lang, want) in CASES {
            let locale = time_locale(*all, *time, *lang);
            assert_eq!(
                mail_ui_kit::clock::hour_cycle_from(hours.resolve(locale)),
                *want,
                "{hours:?} {all:?} {time:?} {lang:?}"
            );
        }
    }
}
