//! What a test swaps in at the credentials' seams: OAuth clients that sign in nowhere. (A vault
//! that lives in memory is [`crate::secrets::Vault::in_memory`], with the same feature.)
//!
//! Behind the `testing` feature, which a crate enables for its tests and the program never does.
//! None of it reaches a socket or the platform's keyring.

use crate::secrets::oauth::Endpoints;
use crate::secrets::{ClientRegistry, OAuthClient};
use mail_domain::OAuthIssuer;

/// Stand-in Google and Microsoft clients, for a
/// test that wants a client at hand: ids that name no registration (`test-google-client`,
/// `test-microsoft-client`), whose sign-in and token endpoints are at `example.test`, so a test
/// that goes as far as a sign-in reaches neither Google nor Microsoft.
///
/// The program's registry is [`crate::secrets::clients::load_default`], which no test reads. A test about
/// a client that is missing hands an empty registry (`ClientRegistry::default()`) and says so.
pub fn fake_clients() -> ClientRegistry {
    fake_clients_for(&[OAuthIssuer::Google, OAuthIssuer::Microsoft])
}

/// [`fake_clients`] for `issuers` alone: a test about one provider at hand and another not.
pub fn fake_clients_for(issuers: &[OAuthIssuer]) -> ClientRegistry {
    let at = |issuer: OAuthIssuer, name: &str| {
        let at = Endpoints::parse(
            &format!("https://{name}.example.test/authorize"),
            &format!("https://{name}.example.test/token"),
        );
        let known = crate::secrets::clients::entry(&issuer, &format!("test-{name}-client"), None)
            .unwrap_or_else(|| unreachable!("{name} is in the provider table"));
        OAuthClient {
            endpoints: at.unwrap_or_else(|_| unreachable!("an example.test URL is a URL")),
            ..known
        }
    };
    let clients = issuers
        .iter()
        .map(|issuer| at(issuer.clone(), issuer.as_str()));
    crate::secrets::clients::registry_of(clients.collect())
}
