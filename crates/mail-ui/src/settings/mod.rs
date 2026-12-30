//! Settings: the window of pages (an account's: Account, Signatures, Rules and Vacation Reply; and
//! mailo's: General, Contacts, Spaces, Profiles, Composing, Viewing, Notifications, Privacy, Junk
//! Mail and Keyboard), and the parts only it draws: the rules and the vacation reply, the address book's page, the keyboard's page and the
//! default mail program's row and question.
//!
//! It sits beside the window's other parts and below the window: it names `mail-ui-kit` and the
//! words of `mail-ui-model`, and no other part. What it needs the window to hand it (the
//! Signatures page, which is written in the composer's body, and the window's stylesheet) it is
//! given as props ([`window::Slots`]). Like `mail-ui` it names no `mail-store`, and of
//! `mail-core` only its client.

pub mod contacts;
pub mod default_mail;
pub mod field;
pub mod keyboard;
pub(crate) mod refused;
pub mod rules;
pub(crate) mod unsaved;
pub mod window;

/// The Settings window's rules, its pages' with them. Layout only; the window lays its own sheet
/// out around it (`mail-ui`'s `style`).
pub const STYLE: &str = include_str!("style/settings.css");
stylance::import_style!(pub(crate) css, "style/settings.css");

/// Classes a rule here names for what is drawn elsewhere, so they are not constants of the
/// drawing code: the composer's body, in a signature's page.
const _: &[&str] = &[css::c_body];
