//! The HTTP clients every driver and lookup is built from.
//!
//! Two kinds, because they trust differently:
//!
//! - [`account_builder`]: a server the person set up (JMAP, Graph, CardDAV, the token endpoint,
//!   discovery, the image relay). It reaches whatever address the person chose, a private one
//!   included.
//! - [`public_builder`]: a fetch whose address someone else chose (a remote image, a logo, a WKD
//!   key, an unsubscribe page, a provider's icon). It is `https` only, reaches public addresses
//!   only ([`crate::net::public`]), uses no proxy, and follows a redirect only to a public `https`
//!   address.
//!
//! Each returns the builder, so a site adds what is its own (timeouts, a user agent) and a test
//! can add a root it trusts; [`build`] is the one place a build failure becomes a [`NetError`].

use crate::net::NetError;
use reqwest::redirect::{Attempt, Policy};

/// What a client does with a redirect.
pub enum Redirects {
    /// reqwest's own rule: up to ten, to any scheme. A public client treats it as `HttpsUpTo(10)`.
    Standard,
    /// Hands the redirect back as the answer.
    None,
    /// Follows at most this many, each to an `https` address.
    HttpsUpTo(usize),
    /// A rule of the site's own (a typed error for a refused hop, say), used as it is: a public
    /// site checks [`crate::net::public::url_is_public`] in it.
    Custom(Policy),
}

impl std::fmt::Debug for Redirects {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Redirects::Standard => f.write_str("Standard"),
            Redirects::None => f.write_str("None"),
            Redirects::HttpsUpTo(most) => f.debug_tuple("HttpsUpTo").field(most).finish(),
            Redirects::Custom(_) => f.write_str("Custom(..)"),
        }
    }
}

impl Redirects {
    fn policy(self, public_only: bool) -> Policy {
        match self {
            Redirects::Standard if public_only => Redirects::HttpsUpTo(10).policy(true),
            Redirects::Standard => Policy::default(),
            Redirects::None => Policy::none(),
            Redirects::Custom(policy) => policy,
            Redirects::HttpsUpTo(most) => Policy::custom(move |attempt: Attempt<'_>| {
                let url = attempt.url();
                let allowed = url.scheme() == "https"
                    && (!public_only || crate::net::public::url_is_public(url));
                // `previous` begins with the address first asked for, which is no redirect.
                if attempt.previous().len() > most || !allowed {
                    attempt.stop()
                } else {
                    attempt.follow()
                }
            }),
        }
    }
}

/// A builder for a server an account is set up with, and `redirects` for what it follows. Not
/// kept to public addresses: a self-hosted server on the person's own network is the point.
///
/// reqwest checks a certificate with the operating system's verifier itself, the one the mail
/// connections use ([`crate::net::roots`]), so no authority is added here.
pub fn account_builder(redirects: Redirects) -> reqwest::ClientBuilder {
    crate::net::roots::install_provider();
    reqwest::Client::builder().redirect(redirects.policy(false))
}

/// A builder for a fetch from an address someone else chose: `https` only, public addresses
/// only, no proxy, and `redirects` followed only to public `https` addresses.
pub fn public_builder(redirects: Redirects) -> reqwest::ClientBuilder {
    crate::net::public::guarded(reqwest::Client::builder())
        .https_only(true)
        .redirect(redirects.policy(true))
}

/// A builder for a public fetch that goes by the person's own proxy, which resolves the name
/// itself, so the resolver guard is not asked; the URL and each redirect are still checked by
/// name and address.
pub fn proxied_public_builder(
    proxy: reqwest::Proxy,
    redirects: Redirects,
) -> reqwest::ClientBuilder {
    crate::net::roots::install_provider();
    reqwest::Client::builder()
        .proxy(proxy)
        .https_only(true)
        .redirect(redirects.policy(true))
}

/// `builder`, built.
pub fn build(builder: reqwest::ClientBuilder) -> Result<reqwest::Client, NetError> {
    builder
        .build()
        .map_err(|e| NetError::connect("cannot build an HTTP client", e))
}
