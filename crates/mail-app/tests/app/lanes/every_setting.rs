//! Every choice of every setting the Settings window draws: picked there the way a person picks
//! it, kept in `settings.toml`, and shown as the one in force when Settings is opened again.

use mail_ui::settings::window::keys;
use mail_ui_model::copy;
use mail_ui_model::settings::{self, SettingsFile};
use settings_types::schema::{KeyKind, KeySpec};
use ui_harness::Harness;

use super::hands::{click, menu_item, scroll_to, until};
use super::window::{Window, ms};

/// The pages that draw the schema's keys.
const PAGES: [&str; 6] = [
    copy::titles::GENERAL,
    copy::titles::COMPOSING,
    copy::titles::VIEWING,
    copy::titles::NOTIFICATIONS,
    copy::titles::PRIVACY,
    copy::titles::JUNK_MAIL,
];

/// The keys with words to choose between that no page draws here: the update channel is drawn only
/// where mailo updates itself, keeping the calendar in step only where the calendar can say what
/// it holds, and brand logos only where there are roots to check one against.
const NOT_DRAWN: [&str; 3] = [
    settings::UPDATE_CHANNEL,
    "calendar.keep_in_step",
    "reading.brand_logos",
];

/// The keys drawn only once another is set, with what sets it.
const AFTER: [(&str, &str, &str); 2] = [
    (
        "reading.mark_read_delay",
        "reading.mark_read",
        "after_delay",
    ),
    ("privacy.relay_kind", "privacy.protect", "relay"),
];

fn words(key: &KeySpec) -> Vec<String> {
    match &key.kind {
        KeyKind::Segmented { variants } | KeyKind::Menu { variants } => variants.clone(),
        _ => Vec::new(),
    }
}

/// `path`'s word in the file, or its default's.
fn kept(file: &SettingsFile, key: &KeySpec) -> String {
    let all = toml::Value::try_from(settings::load(file)).expect("the settings are written");
    key.path
        .0
        .split('.')
        .try_fold(&all, |at, part| at.get(part))
        .and_then(toml::Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// The control of `key` as drawn: a switch, side-by-side choices, or a pop-up.
enum Drawn {
    Switch(String),
    Segments(String),
    PopUp(String),
    /// A dot for each, named for it.
    Dots(String),
}

fn drawn(settings: &Harness, key: &KeySpec) -> Option<Drawn> {
    let label = &key.label.0;
    let named = |what: &str| format!("{what}[aria-label=\"{label}\"]");
    let (switch, segments) = (named(".ds-toggle"), named(".ds-segmented"));
    if settings.count(&switch) == 1 {
        return Some(Drawn::Switch(switch));
    }
    if settings.count(&segments) == 1 {
        return Some(Drawn::Segments(segments));
    }
    let dots = named("[role=radiogroup]");
    if settings.count(&dots) == 1 {
        return Some(Drawn::Dots(dots));
    }
    [named(".ds-popup"), named(".ds-popup button")]
        .into_iter()
        .find(|popup| settings.count(popup) == 1)
        .map(Drawn::PopUp)
}

fn said(key: &KeySpec, word: &str) -> String {
    keys::word_label(key, word)
}

/// The dot of `word`, by its place among the key's words.
fn dot(dots: &str, key: &KeySpec, word: &str) -> String {
    let at = words(key).iter().position(|w| w == word).unwrap_or(0) + 1;
    format!("{dots} > .ds-radio-group-item:nth-of-type({at})")
}

/// Choose `word` for `key`, which stands at another, and wait for the file to say so.
fn choose(settings: &mut Harness, file: &SettingsFile, key: &KeySpec, word: &str) {
    let path = &key.path.0;
    match drawn(settings, key).unwrap_or_else(|| panic!("{path} is not drawn")) {
        Drawn::Switch(switch) => {
            scroll_to(settings, ".settings-scroll", &switch);
            click(settings, &switch);
        }
        Drawn::Segments(segments) => {
            let at = words(key).iter().position(|w| w == word).unwrap_or(0) + 1;
            scroll_to(settings, ".settings-scroll", &segments);
            click(
                settings,
                &format!("{segments} > .ds-segmented-segment:nth-of-type({at})"),
            );
        }
        Drawn::Dots(dots) => {
            scroll_to(settings, ".settings-scroll", &dots);
            click(settings, &dot(&dots, key, word));
        }
        Drawn::PopUp(popup) => {
            scroll_to(settings, ".settings-scroll", &popup);
            click(settings, &popup);
            menu_item(settings, &said(key, word));
        }
    }
    until(settings, &format!("{path} is kept as {word:?}"), |_| {
        kept(file, key) == word
    });
    settings.advance(ms(200));
}

/// Whether `key`'s control says `word` is in force.
fn shows(settings: &Harness, key: &KeySpec, word: &str) -> bool {
    match drawn(settings, key) {
        Some(Drawn::Switch(switch)) => {
            let on = match keys::control_of(&key.kind) {
                keys::Control::Switch(pair) => pair.on == word,
                other => panic!("{} is drawn as a switch, not {other:?}", key.path.0),
            };
            settings.attr(&switch, "aria-checked") == Some(on.to_string())
        }
        Some(Drawn::Segments(segments)) => {
            let at = words(key).iter().position(|w| w == word).unwrap_or(0) + 1;
            settings
                .attr(
                    &format!("{segments} > .ds-segmented-segment:nth-of-type({at})"),
                    "aria-checked",
                )
                .as_deref()
                == Some("true")
        }
        Some(Drawn::Dots(dots)) => {
            settings
                .attr(&dot(&dots, key, word), "aria-checked")
                .as_deref()
                == Some("true")
        }
        Some(Drawn::PopUp(popup)) => settings
            .text_of(&popup)
            .is_some_and(|text| text.contains(&said(key, word))),
        None => false,
    }
}

/// Take every key of `page` through all its words, leaving each at its last word that is not the
/// default, and see that again in a Settings window opened afresh.
fn walk(page: &'static str) -> Vec<String> {
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let told = seen.clone();
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        let file = SettingsFile::in_dir(&window.dirs().config);
        let keys: Vec<KeySpec> = settings::schema()
            .key
            .into_iter()
            .filter(|key| !words(key).is_empty())
            .collect();
        let find = |path: &str| {
            keys.iter()
                .find(|key| key.path.0 == path)
                .unwrap_or_else(|| panic!("no key {path}"))
        };
        let mut left: Vec<(&KeySpec, String)> = Vec::new();
        window.in_settings(page, |settings| {
            for key in &keys {
                let path = key.path.0.as_str();
                let before = AFTER.iter().find(|(needs, ..)| *needs == path);
                if let Some((_, other, word)) = before {
                    let other = find(other);
                    if drawn(settings, other).is_some() && kept(&file, other) != *word {
                        choose(settings, &file, other, word);
                    }
                }
                if drawn(settings, key).is_none() {
                    continue;
                }
                let first = kept(&file, key);
                let mut last = first.clone();
                let others = words(key).into_iter().filter(|word| *word != first);
                for word in others.collect::<Vec<_>>() {
                    choose(settings, &file, key, &word);
                    last = word;
                }
                // And back, which is a choice like any other; then away again.
                choose(settings, &file, key, &first);
                choose(settings, &file, key, &last);
                assert!(shows(settings, key, &last), "{path} does not show {last:?}");
                left.push((key, last));
            }
        });
        // What another key's walk set for one to be drawn stands where that key's own walk left it.
        let standing: Vec<_> = left
            .iter()
            .map(|(key, _)| (*key, kept(&file, key)))
            .collect();
        window.in_settings(page, |settings| {
            for (key, word) in &standing {
                if drawn(settings, key).is_some() {
                    assert!(
                        shows(settings, key, word),
                        "{} forgot {word:?} when Settings was opened again",
                        key.path.0
                    );
                }
            }
        });
        told.lock()
            .expect("one thread at a time")
            .extend(left.into_iter().map(|(key, _)| key.path.0.clone()));
    });
    std::mem::take(&mut *seen.lock().expect("the walk is over"))
}

#[test]
fn every_choice_of_every_setting_is_kept_and_shown_again() {
    let walks: Vec<_> = PAGES
        .into_iter()
        .map(|page| std::thread::spawn(move || walk(page)))
        .collect();
    let mut walked: Vec<String> = walks
        .into_iter()
        .flat_map(|walk| {
            walk.join()
                .unwrap_or_else(|why| std::panic::resume_unwind(why))
        })
        .collect();
    walked.sort();
    let mut all: Vec<String> = settings::schema()
        .key
        .iter()
        .filter(|key| !words(key).is_empty() && !NOT_DRAWN.contains(&key.path.0.as_str()))
        .map(|key| key.path.0.clone())
        .collect();
    all.sort();
    assert_eq!(walked, all, "a setting with choices was not reached");
}
