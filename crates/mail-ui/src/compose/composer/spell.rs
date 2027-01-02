//! Spelling in the body: which checker the window's composer asks, whether it asks at all, and
//! what the settings say about the dictionaries.
//!
//! the UI kit does the checking, the marks and the menu (`EditSurface`'s `spell`, `caret` and
//! `on_replace`); `surface.rs` hands it those. The checker is the `SpellService` `ui_blitz`
//! provides: the system's own checker on macOS and Windows, its Hunspell dictionaries elsewhere. A test hands the
//! window [`Dictionaries`] instead, and the window checks against those, so no test reads the
//! system's dictionaries or writes the user's learned words.

use dioxus::prelude::*;
use ui_blitz::spell::SpellConfig;
use ui_components::spell::lang::{Lang, Spell};

use crate::compose::spelling::Setting;

/// Dictionaries to check against in place of the system's, and the languages a draft is
/// checked in: a root context, for a test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dictionaries {
    pub config: SpellConfig,
    pub languages: Vec<Lang>,
}

/// Provide the checker over [`Dictionaries`] when the window was handed them. Called once, at
/// the top of the app; without them the checker `ui_blitz` provides at launch stands.
pub fn use_test_dictionaries() {
    if let Some(Dictionaries { config, languages }) = try_consume_context::<Dictionaries>() {
        // The call provides the checker as a context; the handle it returns is not needed.
        drop(ui_blitz::spell::provide_with(config, languages));
    }
}

/// The surface's `spell` for the user's setting: each paragraph in the language the checker finds
/// it is written in, since a draft carries no language of its own.
pub(super) fn spell_of(setting: Setting) -> Spell {
    match setting {
        Setting::On => Spell::On { lang: None },
        Setting::Off => Spell::Off,
    }
}
