//! Adding an account from the window, as values: what the sheet shows and what each event makes of
//! it ([`flow`]), the servers a person types by hand ([`form`]), and what the sheet asks of the
//! world ([`run`]). The window draws a [`flow::Step`] and sends [`flow::Event`]s.

pub mod flow;
pub mod form;
pub mod run;

use flow::{Choice, Takes};
use mail_domain::providers::{Providers, SignIn};

/// The providers offered to sign mail in with, as the sheet's list has them: in the provider
/// table's order, then the person's own, and the one that takes any address last.
pub fn choices(providers: &Providers) -> Vec<Choice> {
    providers
        .offered()
        .map(|provider| Choice {
            id: provider.id.clone(),
            label: provider.label().to_owned(),
            takes: match provider.sign_in() {
                SignIn::Browser(_) => Takes::Browser,
                SignIn::AppPassword => Takes::AppPassword,
                SignIn::Password => Takes::Password,
            },
            domains: provider.addresses.clone(),
            app_password: flow::takes_app_password(provider),
        })
        .collect()
}
