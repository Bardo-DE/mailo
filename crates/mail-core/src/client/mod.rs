//! Mail as values that are already read, and kept read.
//!
//! A caller asks a [`Client`] for what it needs as a [`Live`] value, and never waits for it: the
//! client reads it in tasks of its own, and again whenever the store says a commit touched what
//! it reads ([`mail_store::Topics`]), whoever made the commit — the caller or a sync. So a caller
//! that must not wait never does, and none has to remember to read again after a write.
//!
//! Logic only: what the values mean to a person, and how they are shown, is the caller's.
//! `docs/mail-client.md` says where this is going.

pub mod act;
mod book;
mod caches;
pub mod calls;
mod changed;
mod clock;
mod error;
mod fault;
pub mod fetch;
mod files;
mod handle;
mod leaving;
mod live;
mod net;
pub mod profile;
mod protect;
mod pure;
pub mod query;
mod saved;
mod stored;
#[cfg(feature = "testing")]
pub mod testing;

pub use act::{Act, Acted, Destroy, Perform, TakeBack, Ticket};
pub use caches::{Framing, Looking};
pub use changed::{Changed, Watch};
pub use error::ClientError;
pub use fault::{CallError, Fault};
pub use handle::{Client, ClientConfig, WeakClient, survive};
pub use leaving::Departure;
pub use live::{Live, Query, Snapshot, bucket_of};
pub use mail_auth::{Credential, SecretText, Vault};
pub use mail_store::{Generation, Read, Topics};
pub use net::{Net, Proof, Reach, SignIn};
pub use pure::*;
pub use stored::Stored;
