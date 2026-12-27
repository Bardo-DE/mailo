//! The face of an account's tile, the same in the sidebar and in Settings: its letter on its
//! colour, its provider's mark, and the words that name it.

use crate::common::hex_colour;
use crate::provider_chip::{MarkAt, mark_of, mark_style};
use crate::widgets::pin_tile::PinFace;
use mail_core::client::provider::Provider;
use mail_ui_model::copy;
use ui_components::components::content::provider_mark::{MarkProvider, MarkStyle};

/// The tile of the account called `name`, with `hint` over it, on `via` (`None` for local folders,
/// which are on no provider and wear the UI kit's folder mark), and how its mark is drawn.
pub fn account_face(
    name: &str,
    hint: &str,
    via: Option<Provider>,
    paused: bool,
) -> (PinFace, MarkStyle) {
    let (provider, mark) = match via {
        Some(via) => (mark_of(via), mark_style(via, MarkAt::Tile)),
        None => (MarkProvider::Local, MarkStyle::Letter),
    };
    let face = PinFace::Account {
        initial: initial(name),
        colour: hex_colour(&colour_of(name)),
        provider,
        address: said_of(name, paused),
        hint: said_of(hint, paused),
    };
    (face, mark)
}

/// An account's colour: the UI kit's person hue for its name, the one its avatar has everywhere.
pub fn colour_of(name: &str) -> String {
    crate::avatar::avatar_color(name)
}

/// The first character of `name`, upper-cased, or `?` for an empty name.
pub fn initial(name: &str) -> char {
    name.chars()
        .next()
        .and_then(|ch| ch.to_uppercase().next())
        .unwrap_or('?')
}

/// A tile's words for its account, which say it too while the person has it paused.
fn said_of(name: &str, paused: bool) -> String {
    if paused {
        copy::tooltips::paused_account(name)
    } else {
        name.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::said_of;

    #[test]
    fn a_paused_account_s_tile_says_so() {
        assert_eq!(said_of("a@example.test", false), "a@example.test");
        assert_eq!(
            said_of("a@example.test", true),
            "a@example.test \u{b7} Syncing is paused"
        );
    }
}
