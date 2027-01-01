//! Every integration test of `mail-core`, in one binary.
//!
//! Each `tests/*.rs` used to be a binary of its own, and each of them linked the whole
//! dependency graph again. A file here is a module, so a test's name gains its file's name
//! as a prefix: `cargo test -p mail-core --test core -- <file>::`.

#[path = "../imap_fake/mod.rs"]
mod imap_fake;
mod support;

mod accounts_read;
mod arrival;
mod arrival_fold;
mod attachment_words;
mod attachments;
mod blocking;
mod direct_sign_in;
mod fetch_body;
mod folder_sync;
mod graph_push;
mod jmap_arrival;
mod leaving;
mod list_mail;
mod live_discover;
mod live_presets;
mod live_watch;
mod no_hidden_runtime;
mod notifications;
mod offline_sync;
mod one_clock;
mod reply_identity;
mod reply_modes;
mod reread;
mod search_scale;
mod seed_live;
mod sender_standing;
mod sender_trust;
mod sending;
mod sign_in_check;
mod sync_path;
