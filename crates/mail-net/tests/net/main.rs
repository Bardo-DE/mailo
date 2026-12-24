//! Every integration test of `mail_net`, in one binary.
//!
//! A file here is a module, so a test's name gains its file's name as a prefix:
//! `cargo nextest run -p mail-net -E 'test(wkd::)'`.

mod lookup;
mod wkd;
