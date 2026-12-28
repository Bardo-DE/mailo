//! What the store's writes are made of: the decisions of `mail-logic` composed with the table
//! functions of `mail-store`, inside the caller's transaction.
//!
//! Each function takes the `&mut Write` it runs in and leaves committing to its caller, so a
//! caller that reads, decides and writes holds one transaction for the whole decision and drops
//! it to roll back. [`ingest::ingest`] is the one that opens its own, one for each chunk of
//! [`mail_logic::ingest::CHUNK`] entries.

mod apply;
mod commit;
mod enqueue;
mod import;
mod ingest;
mod refile;
mod relisted;

pub use apply::apply;
pub use commit::{CommitError, commit};
pub use enqueue::enqueue;
pub use import::import;
pub use ingest::{Came, ChunkError, Ingested, ingest, ingest_as, ingest_chunk};
pub use refile::refile;
pub use relisted::{relisted, relisting};
