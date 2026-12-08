//! The secret a SASL exchange presents.

use secrecy::{ExposeSecret, SecretString};
use std::fmt;

/// What a session signs in with: a password, or an OAuth access token.
///
/// It holds only what the wire needs. A refresh token, an expiry or the scopes a token was
/// granted are the caller's to keep: a session never reads them. `Debug` is written by hand and
/// redacts the secret.
#[derive(Clone)]
pub enum Credential {
    /// A password, presented with `PLAIN`, `LOGIN` or `USER`/`PASS`.
    Password(SecretString),
    /// An OAuth access token, presented with `XOAUTH2`.
    OAuth { access: SecretString },
}

impl Credential {
    /// A password.
    pub fn password(text: impl Into<String>) -> Self {
        Self::Password(SecretString::from(text.into()))
    }

    /// An OAuth access token.
    pub fn oauth(access: impl Into<String>) -> Self {
        Self::OAuth {
            access: SecretString::from(access.into()),
        }
    }
}

impl PartialEq for Credential {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Password(a), Self::Password(b)) => a.expose_secret() == b.expose_secret(),
            (Self::OAuth { access: a }, Self::OAuth { access: b }) => {
                a.expose_secret() == b.expose_secret()
            }
            _ => false,
        }
    }
}

impl Eq for Credential {}

impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Password(_) => f.write_str("Credential::Password(<redacted>)"),
            Self::OAuth { .. } => f
                .debug_struct("Credential::OAuth")
                .field("access", &"<redacted>")
                .finish(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_never_shows_the_secret() {
        for credential in [
            Credential::password("hunter2"),
            Credential::oauth("hunter2"),
        ] {
            assert!(!format!("{credential:?}").contains("hunter2"));
        }
    }

    #[test]
    fn a_password_is_not_a_token_of_the_same_text() {
        assert_eq!(Credential::password("x"), Credential::password("x"));
        assert_ne!(Credential::password("x"), Credential::oauth("x"));
    }
}
