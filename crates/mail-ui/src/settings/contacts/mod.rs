//! Contacts in the window: the book the composer suggests from (`mail_ui_kit::book`), and the book
//! in and out as vCard from ⌘K, and Settings › Contacts ([`page`]), which only draws and says what
//! the book answers. A person is edited from their name in mail, which is the reader's
//! (`mail_ui::reader::sender`). Which servers the book is kept in step with is set on the pane's
//! Address Books page ([`sync`]).

pub mod cards;
pub mod page;
pub mod sync;

pub use cards::{export_cards, import_cards};
