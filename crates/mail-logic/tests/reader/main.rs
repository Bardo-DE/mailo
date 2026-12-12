//! Every integration test of `mail_logic::reader`, in one binary.
//!
//! Each `tests/*.rs` used to be a binary of its own, and each of them linked the whole
//! dependency graph again. A file here is a module, so a test's name gains its file's name
//! as a prefix: `cargo test -p mail-logic --test reader -- <file>::`.

// The helpers the tests share, declared once.
mod support;

mod block_adversarial;
mod block_heaviness;
mod block_html;
mod block_proptest;
mod block_quote;
mod block_text;
mod block_tracking;
mod payloads;
mod print;
