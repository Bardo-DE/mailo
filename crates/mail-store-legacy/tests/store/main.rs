//! Every integration test of `mail-store`, in one binary.
//!
//! Each `tests/*.rs` used to be a binary of its own, and each of them linked the whole
//! dependency graph again. A file here is a module, so a test's name gains its file's name
//! as a prefix: `cargo test -p mail-store --test store -- <file>::`.

mod account_prefs;
mod accounts;
mod act_path;
mod blobs;
mod cards;
mod changes;
mod checkpoint;
mod concurrency;
mod contacts;
mod destroy;
mod drafts;
mod flags;
mod fold_table;
mod folders;
mod follow_up;
mod found;
mod graph_push;
mod graph_remote;
mod groups;
mod import;
mod in_folder;
mod ingest_diff;
mod ingest_to_search;
mod jmap;
mod junk;
mod labels;
mod membership;
mod offline;
mod opened;
mod parity;
mod passes;
mod pgp_keys;
mod private_files;
mod queued_moves;
mod reconciliation;
mod remove_account;
mod rules;
mod search;
mod send_commit;
mod send_later;
mod server_copies;
mod server_drafts;
mod signatures;
mod singles;
mod smime_certs;
mod sort_indexes;
mod sort_orders;
mod sqlite_capabilities;
mod support;
mod sweep;
mod sweeps;
mod templates;
mod two_writers;
mod upgrade;
mod views;
mod vips;
