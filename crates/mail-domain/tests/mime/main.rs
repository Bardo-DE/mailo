//! Every integration test of `mail_domain::mime`, in one binary.
//!
//! Each `tests/*.rs` used to be a binary of its own, and each of them linked the whole
//! dependency graph again. A file here is a module, so a test's name gains its file's name
//! as a prefix: `cargo test -p mail-domain --test mime -- <file>::`.

// The helpers the tests share, declared once.
#[path = "../support/mod.rs"]
mod support;

mod blind;
mod build;
mod imip;
mod inline;
mod mdn;
mod parse;
mod raw_headers;
mod reconstruct;
mod related;
mod wire;
