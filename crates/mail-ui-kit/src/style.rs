//! The classes the kit's parts draw with, as constants the compiler checks: one for each class of
//! `style/parts.css`, so a part cannot name one that has no rule, and a rule nothing draws is an
//! unused constant.

stylance::import_style!(pub(crate) css, "style/parts.css");

/// Classes a rule here names for what is drawn elsewhere, so they are not constants of the
/// drawing code: each bar of the window lays its own tools out over the shared rule.
const _: &[&str] = &[css::bar_tools];

/// The sheet itself. It is the first of the window's: a part's own rules come after it.
pub const PARTS: &str = include_str!("style/parts.css");

// What more than one part of the window draws, none of which may name another's sheet.
pub use css::{app, dim, pick_field, pick_time, reader_empty, sheet_actions, sheet_form, truncate};

/// The UI kit's classes that mailo's own elements wear to look like one of its parts.
pub(crate) mod worn {
    /// Cut short with an ellipsis where the text no longer fits.
    pub const TRUNCATE: &str = "ds-truncate";
    /// The pop-up button's face.
    pub const POPUP: &str = "ds-popup";
}
