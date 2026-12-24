//! The key that switches Spaces: the platform's primary modifier and a digit, 1 to 9 (⌘1 to ⌘9 on a
//! Mac, Ctrl elsewhere).

use dioxus::prelude::{Key, Modifiers};
use keymap::{Context, Key as ChordKey, Platform, SpaceNumber};
use ui_components::base::command::chord_of;
use ui_components::base::vocab::{Shortcut, ShortcutKey};

/// The Space a key press asks for on `platform`: a digit 1 to 9 with the primary modifier held and
/// nothing else.
pub fn space_pressed(platform: Platform, key: &Key, modifiers: Modifiers) -> Option<SpaceNumber> {
    let chord = chord_of(platform, key, modifiers)?;
    if chord.modifiers() != platform.primary(Context::Normal) {
        return None;
    }
    let ChordKey::Char(digit) = chord.key() else {
        return None;
    };
    let digit = u8::try_from(digit.to_digit(10)?).ok()?; // At most 9, so it always fits.
    SpaceNumber::new(digit)
}

/// The hint beside the dot at `index` (from zero): `⌘1`, drawn per platform by whoever draws it.
/// None past the ninth.
pub(super) fn space_shortcut(index: usize) -> Shortcut {
    ('1'..='9')
        .nth(index)
        .map_or_else(Shortcut::default, |digit| {
            Shortcut(vec![ShortcutKey::Super, ShortcutKey::Char(digit)])
        })
}
