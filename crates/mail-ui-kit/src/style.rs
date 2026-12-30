//! The classes the kit's parts draw with, as constants the compiler checks: one for each class of
//! `style/parts.css`, so a part cannot name one that has no rule, and a rule nothing draws is an
//! unused constant.

stylance::import_style!(pub(crate) css, "style/parts.css");

/// The sheet itself. It is the first of the window's: a part's own rules come after it.
pub const PARTS: &str = include_str!("style/parts.css");

// What more than one part of the window draws, none of which may name another's sheet.
pub use css::{
    app, banner_inset, bar_tools, dim, head_row, on_page, pick_field, popover_form, quiet_line,
    reader_empty, sheet_actions, sheet_form, text_sheet, truncate,
};

/// The UI kit's classes a rule here names.
const _: &[&str] = &[
    css::ds_button,
    css::ds_text_field,
    css::ds_row,
    css::ds_row_words,
    css::ds_row_title,
    css::ds_row_detail,
    css::ds_inline_banner,
    css::ds_menu_image,
];

/// The UI kit's classes that mailo's own elements wear to look like one of its parts.
pub(crate) mod worn {
    /// Cut short with an ellipsis where the text no longer fits.
    pub const TRUNCATE: &str = "ds-truncate";
    /// The pop-up button's face.
    pub const POPUP: &str = "ds-popup";
}
