//! The window's end of handing a conversation to the mailo that is already running: the name it
//! claims and the queue of asks it reads, on the thread that draws (`ui::handoff::use_handoff`).
//!
//! The running window claims its name ([`mail_os::handoff::name_of`]) on the session bus and
//! answers `org.freedesktop.Application`: `Open(uris, platform_data)` with `mailo:thread/<id>` for a
//! conversation, `mailo:inbox/<account>` for an account's inbox (a summary banner's click),
//! `mailo:activate` (or `Activate`) for the window itself. An `Open` carries the click's
//! activation token in `platform_data["activation-token"]`; the window opens the conversation
//! where the person is already reading and raises itself with the token
//! (`ui_blitz::WindowHandle::focus_with_token`), which on Wayland is how a compositor lets a
//! window that exists take the keyboard. A token is good once, so only the first ask of a call has
//! it.
//!
//! The other end, [`mail_os::handoff::deliver`], is the client's, and what an ask is is
//! [`mail_ui_model::ask`]'s: both are below the window, so `mailo open` and the intents can hand
//! an ask over without it.
//!
//! macOS has no session bus and listens on a Unix socket instead (`macos.rs`); Windows has
//! neither: nothing is served.

#[cfg(not(any(target_os = "macos", windows)))]
mod bus;
#[cfg(not(any(target_os = "macos", windows)))]
pub use bus::{Reading, Requests, serve};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{Reading, Requests, hear_reopen, serve};

#[cfg(windows)]
mod none;
#[cfg(windows)]
pub use none::{Requests, serve};
