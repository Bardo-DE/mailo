//! Every integration test of `mail-app`, in one binary.
//!
//! Each `tests/*.rs` used to be a binary of its own, and each of them linked the whole
//! dependency graph again. A file here is a module, so a test's name gains its file's name
//! as a prefix: `cargo test -p mail-app --test app -- <file>::`.

// The helpers the tests share, declared once.
use mail_ui::testing::drive;
#[path = "../support/latency_inbox.rs"]
mod latency_inbox;
#[path = "../support/native.rs"]
mod native;
#[path = "../support/opening.rs"]
mod opening;
#[path = "../support/row_menu.rs"]
mod row_menu;
#[path = "../support/settle.rs"]
mod settle;
#[path = "../support/store.rs"]
mod store;
#[path = "../support/typing.rs"]
mod typing;

mod compose;
mod frame_budget;
mod lanes;
mod launcher;
mod native_add_account;
#[cfg(feature = "anyview")]
mod native_anyview;
mod native_damaged_settings;
mod native_desktop_appearance;
mod native_emoji;
mod native_fetch;
mod native_frame;
mod native_latency;
mod native_original;
mod native_peek;
mod native_preview;
mod native_spelling;
mod native_window;
mod searching;
mod snoozing;
