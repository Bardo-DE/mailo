//! The window's own controls, drawn from the UI kit's parts: the thread list's row and its
//! height, the pinned account tiles, a file's tile, the send pill, the link pill, the pull-down button, the
//! searchable pick list and the day and time picker. Each sheet is placed in the kit's cascade by [`crate::kit::KIT`].

pub mod file_tile;
pub mod hold_for;
pub mod link_pill;
pub mod pick_list;
pub mod pin_tile;
pub mod pin_tiles;
pub mod pull_down_button;
pub mod send_mood;
pub mod send_pill;
pub mod thread_height;
pub mod thread_row;
mod thread_row_hooks;
mod thread_row_star;
pub mod when_picker;
mod when_wheel;
