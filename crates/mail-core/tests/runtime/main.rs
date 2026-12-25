//! Every integration test of `mail_core::runtime`, in one binary.
//!
//! One binary links the whole dependency graph once. A file here is a module, so a test's name
//! has its file's name as a prefix: `cargo test -p mail-core --test runtime -- <file>::`.

// The helpers the tests share, declared once.
mod fixture;
#[path = "../jmap_fake/mod.rs"]
mod jmap_fake;

mod assemble;
mod assembly_pins;
mod attachment_footprint;
mod bimi;
mod carddav;
mod cjk_search;
mod folders;
mod gmail_labels;
mod gmail_threads;
mod graph_contacts;
mod jmap;
mod part_flood_ingest;
mod pgp_learn;
mod pgp_revokers;
mod settling;
mod sieve;
mod two_accounts;
mod unsubscribe;
