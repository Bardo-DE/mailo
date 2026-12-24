//! What runs one account's pass for the window: the seam a test replaces.
//!
//! The client's scheduler runs it off the thread that draws (`mail_core::client::fetch`); this is the
//! call it makes to the servers.

use mail_core::client::Client;
pub use mail_core::client::fetch::Pass;
use std::sync::Arc;

/// What runs a pass. The real one unless a test provided its own.
#[derive(Clone)]
pub struct Passer(pub Pass);

impl Passer {
    /// The servers, through [`mail_core::client::SyncOps::run_due`].
    #[cfg(not(any(test, feature = "testing")))]
    pub fn server(client: &Client) -> Self {
        Self(client.net().pass())
    }

    /// Not in a test: a pass reads the keyring and opens sockets, and a test that forgot to
    /// provide its own must fail in words rather than reach either.
    #[cfg(any(test, feature = "testing"))]
    pub fn server(_: &Client) -> Self {
        Self(Arc::new(|_, _, _, _| {
            Box::pin(async {
                Err(
                    "a test ran a pass without providing a Passer; the real one reaches the servers"
                        .to_owned(),
                )
            })
        }))
    }

    /// A pass that ends at once having fetched nothing: a window that must reach no server.
    pub fn idle() -> Self {
        Self(Arc::new(|_, _, _, _| Box::pin(async { Ok(Vec::new()) })))
    }
}

impl std::fmt::Debug for Passer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Passer(..)")
    }
}
