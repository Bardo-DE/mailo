//! mailo's seams with the operating system, which draw nothing: the launcher's unread count
//! ([`launcher`]), the desktop's search of mail ([`desktop_search`]), the handing of an ask to the window that is running ([`handoff`]), the login item that checks mail while mailo is quit ([`login_item`]), the
//! system's mail-link handler ([`mail_handler`]), the desktop's notification service ([`desktop`]), the fonts installed ([`fonts`]), how the system would have windows look ([`preferences`]), a newer mailo put in place of this one ([`update`]) and what an operation says of itself ([`said`]), and the process's one runtime, environment and Profile with the `mail-core` handle built over them ([`process`]).
//!
//! This crate names no dioxus, no the UI kit and no `mail-ui`: the window draws over these seams and
//! the command line prints through them, and neither names the other.

pub mod desktop;
pub mod desktop_search;
pub mod fonts;
pub mod handoff;
pub mod launcher;
pub mod login_item;
pub mod mail_handler;
pub mod preferences;
pub mod process;
pub mod said;
#[cfg(all(any(test, feature = "testing"), not(any(target_os = "macos", windows))))]
pub mod testing;
pub mod update;
