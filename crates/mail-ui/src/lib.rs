//! mailo's window, drawn with the UI kit, over a [`mail_core::client::Client`] and nothing below it.
//!
//! This crate names no `mail-store`, and of `mail-core` only its client (`docs/mail-client.md`): what
//! the window shows of the mail it reads from the client as values, and what it changes it hands
//! the client as commands, so no frame can wait on the store and no part of the window can reach
//! one. Its tests seed a store as fixtures (dev-dependencies) and hand the window a client over it.
//!
//! [`ui`] is the window. Beside it is another program's ask to open a conversation ([`handoff`]).
//! What its parts are drawn from (the shell state, the hooks, motion, the menus and the controls
//! they share) is `mail-ui-kit`'s. The settings files it and the command line read, the words it
//! shows and the state it moves through without drawing are `mail-ui-model`'s. The seams with the platform that draw nothing, and
//! what is said of a finished import, export or push, are `mail-os`'s.

pub mod compose;
pub mod handoff;
pub mod list;
pub mod reader;
pub mod settings;
#[cfg(feature = "testing")]
pub mod testing;
pub mod ui;
