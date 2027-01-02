//! What a key press means in a mailo window, and the shortcuts mailo shows for it.
//!
//! mailo never reads which modifier is held. the UI kit's [`Keys`] turns a press into keymap's
//! `Action` in a `Context` (the window's keymap follows the system's own shortcut settings),
//! and this file is the three things mailo adds to that:
//!
//! - the actions mailo declares, with portable default chords written with `Primary` (⌘ on a Mac
//!   and on our desktop, Ctrl elsewhere): the single-key mail actions of [`DEFAULTS`]
//!   (`mail.next` is `j` and Down) and the chords of [`Own`] (`mail.search` is `Primary+K`,
//!   `mail.filter-unread` `Alt+Primary+U`).
//!   Standard actions are never declared: ⌘N is `StandardAction::New`, ⌘F `Find`, ⌘P `Print`,
//!   ⌘Z `Undo`, ⌘, `Settings`, ⌃⌘S `ToggleSidebar`, ⌘A `SelectAll`, ⌘⌫ `MoveToTrash` (Delete
//!   where the platform says so), ⌘B, ⌘I, ⌘U the editor's.
//!   ⌘1 to ⌘9 switch Spaces: `spaces::space_pressed` reads them.
//! - [`heard`], which names what a press asks of mailo. The keys the person chose in
//!   `keyboard.json` are keymap `Overrides` ([`overrides_of`]) that the launch lays over the
//!   keymap, so they are the keymap's own chords and nothing here looks at that file.
//! - the tips: [`tip`], [`tip_own`] and `Shortcut::standard`, which a control draws after its
//!   name through keymap's display, so a rebinding shows in the tip.
//!
//! A bare key is only an action outside a text field: keymap's `Context::TextEntry` keeps
//! typing keys for the field, which is what the old `typing` test was for.

use crate::keymap::{DEFAULTS, Keymap};
use crate::view::Shortcut;
use dioxus::prelude::{
    Code, Key, KeyboardEvent, ModifiersInteraction, try_consume_context, use_hook,
};
use keymap::keyboard_types::{Modifiers, NamedKey};
use keymap::{
    Action, AppAction, AppId, Chord, Context, DefaultChord, Key as ChordKey, OverrideEntry,
    Overrides, Platform, Registration, StandardAction,
};
use ui_components::base::command::{chord_of, resolve, shortcut_text_for};
use ui_components::prelude::{Keys, Shortcut as Tip, ShortcutKey, use_keys_provider};

/// mailo's name to keymap: the first part of every action id.
const APP: &str = "mail";

/// The id of each single-key action. Esc ([`Shortcut::Back`]) has none: it is not in the table
/// and cannot be given away.
const IDS: &[(Shortcut, &str)] = &[
    (Shortcut::Next, "mail.next"),
    (Shortcut::Previous, "mail.previous"),
    (Shortcut::ExtendNext, "mail.extend-next"),
    (Shortcut::ExtendPrevious, "mail.extend-previous"),
    (Shortcut::Archive, "mail.archive"),
    (Shortcut::Trash, "mail.trash"),
    (Shortcut::Spam, "mail.spam"),
    (Shortcut::ToggleStar, "mail.toggle-star"),
    (Shortcut::ToggleRead, "mail.toggle-read"),
    (Shortcut::TogglePin, "mail.toggle-pin"),
    (Shortcut::ToggleMute, "mail.toggle-mute"),
    (Shortcut::Reply, "mail.reply"),
    (Shortcut::ReplyAll, "mail.reply-all"),
    (Shortcut::Forward, "mail.forward"),
    (Shortcut::Compose, "mail.compose"),
    (Shortcut::Help, "mail.help"),
];

/// Chords an action has besides its keys in [`DEFAULTS`]: Shift with an arrow extends the
/// selection as Shift with its letter does.
pub(crate) const ALSO: &[(Shortcut, &str)] = &[
    (Shortcut::ExtendNext, "Shift+Down"),
    (Shortcut::ExtendPrevious, "Shift+Up"),
];

/// The actions that are a chord and not a bare key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Own {
    /// ⌘K: the search bar. In the composer's body it is Link, as it has always been there.
    Search,
    /// Strikethrough in the composer.
    Strikethrough,
    /// Inline code in the composer.
    Code,
    /// Send the message.
    Send,
    /// ⌥⌘C, as in Apple Mail: the composer's Cc row, drawn and given the keyboard.
    AddCc,
    /// ⌥⌘B, as in Apple Mail: the composer's Bcc row, the same way.
    AddBcc,
    /// Shift+Enter: the open conversation in a window of its own.
    OpenInWindow,
    /// ⇧⌘H, as in Apple Mail: the open conversation's newest message's header lines.
    ShowHeaders,
    /// ⌥⌘R: its whole source, the raw message. Apple Mail's ⌥⌘U is the list's Unread filter
    /// here, and ⌥⌘S is the same chord as strikethrough's on Windows.
    ViewSource,
    /// ⌘], as in Apple Mail: the composer's paragraphs indented, its list items nested.
    Indent,
    /// ⌘[: the composer's paragraphs outdented, its list items brought out.
    Outdent,
    /// ⌘', as in Apple Mail: the composer's paragraphs quoted a level more.
    QuoteMore,
    /// ⌥⌘': the composer's paragraphs quoted a level less.
    QuoteLess,
    /// ⌘{, as in Apple Mail: the composer's paragraphs aligned left.
    AlignLeft,
    /// ⌘|: centred.
    AlignCenter,
    /// ⌘}: aligned right.
    AlignRight,
    /// ⌘>: the composer's text a size bigger. Apple Mail's ⌘+ is the window's zoom in mailo, which
    /// the window's shell answers before the page hears it, so this is Google Docs' chord.
    TextBigger,
    /// ⌘<: a size smaller, for the same reason.
    TextSmaller,
    /// ⌥⌘U: the quick filter's Unread, on or off. Not ⇧⌘U, which is Mark as Unread in Apple
    /// Mail.
    FilterUnread,
}

/// Each [`Own`] action with its id and its default chords. `Primary` is ⌘ or Ctrl.
pub(crate) const OWN: &[(Own, &str, &[&str])] = &[
    (Own::Search, "mail.search", &["Primary+K"]),
    (
        Own::Strikethrough,
        "mail.strikethrough",
        &["Primary+Shift+S"],
    ),
    (Own::Code, "mail.code", &["Primary+E"]),
    (Own::Send, "mail.send", &["Primary+Enter"]),
    (Own::AddCc, "mail.add-cc", &["Alt+Primary+C"]),
    (Own::AddBcc, "mail.add-bcc", &["Alt+Primary+B"]),
    (Own::OpenInWindow, "mail.open-in-window", &["Shift+Enter"]),
    (Own::ShowHeaders, "mail.show-headers", &["Shift+Primary+H"]),
    (Own::ViewSource, "mail.view-source", &["Alt+Primary+R"]),
    (Own::Indent, "mail.indent", &["Primary+]"]),
    (Own::Outdent, "mail.outdent", &["Primary+["]),
    (Own::QuoteMore, "mail.quote-more", &["Primary+'"]),
    (Own::QuoteLess, "mail.quote-less", &["Alt+Primary+'"]),
    // A symbol Shift makes is declared as it is pressed, the symbol with Shift: the window hands
    // the key over with Shift applied.
    (Own::AlignLeft, "mail.align-left", &["Primary+Shift+{"]),
    (Own::AlignCenter, "mail.align-center", &["Primary+Shift+|"]),
    (Own::AlignRight, "mail.align-right", &["Primary+Shift+}"]),
    (Own::TextBigger, "mail.text-bigger", &["Primary+Shift+>"]),
    (Own::TextSmaller, "mail.text-smaller", &["Primary+Shift+<"]),
    (Own::FilterUnread, "mail.filter-unread", &["Alt+Primary+U"]),
];

/// What a key press asks of a mailo window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Heard {
    /// One of the mail actions: a key of [`DEFAULTS`], the person's own key for it, or Esc.
    Mail(Shortcut),
    /// A chord mailo declares.
    Own(Own),
    /// A standard action: the window answers the ones it offers and leaves the rest.
    Standard(StandardAction),
}

/// The id of a single-key action.
pub(crate) fn id_of(shortcut: Shortcut) -> Option<&'static str> {
    IDS.iter()
        .find(|(one, _)| *one == shortcut)
        .map(|(_, id)| *id)
}

/// The action a mailo id names, when it is a single-key one.
fn shortcut_of(action: &AppAction) -> Option<Shortcut> {
    IDS.iter()
        .find(|(_, id)| *id == action.id())
        .map(|(shortcut, _)| *shortcut)
}

/// The [`Own`] action a mailo id names.
fn own_of(action: &AppAction) -> Option<Own> {
    OWN.iter()
        .find(|(_, id, _)| *id == action.id())
        .map(|(own, _, _)| *own)
}

/// The keymap action of a single-key action.
fn app_action(shortcut: Shortcut) -> Option<AppAction> {
    id_of(shortcut).and_then(|id| AppAction::new(id).ok())
}

/// The keymap action of an [`Own`] action.
fn own_action(own: Own) -> Option<AppAction> {
    OWN.iter()
        .find(|(one, _, _)| *one == own)
        .and_then(|(_, id, _)| AppAction::new(id).ok())
}

/// `action`'s rows, one for each chord of `chords`.
fn rows(action: &str, chords: &[&str]) -> Vec<(AppAction, DefaultChord)> {
    let Ok(action) = AppAction::new(action) else {
        return Vec::new();
    };
    chords
        .iter()
        .filter_map(|chord| chord.parse::<DefaultChord>().ok())
        .map(|chord| (action.clone(), chord))
        .collect()
}

/// A key as the keymap writes it (`m`, `J` for Shift+J, ` `, `ArrowDown`, `F5`) as the keymap
/// key and whether Shift is part of it. `None` for a key with no keymap name.
fn key_of(key: &str) -> Option<(ChordKey, bool)> {
    let mut chars = key.chars();
    match (chars.next(), chars.next()) {
        (Some(' '), None) => Some((ChordKey::SPACE, false)),
        (Some(c), None) => Some((ChordKey::character(c), c.is_uppercase())),
        _ => {
            let named = match key {
                "Escape" => NamedKey::Escape,
                "Enter" => NamedKey::Enter,
                "Tab" => NamedKey::Tab,
                "Backspace" => NamedKey::Backspace,
                "Delete" => NamedKey::Delete,
                "Insert" => NamedKey::Insert,
                "Home" => NamedKey::Home,
                "End" => NamedKey::End,
                "PageUp" => NamedKey::PageUp,
                "PageDown" => NamedKey::PageDown,
                "ArrowUp" => NamedKey::ArrowUp,
                "ArrowDown" => NamedKey::ArrowDown,
                "ArrowLeft" => NamedKey::ArrowLeft,
                "ArrowRight" => NamedKey::ArrowRight,
                _ => {
                    let number = key.strip_prefix('F')?.parse().ok()?;
                    return Some((ChordKey::function(number)?, false));
                }
            };
            Some((ChordKey::Named(named), false))
        }
    }
}

/// The chord a key of the keymap is.
pub fn chord_of_key(key: &str) -> Option<Chord> {
    let (base, shifted) = key_of(key)?;
    let held = if shifted {
        Modifiers::SHIFT
    } else {
        Modifiers::empty()
    };
    Some(Chord::new(held, base))
}

/// The key of the keymap a chord is, the other way from [`chord_of_key`]: Shift with a letter is
/// the capital (`J`), Shift with a symbol is the symbol (`#`), as the keymap has always meant the
/// character. `None` for a chord the keymap cannot hold (Ctrl, Alt or Super held, or a key with no
/// name there).
pub fn key_of_chord(chord: &Chord) -> Option<String> {
    let held = chord.modifiers();
    let shifted = held == Modifiers::SHIFT;
    if !held.is_empty() && !shifted {
        return None;
    }
    match chord.key() {
        ChordKey::Char(c) if shifted && c.is_alphabetic() => Some(c.to_uppercase().collect()),
        ChordKey::Char(c) if shifted && c.is_alphanumeric() => None,
        ChordKey::Char(c) => Some(c.to_string()),
        ChordKey::Named(_) if shifted => None,
        ChordKey::Named(named) => {
            let name = match named {
                NamedKey::Escape => "Escape",
                NamedKey::Enter => "Enter",
                NamedKey::Tab => "Tab",
                NamedKey::Backspace => "Backspace",
                NamedKey::Delete => "Delete",
                NamedKey::Insert => "Insert",
                NamedKey::Home => "Home",
                NamedKey::End => "End",
                NamedKey::PageUp => "PageUp",
                NamedKey::PageDown => "PageDown",
                NamedKey::ArrowUp => "ArrowUp",
                NamedKey::ArrowDown => "ArrowDown",
                NamedKey::ArrowLeft => "ArrowLeft",
                NamedKey::ArrowRight => "ArrowRight",
                // A modifier tapped alone is no key of the keymap's: it is none of the F keys.
                _ => {
                    return (1..=24)
                        .find(|number| ChordKey::function(*number) == Some(chord.key()))
                        .map(|number| format!("F{number}"));
                }
            };
            Some(name.to_owned())
        }
    }
}

/// The chords a key of the keymap is declared as. A symbol (`#`, `!`) is typed with Shift on
/// some layouts and without it on others, and the key has always meant the character, so both
/// presses are the action's.
fn chords_of_key(key: &str) -> Vec<DefaultChord> {
    let Some(chord) = chord_of_key(key) else {
        return Vec::new();
    };
    let mut declared = vec![DefaultChord::from(chord)];
    let symbol = matches!(chord.key(), ChordKey::Char(c) if !c.is_alphanumeric());
    if symbol && chord.modifiers().is_empty() {
        let with_shift = Chord::new(Modifiers::SHIFT, chord.key());
        declared.push(DefaultChord::from(with_shift));
    }
    declared
}

/// The single-key actions, as declared: every key of [`DEFAULTS`] and [`ALSO`].
fn singles() -> Vec<(AppAction, DefaultChord)> {
    let mut rows_of = Vec::new();
    for (shortcut, keys) in DEFAULTS {
        let Some(action) = app_action(*shortcut) else {
            continue;
        };
        for key in *keys {
            for chord in chords_of_key(key) {
                rows_of.push((action.clone(), chord));
            }
        }
    }
    for (shortcut, chord) in ALSO {
        if let (Some(action), Ok(chord)) = (app_action(*shortcut), chord.parse::<DefaultChord>()) {
            rows_of.push((action, chord));
        }
    }
    rows_of
}

/// One registration's worth of actions: the rows of a group.
type Group = Vec<(AppAction, DefaultChord)>;

/// Everything mailo declares, in groups. The keymap takes one registration per app and refuses
/// it whole when one chord is taken (the system's own settings can give ⌘K to something, and a
/// platform's standard action can hold a key of [`DEFAULTS`]: Move to Trash is Delete in CUA), so
/// [`settle`] adds the groups one at a time and drops the group that is refused. Each chord is a
/// group of its own, so a clash costs that chord alone and the action keeps its other keys.
fn groups() -> Vec<Group> {
    singles()
        .into_iter()
        .chain(OWN.iter().flat_map(|(_, id, chords)| rows(id, chords)))
        .map(|row| vec![row])
        .collect()
}

/// The registration of `groups`: their actions, and the two standard actions whose chords mailo
/// takes for the composer's formatting, which it does not offer (it has no Save As, and Use
/// Selection for Find is not a thing in a mail window), so strikethrough is ⇧⌘S and code is ⌘E.
fn registration(app: &AppId, groups: &[Group]) -> Registration {
    groups.iter().flatten().fold(
        Registration::new(app)
            .forgo(StandardAction::SaveAs)
            .forgo(StandardAction::UseSelectionForFind),
        |registration, (action, chord)| registration.action(action.clone(), *chord),
    )
}

/// Adds [`groups`] one at a time through `register`, which takes the whole registration so far
/// and refuses it whole on a clash, keeping each group it accepts. What was refused is returned,
/// one conflict per dropped group.
fn settle<E: std::fmt::Display>(
    app: &AppId,
    mut register: impl FnMut(&Registration) -> Result<(), E>,
) -> Vec<String> {
    let mut taken: Vec<Group> = Vec::new();
    let mut refused = Vec::new();
    for group in groups() {
        taken.push(group);
        if let Err(conflict) = register(&registration(app, &taken)) {
            refused.push(conflict.to_string());
            taken.pop();
        }
    }
    refused
}

/// Registers what mailo declares on a keymap that is not a window's (the tests'), as a window
/// does; what was refused is returned.
#[cfg(test)]
pub(crate) fn register_on(map: &mut keymap::Keymap, app: &AppId) -> Vec<String> {
    settle(app, |registration| map.register_with(registration))
}

/// mailo's name as keymap takes it.
pub fn app_id() -> Option<AppId> {
    AppId::new(APP).ok()
}

/// The keys the person chose, as the changes to the keymap keymap lays over a platform's:
/// each changed action answers to its one key, and its defaults are gone. Nothing for an action
/// left as it ships.
pub(crate) fn overrides_of(user: &Keymap) -> Overrides {
    let entries = DEFAULTS
        .iter()
        .map(|(shortcut, _)| *shortcut)
        .filter(|shortcut| user.is_changed(*shortcut))
        .filter_map(|shortcut| {
            let action = Action::App(app_action(shortcut)?);
            let chords = user
                .keys(shortcut)
                .iter()
                .flat_map(|key| chords_of_key(key))
                .collect();
            Some(OverrideEntry {
                line: 0,
                action,
                chords,
            })
        });
    Overrides::from_entries(entries)
}

/// The window's keymap, made here because mailo's root sits above its `Ds`: the keymap is the
/// root context's `KeySource` (the system's own shortcut settings with the person's keys laid
/// over them; the platform's conventions without any), and the UI kit's `Ds` adopts the one already
/// provided. Call it first in the root of every window that reads keys, before anything
/// (`use_spaces`) that would take a default one.
pub fn use_window_keys() -> Keys {
    use_keys_provider()
}

/// [`use_window_keys`] with mailo's actions registered in it, once, at the first render. Call it
/// in the root of every window that answers keys.
pub fn use_registered() -> Keys {
    let keys = use_window_keys();
    use_hook(move || register(&keys));
    keys
}

/// Declare mailo's actions on `keys`, and say on the terminal which were refused and why. A
/// refused registration leaves the earlier one standing, so each group is tried on top of those
/// already taken.
fn register(keys: &Keys) {
    let Some(app) = app_id() else {
        return;
    };
    for conflict in settle(&app, |registration| keys.register(&app, registration)) {
        log::warn!("keys: {conflict}");
    }
}

/// What a key press asks of the window, if anything: `typing` is whether a text field has the
/// keyboard.
pub fn heard(keys: Keys, event: &KeyboardEvent, typing: bool) -> Option<Heard> {
    let key = match typing {
        true => event.key(),
        false => latin(event.key(), event.code(), event.modifiers()),
    };
    heard_key(keys, &key, event.modifiers(), typing)
}

/// `key` as a single-key action is matched on. Where nothing is typed, a key of a layout that
/// types another script (Zhuyin, Russian) is the letter or digit a US keyboard has there, or
/// none of the keymap's letters would be found while such a layout is on. A Latin layout's own
/// letter stays what it is.
fn latin(key: Key, code: Code, modifiers: Modifiers) -> Key {
    /// The last of Latin Extended-B.
    const LATIN_ENDS: char = '\u{24f}';
    /// Punctuation and currency signs, which Latin layouts type too (AltGr+E is €).
    const SIGNS: std::ops::RangeInclusive<char> = '\u{2000}'..='\u{20cf}';
    let other_script = matches!(&key, Key::Character(typed)
        if typed.chars().any(|c| c > LATIN_ENDS && !SIGNS.contains(&c)));
    if !other_script {
        return key;
    }
    let shifted = modifiers.shift();
    let name = code.to_string();
    match (name.strip_prefix("Key"), name.strip_prefix("Digit")) {
        (Some(letter), _) if shifted => Key::Character(letter.to_owned()),
        (Some(letter), _) => Key::Character(letter.to_lowercase()),
        (_, Some(digit)) if !shifted => Key::Character(digit.to_owned()),
        // Trash.
        _ if code == Code::Digit3 && shifted => Key::Character("#".to_owned()),
        // The list of shortcuts.
        _ if code == Code::Slash && shifted => Key::Character("?".to_owned()),
        _ => key,
    }
}

/// [`heard`] for a key and modifiers from any source (the composer's surface gives its own).
pub fn heard_key(keys: Keys, key: &Key, modifiers: Modifiers, typing: bool) -> Option<Heard> {
    keys.with_keymap(|chords| heard_in(chords, key, modifiers, typing))
}

/// Whether the press holds nothing but Shift: a key of the keymap's table is such a press, and
/// a chord (Ctrl, Alt or the command key held) never is.
fn is_plain(platform: Platform, key: &Key, modifiers: Modifiers) -> bool {
    chord_of(platform, key, modifiers)
        .is_some_and(|chord| chord.modifiers().difference(Modifiers::SHIFT).is_empty())
}

/// Whether the press is a chord of the platform (something besides Shift held), for the
/// Keyboard page, which refuses one as a key.
pub fn is_chord(keys: Keys, key: &Key, modifiers: Modifiers) -> bool {
    !is_plain(keys.platform(), key, modifiers)
}

/// What `key` with `modifiers` asks of a window whose keymap is `chords`.
///
/// Esc is always [`Shortcut::Back`], even while typing: closing what you are typing in is the one
/// thing a field cannot own.
pub(crate) fn heard_in(
    chords: &keymap::Keymap,
    key: &Key,
    modifiers: Modifiers,
    typing: bool,
) -> Option<Heard> {
    if *key == Key::Named(NamedKey::Escape) {
        return Some(Heard::Mail(Shortcut::Back));
    }
    let context = if typing {
        Context::TextEntry
    } else {
        Context::Normal
    };
    match resolve(chords, key, modifiers, context)? {
        Action::Standard(StandardAction::Cancel) => Some(Heard::Mail(Shortcut::Back)),
        Action::Standard(action) => Some(Heard::Standard(action)),
        Action::App(action) => match shortcut_of(&action) {
            Some(shortcut) => Some(Heard::Mail(shortcut)),
            None => own_of(&action).map(Heard::Own),
        },
    }
}

/// A chord as a tip draws it. Drawn by the UI kit through keymap's display, in the platform's own
/// order and words.
fn tip_of(chord: Chord) -> Option<Tip> {
    Tip::from_default_chord(DefaultChord::from(chord))
}

/// The tip of a single-key action: the chord the window resolves it from, so a key the person
/// chose is the one shown. `None` for Esc's action, a window with no keymap, and an action with
/// no chord.
pub fn tip(shortcut: Shortcut) -> Option<Tip> {
    let keys = try_consume_context::<Keys>()?;
    let action = app_action(shortcut)?;
    keys.chords_of(&Action::App(action))
        .first()
        .copied()
        .and_then(tip_of)
}

/// The hint beside a command that is a standard action: its first chord in `keymap`, in the
/// words of `keymap`'s platform (`Ctrl+N` on Windows, ⌘N on a Mac). Pure, for the rows that are
/// built without a runtime. `None` when the keymap binds the action to nothing.
pub fn hint_standard(keymap: &keymap::Keymap, action: StandardAction) -> Option<String> {
    shortcut_text_for(keymap, &Action::Standard(action))
}

/// [`hint_standard`] for one of mailo's chords.
pub fn hint_own(keymap: &keymap::Keymap, own: Own) -> Option<String> {
    shortcut_text_for(keymap, &Action::App(own_action(own)?))
}

/// The tip of one of mailo's chords, as the window's keymap has it now.
pub fn tip_own(own: Own) -> Option<Tip> {
    let keys = try_consume_context::<Keys>()?;
    let action = own_action(own)?;
    let live = keys.chords_of(&Action::App(action));
    live.first().copied().and_then(tip_of)
}

/// The tip of a standard action the window offers. the UI kit draws the chord the keymap really
/// binds it to.
pub fn tip_standard(action: StandardAction) -> Tip {
    Tip::standard(action)
}

/// Primary+Return, which opens what Peek shows in its own app (⌘↩ on a Mac, Ctrl+Return
/// elsewhere): a key of Peek, not an action of the keymap.
fn open_in_app() -> DefaultChord {
    DefaultChord::new(
        true,
        Chord::new(Modifiers::empty(), ChordKey::Named(NamedKey::Enter)),
    )
}

/// The tip of [`open_in_app`], in the platform's words.
pub fn open_in_app_tip() -> Option<Tip> {
    Tip::from_default_chord(open_in_app())
}

/// Whether a press is [`open_in_app`] on `keys`' platform.
pub fn is_open_in_app(keys: Keys, key: &Key, modifiers: Modifiers) -> bool {
    let platform = keys.platform();
    chord_of(platform, key, modifiers)
        .is_some_and(|chord| open_in_app().resolve(platform, Context::Normal) == Some(chord))
}

/// Esc, which closes: a key of the window and not an action of the keymap.
pub fn escape() -> Tip {
    Tip(vec![ShortcutKey::Escape])
}

#[cfg(test)]
mod tests;
