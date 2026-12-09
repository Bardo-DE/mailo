//! Every integration test of `mail-proto`, in one binary.
//!
//! Each `tests/*.rs` used to be a binary of its own, and each of them linked the whole
//! dependency graph again. A file here is a module, so a test's name gains its file's name
//! as a prefix: `cargo test -p mail-proto --test proto -- <file>::`.

// The helpers the tests share, declared once.
#[path = "../common/mod.rs"]
mod common;

mod backend_imap;
mod backend_imap_append;
mod backend_imap_copy;
mod backend_imap_destroy;
mod backend_imap_drafts;
mod backend_imap_flags;
mod backend_imap_folders;
mod backend_imap_quota;
mod backend_imap_search;
mod backend_pop3;
mod diagnose;
mod harness;
mod hostile;
mod imap;
mod jmap;
mod pop3;
mod sieve;
mod smtp;
