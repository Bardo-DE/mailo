//! Every integration test of the engines (`mail_core::runtime`) and the scheduler over them, in
//! one binary.
//!
//! These drive an `ImapEngine` (or the scheduler over it) against servers in this process: the
//! IMAP, POP3, SMTP, JMAP and Graph conversations end to end, through `mail_core::runtime`'s drivers. A file
//! here is a module, so a test's name gains its file's name as a prefix:
//! `cargo nextest run -p mail-core -E 'test(imap_end_to_end::)'`.

// The helpers the tests share, declared once.
mod fixture;
#[path = "../imap_fake/mod.rs"]
mod imap_fake;
#[path = "../jmap_fake/mod.rs"]
#[allow(
    dead_code,
    reason = "the fake is the `runtime` binary's too, which uses more of it than the drafts do here"
)]
mod jmap_fake;

mod draft_devices;
mod end_to_end;
mod folder_outbox;
mod graph_read;
mod graph_send;
mod imap_end_to_end;
mod large_messages;
mod queued_moves;
mod send_later;
mod sent_copy;
mod server_drafts;
mod server_search;
mod silent_server;
mod submission_end_to_end;
mod sync_slices;
mod tokens;
