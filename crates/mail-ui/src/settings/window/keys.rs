//! A settings schema's keys drawn as rows, the way the desktop's Settings app draws them:
//! one row per key, and the control a key's kind gets (the UI kit design/22 section 9.1). Nothing here knows a key by name, so it can move to the UI kit's proposed shared
//! `SettingsPage` whole; the values are the caller's (`value_of`, `settings::with_value`), and a change is
//! handed back as the new value.

use dioxus::prelude::*;
use settings_types::schema::{KeyKind, KeySpec};
use ui_components::components::controls::segmented::Tracking;
use ui_components::components::fields::field_row::FieldRow;
use ui_components::components::menus::item::item::MenuItem;
use ui_components::components::menus::pop_up_button::PopUpButton;
use ui_components::prelude::*;
use ui_components::root::common::Common;

/// Words that are the off side of a pair (the settings schema's two-word switch rule).
const OFF_WORDS: [&str; 5] = ["off", "hide", "never", "none", "nothing"];

/// Pairs that are a switch though neither word is off: (on, off).
const ON_OFF_PAIRS: [(&str, &str); 3] = [
    ("natural", "traditional"),
    ("reduced", "standard"),
    ("before", "after"),
];

/// A two-word key that is a switch: which word is on and which off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pair {
    pub on: String,
    pub off: String,
}

impl Pair {
    /// The switch `words` make, or `None` when they are a choice between two things.
    pub fn of(words: &[String; 2]) -> Option<Pair> {
        let [first, second] = words;
        let pair = |on: &String, off: &String| Pair {
            on: on.clone(),
            off: off.clone(),
        };
        let off = |word: &String| OFF_WORDS.contains(&word.as_str());
        match (off(first), off(second)) {
            (false, true) => return Some(pair(first, second)),
            (true, false) => return Some(pair(second, first)),
            (true, true) => return None,
            (false, false) => {}
        }
        ON_OFF_PAIRS
            .iter()
            .find_map(|(on, off)| match (first.as_str(), second.as_str()) {
                (a, b) if (a, b) == (*on, *off) => Some(pair(first, second)),
                (a, b) if (a, b) == (*off, *on) => Some(pair(second, first)),
                _ => None,
            })
    }
}

/// The control a key gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Control {
    Switch(Pair),
    /// Two short choices, side by side.
    Segments(Vec<String>),
    /// Three or more choices, or a menu: a pop-up button showing the chosen one, as the Mac
    /// draws any choice whose segments would squeeze the row's label.
    PopUp(Vec<String>),
    /// A kind this sheet does not draw yet: the value, read-only.
    Shown,
}

/// What draws `kind`.
pub fn control_of(kind: &KeyKind) -> Control {
    match kind {
        KeyKind::Segmented { variants } => match variants.as_slice() {
            [first, second] => Pair::of(&[first.clone(), second.clone()])
                .map(Control::Switch)
                .unwrap_or_else(|| choice(variants.clone())),
            _ => choice(variants.clone()),
        },
        KeyKind::Menu { variants } => Control::PopUp(variants.clone()),
        // mailo's settings declare no `bool` key.
        KeyKind::Toggle
        | KeyKind::Fixed { .. }
        | KeyKind::Bounded { .. }
        | KeyKind::Text
        | KeyKind::Colour
        | KeyKind::Shortcut
        | KeyKind::List(_)
        | KeyKind::Rows { .. }
        | KeyKind::Provided { .. }
        | KeyKind::Live { .. } => Control::Shown,
    }
}

/// The control for a choice between `words`: segments for two, a pop-up for more.
fn choice(words: Vec<String>) -> Control {
    match words.len() {
        0..=2 => Control::Segments(words),
        _ => Control::PopUp(words),
    }
}

/// A stored word as a person reads it: the schema's label when it has one, else the word with
/// its first letter capitalised and underscores as spaces.
pub fn word_label(key: &KeySpec, word: &str) -> String {
    if let Some(label) = key.labels.of(word) {
        return label.to_owned();
    }
    let spaced = word.replace('_', " ");
    let mut chars = spaced.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// A value this sheet shows without a control to change it: a number in its unit (`125%`),
/// anything else as it is written.
pub fn shown(kind: &KeyKind, value: &toml::Value) -> String {
    match (kind, value) {
        (
            KeyKind::Bounded {
                unit: Some(unit), ..
            },
            toml::Value::Integer(n),
        ) => format!("{n}{unit}"),
        _ => value.to_string(),
    }
}

/// The value at `path` (`domain.key`) in `values`, else the key's default.
pub fn value_of(values: &toml::Value, key: &KeySpec) -> toml::Value {
    key.path
        .0
        .split('.')
        .try_fold(values, |at, part| at.get(part))
        .cloned()
        .unwrap_or_else(|| key.default.clone())
}

/// A key's row: its label, its help when the schema gives one, and its control.
#[component]
pub fn KeyRow(
    spec: KeySpec,
    value: toml::Value,
    onedit: EventHandler<(String, toml::Value)>,
) -> Element {
    let label = spec.label.0.clone();
    let help = (!spec.help.0.is_empty()).then(|| TextLine::from(spec.help.0.clone()));
    let path = spec.path.0.clone();
    let current = value.as_str().unwrap_or_default().to_owned();
    let control = match control_of(&spec.kind) {
        Control::Switch(pair) => {
            let on = current == pair.on;
            rsx! {
                Toggle {
                    label: label.clone(),
                    value: if on { Check::On } else { Check::Off },
                    onchange: move |next| {
                        let word = match next {
                            Check::On => pair.on.clone(),
                            Check::Off | Check::Mixed => pair.off.clone(),
                        };
                        onedit.call((path.clone(), toml::Value::String(word)));
                    },
                }
            }
        }
        Control::Segments(words) => {
            let choices = Choice::pairs(
                words
                    .iter()
                    .map(|word| (word.clone(), word_label(&spec, word))),
            );
            rsx! {
                SegmentedControl::<String> {
                    label: label.clone(),
                    choices,
                    tracking: Tracking::SelectOne(current.clone()),
                    onchange: move |word: String| onedit.call((path.clone(), toml::Value::String(word))),
                }
            }
        }
        Control::PopUp(words) => {
            let items = words
                .iter()
                .map(|word| MenuItem::new(word.clone(), word_label(&spec, word)))
                .collect::<Vec<_>>();
            rsx! {
                PopUpButton::<String> {
                    items,
                    value: Some(current.clone()),
                    common: Common { aria_label: Some(label.clone()), ..Common::default() },
                    onpick: move |word: String| onedit.call((path.clone(), toml::Value::String(word))),
                }
            }
        }
        Control::Shown => rsx! { Label { text: shown(&spec.kind, &value) } },
    };
    rsx! {
        FieldRow { label: TextLine::from(label.clone()), help, {control} }
    }
}

#[cfg(test)]
#[path = "keys_tests.rs"]
mod tests;
