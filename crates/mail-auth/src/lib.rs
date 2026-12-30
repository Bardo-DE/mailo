//! The credentials: account secrets, signing keys and the tokens a sign-in leaves behind.
//!
//! Where a secret is kept (the [`Vault`], over the platform's keyring), which
//! OAuth client this build signs in as, how a sign-in is run and an access token kept fresh.
//! It reaches the network only for the issuer's own endpoints (through `mail_net`) and names
//! no store: `mail-store` is not among its dependencies, which `scripts/check-boundary.sh`
//! holds it to.

pub mod authorize;
pub mod clients;
mod credential;
mod error;
mod loopback;
pub mod oauth;
pub mod places;
#[cfg(feature = "testing")]
pub mod testing;
pub mod tokens;
mod vault;

pub use clients::{ClientRegistry, OAuthClient};
pub use credential::{Credential, NotASignIn, SecretText};
pub use error::{CredentialError, ExchangeFault, KeyKind, SecretTrouble, UnusableCredential};
pub use loopback::{Declined, LoopbackError};
pub use tokens::{AfterRefusal, Held, OAuthTokens, Token, TokenSource};
pub use vault::{Entry, Error as VaultError, SERVICE, Slot, Vault, off_runtime};
