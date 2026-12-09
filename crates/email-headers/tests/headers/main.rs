//! Every integration test of `email-headers`, in one binary.
//!
//! A file here is a module, so a test's name gains its file's name as a prefix:
//! `cargo test -p email-headers --test headers -- <file>::`.

mod authres;
mod list;
mod receipt;
