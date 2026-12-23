//! Every integration test of `mail_core::secrets`, in one binary.
//!
//! A file here is a module, so a test's name gains its file's name as a prefix:
//! `cargo nextest run -p mail-core -E 'test(sign_in::)'`.

mod legacy_formats;
mod sign_in;
mod stored_formats;
