//! The Settings window as the shell hands it over: `crate::settings` draws every page but one,
//! and the shell fills what it cannot draw itself, the Signatures page (written in the composer's
//! body) and the window's stylesheet.

use super::signatures::Signatures;
use super::style::STYLE;
use crate::settings::window::{self, Slots};
use dioxus::prelude::*;

pub(in crate::ui) use crate::settings::window::{AccountSeams, use_settings_opened};

fn use_slots() -> Slots {
    let signatures = use_callback(|shell| rsx! { Signatures { shell } });
    Slots {
        signatures,
        style: *STYLE,
    }
}

/// The window as the UI kit opens it, with the desktop's settings and mailo's own watched.
pub(in crate::ui) fn settings_window() -> Element {
    window::settings_window_with(use_slots())
}

/// The window as a test drives it, without the watches on the settings directory, over the
/// dictionaries the test brings.
pub fn settings_root() -> Element {
    crate::compose::composer::use_test_dictionaries();
    window::settings_root_with(use_slots())
}
