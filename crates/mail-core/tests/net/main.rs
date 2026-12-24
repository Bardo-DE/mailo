//! Every integration test of `mail_core::net`, in one binary.
//!
//! A file here is a module, so a test's name gains its file's name as a prefix:
//! `cargo nextest run -p mail-core -E 'test(wkd::)'`.

mod lookup;
mod wkd;
