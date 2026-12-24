//! Adding an account from the window, as values: what the sheet shows and what each event makes of
//! it ([`flow`]), the servers a person types by hand ([`form`]), and what the sheet asks of the
//! world ([`run`]). The window draws a [`flow::Step`] and sends [`flow::Event`]s.

pub mod flow;
pub mod form;
pub mod run;

use account_core::AuthKind;
use account_provider::ProviderSpec;
use flow::{Choice, Takes};

/// The provider files mailo offers to sign mail in with, in the order the list shows them, the
/// one that takes any address last. Which are offered, and in what order, is `providers.toml`'s.
pub fn offered_specs() -> Vec<ProviderSpec> {
    let known = mail_core::client::discover::providers::set();
    mail_domain::providers::offered()
        .filter_map(|offered| account_core::ProviderId::parse(&offered.id).ok())
        .filter_map(|id| known.get(&id))
        .cloned()
        .collect()
}

/// [`offered_specs`] as the sheet's list has them.
pub fn choices() -> Vec<Choice> {
    offered_specs()
        .into_iter()
        .map(|spec| Choice {
            takes: match spec.auth.kind {
                AuthKind::OAuthPkce => Takes::Browser,
                AuthKind::AppPassword => Takes::AppPassword,
                _ => Takes::Password,
            },
            domains: spec
                .matching
                .domains
                .iter()
                .map(ToString::to_string)
                .collect(),
            id: spec.id,
            label: spec.label,
        })
        .collect()
}
