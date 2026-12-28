//! Every keyboard shortcut, by group, as the Keyboard Shortcuts sheet lists them. The mail keys
//! are read from the [`Keymap`] the Keyboard page of Settings lists, the person's own included,
//! and the chords from the keymap the window resolves a press with.

use crate::actions::{self, ALSO, Own};
use crate::keymap::{self, Keymap};
use crate::view::Shortcut;
use ::keymap::{Chord, Platform, StandardAction};
use mail_ui_model::copy::help;

/// One action and the keys that do it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub name: &'static str,
    pub keys: Vec<String>,
}

/// The rows under one heading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub title: &'static str,
    pub rows: Vec<Row>,
}

/// What one row is made from.
#[derive(Debug, Clone, Copy)]
enum Source {
    /// A key of the table, with a standard action that does the same.
    Mail(Shortcut, Option<StandardAction>),
    Own(Own),
    Standard(&'static str, StandardAction),
    /// Keys no keymap holds: Return opens the row the keys moved to, and Esc closes.
    Fixed(&'static str, &'static str),
}

/// What the sheet calls a chord of mailo's.
fn own_name(own: Own) -> &'static str {
    match own {
        Own::Search => help::SEARCH,
        Own::Strikethrough => help::STRIKETHROUGH,
        Own::Code => help::CODE,
        Own::Send => help::SEND,
        Own::AddCc => help::ADD_CC,
        Own::AddBcc => help::ADD_BCC,
        Own::OpenInWindow => help::OPEN_IN_WINDOW,
        Own::ShowHeaders => mail_ui_model::copy::menus::SHOW_ALL_HEADERS,
        Own::ViewSource => help::VIEW_SOURCE,
        Own::Indent => mail_ui_model::copy::menus::INDENT,
        Own::Outdent => mail_ui_model::copy::menus::OUTDENT,
        Own::QuoteMore => mail_ui_model::copy::menus::QUOTE_MORE,
        Own::QuoteLess => mail_ui_model::copy::menus::QUOTE_LESS,
        Own::AlignLeft => mail_ui_model::copy::menus::ALIGN_LEFT,
        Own::AlignCenter => mail_ui_model::copy::menus::ALIGN_CENTER,
        Own::AlignRight => mail_ui_model::copy::menus::ALIGN_RIGHT,
        Own::TextBigger => help::TEXT_BIGGER,
        Own::TextSmaller => help::TEXT_SMALLER,
        Own::FilterUnread => help::FILTER_UNREAD,
    }
}

const SHEET: &[(&str, &[Source])] = &[
    (
        help::CONVERSATIONS,
        &[
            Source::Mail(Shortcut::Next, None),
            Source::Mail(Shortcut::Previous, None),
            Source::Mail(Shortcut::ExtendNext, None),
            Source::Mail(Shortcut::ExtendPrevious, None),
            Source::Standard(help::SELECT_ALL, StandardAction::SelectAll),
            Source::Fixed(help::OPEN_CONVERSATION, "Enter"),
            Source::Own(Own::OpenInWindow),
        ],
    ),
    (
        help::ACTIONS,
        &[
            Source::Mail(Shortcut::Archive, None),
            Source::Mail(Shortcut::Trash, Some(StandardAction::MoveToTrash)),
            Source::Mail(Shortcut::Spam, None),
            Source::Mail(Shortcut::ToggleStar, None),
            Source::Mail(Shortcut::ToggleRead, None),
            Source::Mail(Shortcut::TogglePin, None),
            Source::Mail(Shortcut::ToggleMute, None),
            Source::Standard(help::UNDO, StandardAction::Undo),
        ],
    ),
    (
        help::WRITING,
        &[
            Source::Mail(Shortcut::Compose, Some(StandardAction::New)),
            Source::Mail(Shortcut::Reply, None),
            Source::Mail(Shortcut::ReplyAll, None),
            Source::Mail(Shortcut::Forward, None),
            Source::Own(Own::Send),
            Source::Own(Own::AddCc),
            Source::Own(Own::AddBcc),
        ],
    ),
    (
        help::FORMATTING,
        &[
            Source::Standard(help::BOLD, StandardAction::Bold),
            Source::Standard(help::ITALIC, StandardAction::Italic),
            Source::Standard(help::UNDERLINE, StandardAction::Underline),
            Source::Own(Own::Strikethrough),
            Source::Own(Own::Code),
            Source::Own(Own::TextBigger),
            Source::Own(Own::TextSmaller),
            Source::Own(Own::Indent),
            Source::Own(Own::Outdent),
            Source::Own(Own::QuoteMore),
            Source::Own(Own::QuoteLess),
            Source::Own(Own::AlignLeft),
            Source::Own(Own::AlignCenter),
            Source::Own(Own::AlignRight),
        ],
    ),
    (
        help::VIEWING,
        &[
            Source::Own(Own::Search),
            Source::Standard(help::FIND_IN_CONVERSATION, StandardAction::Find),
            Source::Standard(help::FIND_NEXT, StandardAction::FindNext),
            Source::Standard(help::FIND_PREVIOUS, StandardAction::FindPrevious),
            Source::Own(Own::FilterUnread),
            Source::Own(Own::ShowHeaders),
            Source::Own(Own::ViewSource),
            Source::Standard(help::ZOOM_IN, StandardAction::Bigger),
            Source::Standard(help::ZOOM_OUT, StandardAction::Smaller),
            Source::Standard(help::ZOOM_RESET, StandardAction::ActualSize),
            Source::Standard(mail_ui_model::copy::menus::PRINT, StandardAction::Print),
        ],
    ),
    (
        help::WINDOW,
        &[
            Source::Mail(Shortcut::Help, None),
            Source::Fixed(help::CLOSE, "Escape"),
            Source::Standard(
                mail_ui_model::copy::menus::SETTINGS,
                StandardAction::Settings,
            ),
            Source::Standard(
                mail_ui_model::copy::menus::HIDE_SIDEBAR,
                StandardAction::ToggleSidebar,
            ),
        ],
    ),
];

/// The actions a person can give a key, under the sheet's headings, in its order.
pub fn changeable() -> Vec<(&'static str, Vec<Shortcut>)> {
    SHEET
        .iter()
        .filter_map(|(title, rows)| {
            let actions: Vec<Shortcut> = rows
                .iter()
                .filter_map(|from| match from {
                    Source::Mail(action, _) => Some(*action),
                    Source::Own(_) | Source::Standard(..) | Source::Fixed(..) => None,
                })
                .collect();
            (!actions.is_empty()).then_some((*title, actions))
        })
        .collect()
}

/// A key as the keymap names it, written as `platform` writes a chord, as every other row is.
fn written(key: &str, platform: Platform) -> String {
    actions::chord_of_key(key).map_or_else(
        // A key with no chord is named in words.
        || keymap::spoken(key),
        |chord| chord.display(platform),
    )
}

/// The keys of the table's `action` as `map` has them.
fn mail_keys(map: &Keymap, action: Shortcut, platform: Platform) -> Vec<String> {
    let mut keys: Vec<String> = map
        .keys(action)
        .iter()
        .map(|key| written(key, platform))
        .collect();
    // The chords declared beside the table's keys go when the person gives the action its own.
    if !map.is_changed(action) {
        keys.extend(
            ALSO.iter()
                .filter(|(one, _)| *one == action)
                // Ours, and each is read by the test below.
                .filter_map(|(_, chord)| chord.parse::<Chord>().ok())
                .map(|chord| chord.display(platform)),
        );
    }
    keys
}

/// The sheet: every group, with the person's keys (`map`) and the window's chords (`chords`) on
/// `platform`. An action no key does is left out.
pub fn groups(map: &Keymap, chords: &::keymap::Keymap, platform: Platform) -> Vec<Group> {
    let mut groups: Vec<Group> = SHEET
        .iter()
        .map(|(title, rows)| Group {
            title,
            rows: rows
                .iter()
                .filter_map(|from| row(*from, map, chords, platform))
                .collect(),
        })
        .collect();
    if let Some(window) = groups.last_mut() {
        window.rows.push(Row {
            name: help::SWITCH_SPACE,
            keys: vec![help::space_keys(platform == Platform::MacOs).to_owned()],
        });
    }
    groups
}

fn row(from: Source, map: &Keymap, chords: &::keymap::Keymap, platform: Platform) -> Option<Row> {
    let (name, keys) = match from {
        Source::Mail(action, also) => {
            let mut keys = mail_keys(map, action, platform);
            let standard = also.and_then(|action| actions::hint_standard(chords, action));
            // The same key said once: Delete is both, where the platform's Move to Trash is it.
            keys.extend(standard.filter(|one| !keys.contains(one)));
            (keymap::name(action), keys)
        }
        Source::Own(own) => (
            own_name(own),
            actions::hint_own(chords, own).into_iter().collect(),
        ),
        Source::Standard(name, action) => (
            name,
            actions::hint_standard(chords, action).into_iter().collect(),
        ),
        Source::Fixed(name, key) => (name, vec![written(key, platform)]),
    };
    (!keys.is_empty()).then_some(Row { name, keys })
}

/// `groups` narrowed to the rows whose name or a key holds `typed`, in any case. A group left
/// with no rows is left out.
pub fn narrowed(groups: Vec<Group>, typed: &str) -> Vec<Group> {
    let typed = typed.trim().to_lowercase();
    if typed.is_empty() {
        return groups;
    }
    groups
        .into_iter()
        .filter_map(|group| {
            let rows: Vec<Row> = group
                .rows
                .into_iter()
                .filter(|row| {
                    row.name.to_lowercase().contains(&typed)
                        || row.keys.iter().any(|key| key.to_lowercase() == typed)
                })
                .collect();
            (!rows.is_empty()).then_some(Group { rows, ..group })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keymap::{DEFAULTS, bind};
    use ::keymap::Key as ChordKey;
    use ::keymap::keyboard_types::{Modifiers, NamedKey};

    /// Every key of the table and every chord of mailo's has a row.
    #[test]
    fn nothing_declared_is_missing_from_the_sheet() {
        let rows: Vec<Source> = SHEET
            .iter()
            .flat_map(|(_, rows)| rows.iter().copied())
            .collect();
        for (action, _) in DEFAULTS {
            assert!(
                rows.iter()
                    .any(|row| matches!(row, Source::Mail(one, _) if one == action)),
                "{action:?}"
            );
        }
        for (own, _, _) in actions::OWN {
            assert!(
                rows.iter()
                    .any(|row| matches!(row, Source::Own(one) if one == own)),
                "{own:?}"
            );
        }
    }

    #[test]
    fn a_key_the_person_chose_is_the_one_listed() {
        let map = bind(&Keymap::default(), Shortcut::Archive, "x").expect("x is free");
        assert_eq!(mail_keys(&map, Shortcut::Archive, Platform::Windows), ["X"]);
    }

    /// Shift is written one way down the whole sheet, and every declared chord can be read.
    #[test]
    fn a_shifted_key_is_written_as_the_platforms_chords_are() {
        let map = Keymap::default();
        for platform in [Platform::MacOs, Platform::Windows] {
            let shifted = |key| Chord::new(Modifiers::SHIFT, key).display(platform);
            assert_eq!(
                mail_keys(&map, Shortcut::ExtendNext, platform),
                [
                    shifted(ChordKey::character('j')),
                    shifted(ChordKey::Named(NamedKey::ArrowDown)),
                ]
            );
        }
    }

    #[test]
    fn typing_narrows_by_name_or_key() {
        let group = |title, names: &[&'static str]| Group {
            title,
            rows: names
                .iter()
                .map(|name| Row {
                    name,
                    keys: vec!["E".to_owned()],
                })
                .collect(),
        };
        let all = vec![group("a", &["Archive", "Reply"]), group("b", &["Print"])];
        assert_eq!(narrowed(all.clone(), "arch"), [group("a", &["Archive"])]);
        assert_eq!(narrowed(all.clone(), "e"), all);
        assert_eq!(narrowed(all, "zzz"), []);
    }
}
