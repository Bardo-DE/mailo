//! `mailo`, the application: a window and a command line over one store.
//!
//! The two front-ends sit side by side. `mail_ui::ui` is the window, drawn with the UI kit over
//! the one client; [`cli`] is the terminal. Neither names the other: what they share is
//! `mail_core`, which has no window and no terminal in it (`scripts/check-boundary.sh` and
//! `scripts/check-source.sh` hold both lines). [`intents`] is a third face, with neither: what the desktop's intent router asks of
//! mailo over D-Bus. This crate is the process over the three: the `mailo` binary (`main.rs`) is
//! the router between them, [`intents::process`] is where it answers `mailo intents`, and [`window`] opens
//! the window with what only the program makes: the client over the store, reaching servers as
//! [`edge`] says.

pub mod background;
pub mod cli;
pub mod edge;
pub mod intents;
pub mod reach;
pub mod watch;
pub mod window;
