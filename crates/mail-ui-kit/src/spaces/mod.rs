//! The parts that draw the Spaces and switch between them: the handle a window drives them with
//! ([`use_spaces`]), the keys, the sidebar's head and foot, a Space's menu, and the colour
//! swatches of its page. What a Space holds that is mail's, and how the list is stored, is
//! [`crate::space`]; the list itself is the UI kit's (`style::space::list`).

mod asker;
mod chord;
pub mod colour;
mod controller;
mod delete;
mod dot;
mod foot;
mod head;
mod menu;
mod name;
mod open_menu;

pub use asker::Asker;
pub use chord::space_pressed;
pub use controller::{SpacesHandle, use_spaces};
pub use foot::SpacesFoot;
pub use head::SpaceHead;
pub use menu::SpaceMenu;
pub use open_menu::{OpenMenu, Showing};
pub use ui_components::style::space::list::{SlideIn, Switched};

stylance::import_style!(css, "spaces.css");

// The UI kit's slider, as it sits in Custom's popover.
const _: &[&str] = &[css::ds_slider];

#[cfg(test)]
mod tests;
