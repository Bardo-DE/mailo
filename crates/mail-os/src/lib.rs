//! mailo's seams with the operating system, which draw nothing: the launcher's unread count
//! ([`launcher`]), the handing of an ask to the window that is running ([`handoff`]), the login item that checks mail while mailo is quit ([`login_item`]), the
//! system's mail-link handler ([`mail_handler`]), another Profile's window ([`profile_window`]), the desktop's notification service ([`desktop`]), the fonts installed ([`fonts`]), the system's name and version ([`system`]), a newer mailo put in place of this one ([`update`]) and what an operation says of itself ([`said`]), and the process's one runtime, environment and Profile with the `mail-core` handle built over them ([`process`]).
//!
//! This crate names no dioxus, no the UI kit and no `mail-ui`: the window draws over these seams and
//! the command line prints through them, and neither names the other.

pub mod desktop;
pub mod fonts;
pub mod handoff;
pub mod launcher;
pub mod login_item;
pub mod mail_handler;
pub mod process;
pub mod profile_window;
pub mod said;
pub mod system;
pub mod update;
