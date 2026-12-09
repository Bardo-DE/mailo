//! The provider files mailo knows addresses by.
//!
//! Which provider an address belongs to is the accounts service's question, answered by `matching` in a
//! provider file (`account_provider::ProviderSet::claiming`) and, for a domain no file lists, by
//! discovery (`account_discover`). The files are the accounts service's, compiled into `account-provider` at the
//! rev `Cargo.toml` pins (`account_provider::shipped_specs`), so the pin is their one source: mailo
//! keeps no copy. mailo's own files, in `own-providers/`, are for what the accounts service's files do not do for
//! mail: Gmail (`google.toml`, which replaces the accounts service's file of that id, whose mail row is for a
//! person's own client and has no SMTP). They are laid over the accounts service's like a user's files.

use account_provider::{ProviderSet, ProviderSpec, parse_provider, shipped_specs};
use std::sync::OnceLock;

/// mailo's own files.
const OWN: &[&str] = &[include_str!("../../own-providers/google.toml")];

/// Every provider mailo knows, the accounts service's with mailo's laid over them.
pub fn set() -> &'static ProviderSet {
    static SET: OnceLock<ProviderSet> = OnceLock::new();
    SET.get_or_init(|| ProviderSet::layered(shipped_specs(), own()))
}

/// mailo's files that parse. Every one does (a test says so); one that did not would be a
/// provider that claims nothing.
fn own() -> Vec<ProviderSpec> {
    OWN.iter()
        // every shipped file parses (a test says so), so none is dropped here
        .filter_map(|text| parse_provider(text).ok())
        .collect()
}

#[cfg(test)]
mod tests;
