//! The per-user watch's lock, and the desktop notifications that announce new mail.
//!
//! [`watching`] is whether this user's one `mailo watch` is running, and becoming it. [`notify`]
//! is where a notification goes once `crate::notify` has decided to raise it: the desktop's
//! service on Linux and Windows, and on macOS the banners the app posts, handed in through
//! `notify::banner::Posts`.
//!
//! The decisions stay in `mail-core` (`crate::notify`: which mail deserves a word, how many
//! words a burst gets, the [`Notifier`](mail_logic::notify::Notifier) seam the watch announces
//! through), so this crate depends on it and it never names this one.

mod lock;
pub mod notify;
pub mod watching;
