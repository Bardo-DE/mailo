//! Throwaway certificate authorities for the tests of this crate and of those that read what it
//! builds: off in the program.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    missing_docs,
    reason = "test fixtures: a failing one should stop the test that asked for it"
)]

pub mod bimi;
pub mod smime;
