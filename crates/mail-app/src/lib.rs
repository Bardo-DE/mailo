//! `mailo`, the application: a window and a command line over one store.
//!
//! The two front-ends sit side by side. `mail_ui::ui` is the window, drawn with the UI kit over
//! the one client; [`cli`] is the terminal. Neither names the other: what they share is
//! `mail_core`, which has no window and no terminal in it (`scripts/check-boundary.sh` and
//! `scripts/check-source.sh` hold both lines). This crate is the
//! process over the two: the `mailo` binary (`main.rs`) is where they meet, and [`window`] opens
//! the window with what only the program makes: the client over the store, reaching servers as
//! [`edge`] says.

pub mod background;
pub mod cli;
pub mod edge;
pub mod reach;
pub mod startup;
pub mod watch;
pub mod window;
