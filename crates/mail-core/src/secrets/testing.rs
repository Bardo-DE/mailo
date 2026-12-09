//! What a test swaps in at the credentials' seams: OAuth clients that sign in nowhere. (A vault
//! that lives in memory is [`crate::secrets::Vault::in_memory`], with the same feature.)
//!
//! Behind the `testing` feature, which a crate enables for its tests and the program never does.
//! None of it reaches a socket or the platform's keyring.

use account_core::EndpointUrl;
use account_oauth::ClientRegistry;
use account_provider::{ClientEntry, Issuer, IssuerEndpoints};

/// Stand-in Google and Microsoft clients, for a
/// test that wants a client at hand: ids that name no registration (`test-google-client`,
/// `test-microsoft-client`), whose sign-in and token endpoints are at `example.test`, so a test
/// that goes as far as a sign-in reaches neither Google nor Microsoft.
///
/// The program's registry is [`crate::secrets::clients::load_default`], which no test reads. A test about
/// a client that is missing hands an empty registry (`ClientRegistry::default()`) and says so.
pub fn fake_clients() -> ClientRegistry {
    fake_clients_for(&[Issuer::Google, Issuer::Microsoft])
}

/// [`fake_clients`] for `issuers` alone: a test about one provider at hand and another not.
pub fn fake_clients_for(issuers: &[Issuer]) -> ClientRegistry {
    let at = |issuer: Issuer, name: &str| {
        let url = |path: &str| {
            EndpointUrl::parse(&format!("https://{name}.example.test/{path}"))
                .unwrap_or_else(|_| unreachable!("an example.test URL is a URL"))
        };
        ClientEntry {
            endpoints: Some(IssuerEndpoints {
                authorize: url("authorize"),
                token: url("token"),
                revoke: None,
            }),
            ..crate::secrets::clients::entry(issuer, &format!("test-{name}-client"), None)
        }
    };
    crate::secrets::clients::registry_of(
        issuers
            .iter()
            .filter_map(|issuer| match issuer {
                Issuer::Google => Some(at(Issuer::Google, "google")),
                Issuer::Microsoft => Some(at(Issuer::Microsoft, "microsoft")),
                _ => None,
            })
            .collect(),
    )
}
