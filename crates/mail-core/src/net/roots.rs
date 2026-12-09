//! How a server is believed: the operating system's own verifier, in one TLS client
//! configuration built once.
//!
//! The mail connections (IMAP, POP3, SMTP and ManageSieve, through [`client_config`]) and the
//! HTTP clients (reqwest, which builds the same verifier itself) ask the operating system whether
//! a certificate chain is trusted: the Keychain on macOS, with the trust the person gave there,
//! the system store on Windows, and on Linux the bundle OpenSSL would read. A company's or a
//! campus's authority installed there is believed for mail servers as the system believes it
//! for everything else, and one the person distrusted there is not believed here either. There
//! is no list of authorities of our own beside it.
//!
//! [`system`] is the bundle itself, for what builds its own chains (S/MIME).

use std::sync::{Arc, OnceLock};

use rustls::ClientConfig;
use rustls_pki_types::CertificateDer;
use rustls_platform_verifier::BuilderVerifierExt;

/// The operating system's certificate authorities, read once per process.
///
/// A certificate that cannot be read is skipped; a machine with no bundle has none.
pub fn system() -> &'static [CertificateDer<'static>] {
    static SYSTEM: OnceLock<Vec<CertificateDer<'static>>> = OnceLock::new();
    SYSTEM.get_or_init(|| {
        let found = rustls_native_certs::load_native_certs();
        for error in &found.errors {
            log::debug!("a system certificate could not be read: {error}");
        }
        found.certs
    })
}

/// The one TLS client configuration for every mail connection, built on first use and shared
/// from then on, so a session resumes where the connection before it left off.
///
/// The verifier is the operating system's ([`rustls_platform_verifier`]). There is no custom
/// verifier beside it and no way to disable verification.
pub fn client_config() -> Result<Arc<ClientConfig>, rustls::Error> {
    static CONFIG: OnceLock<Result<Arc<ClientConfig>, rustls::Error>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let config = ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()?
                .with_platform_verifier()?
                .with_no_client_auth();
            Ok(Arc::new(config))
        })
        .clone()
}

/// Install ring as the process's rustls provider: every TLS connection and HTTP client is built
/// after this. rustls panics rather than choosing when more than one provider is compiled in, and
/// the keyring stores pull in `aws-lc-rs` beside the `ring` asked for here.
pub fn install_provider() {
    #[expect(
        clippy::let_underscore_must_use,
        reason = "a second install, or one another crate made first, is refused and harmless"
    )]
    let _ = rustls::crypto::ring::default_provider().install_default();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every connection is made from the same configuration, not one built each time.
    #[test]
    fn the_client_configuration_is_built_once() {
        let first = client_config().unwrap();
        let second = client_config().unwrap();
        assert!(Arc::ptr_eq(&first, &second));
    }
}
