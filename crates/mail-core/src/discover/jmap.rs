//! `account add <address> --jmap` with no URL: the domain's `/.well-known/jmap` (RFC 8620 §2.2),
//! found without a credential. Confirmed before one is sent by the command line
//! (`mail_app::cli::discover`).

use crate::error::CoreError;

/// Follow `url` over the network, without a credential.
pub async fn find(url: &str) -> Result<String, CoreError> {
    let http = crate::net::lookup::client_builder().build().map_err(|e| {
        crate::runtime::RuntimeError::Net(crate::net::NetError::connect("an HTTP client", e))
    })?;
    crate::backend::jmap::find_session(&http, url)
        .await
        .map_err(|e| crate::runtime::RuntimeError::from(e).into())
}
