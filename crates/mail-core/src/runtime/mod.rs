//! The protocol drivers: what an account's server is asked, over `mail_core::net`'s connections and
//! `mail_core::secrets`' credentials, and what comes back is put in the store.
//!
//! Everything below returns `IoNeed` and gets fed `IoReady`. [`drive`] is the loop that satisfies
//! those, which is what makes cancellation expressible at all. An engine for each protocol mail is
//! read by, CardDAV, ManageSieve, submission and the lookups (BIMI, keys) are here; what runs them on
//! a schedule is `crate::schedule`, which nothing here names.

pub mod assemble;
pub mod bimi;
pub mod books;
pub(crate) mod courier;
pub mod crypto;
pub mod epoch;
pub mod error;
pub mod graph;
pub mod imap;
pub mod jmap;
pub mod pass;
pub mod pgp;
pub mod pop3;
pub mod quarantine;
pub(crate) mod reading;
pub mod search;
pub mod sending;
pub mod server_drafts;
pub mod sieve;
pub mod smime;
pub mod unsubscribe;
pub mod wanted;

pub use crate::backend::socket::drive::{self, drive, drive_within};
pub use assemble::{Absorbed, Arrival, Destination, absorb, absorb_counted, absorb_into, assemble};
pub use error::{Logged, RuntimeError};
pub use graph::GraphEngine;
pub use imap::ImapEngine;
pub use jmap::{JmapEngine, Midway};
pub use mail_logic::fetch;
pub use mail_logic::fetch::IDLE_REARM;
pub use pass::{SyncReport, Woke};
pub use pop3::Pop3Engine;
pub use search::{SERVER_HITS, Searched, ServerHits, Unsaid};
