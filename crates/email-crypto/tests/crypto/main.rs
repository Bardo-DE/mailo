//! Every integration test of `email-crypto`, in one binary.
//!
//! A file here is a module, so a test's name gains its file's name as a prefix:
//! `cargo test -p email-crypto --test crypto -- <file>::`.

mod api;
mod openpgp;
mod read;
mod smime;
mod smime_openssl;
mod vmc;
