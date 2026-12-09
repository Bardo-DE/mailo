//! Every integration test of `email-sanitize`, in one binary.
//!
//! Each file here is a module, so a test's name gains its file's name as a prefix:
//! `cargo test -p email-sanitize --test sanitize -- <file>::`.

mod support;

mod adversarial;
mod builder;
mod limits;
mod policy;
mod threads;
mod unrendered;
