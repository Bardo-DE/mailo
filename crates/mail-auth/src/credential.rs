//! What an account signs in with, as the vault keeps it.
//!
//! The text a [`Credential`] is kept as is frozen: a keyring written by an earlier build is read by
//! this one, and `tests/secrets/stored_formats.rs` spells out every form.

use jiff::Timestamp;
use secrecy::{ExposeSecret as _, SecretString};
use serde::{Deserialize, Serialize, Serializer};

/// Secret text. It is wiped when dropped, its `Debug` never shows it, and it is written only by a
/// field that says so.
#[derive(Clone, Deserialize)]
#[serde(transparent)]
pub struct SecretText(SecretString);

impl SecretText {
    pub fn new(text: impl Into<String>) -> Self {
        Self(SecretString::from(text.into()))
    }

    /// The text itself, for the one call that must present it.
    pub fn expose(&self) -> &str {
        self.0.expose_secret()
    }
}

impl PartialEq for SecretText {
    fn eq(&self, other: &Self) -> bool {
        self.expose() == other.expose()
    }
}

impl Eq for SecretText {}

impl std::fmt::Debug for SecretText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}

fn exposed<S: Serializer>(secret: &SecretText, to: S) -> Result<S::Ok, S::Error> {
    to.serialize_str(secret.expose())
}

/// A secret as the vault keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum Credential {
    /// A password or an app password.
    Password(#[serde(serialize_with = "exposed")] SecretText),
    /// What a browser sign-in left.
    #[serde(rename = "oauth")]
    OAuth {
        /// The current access token.
        #[serde(serialize_with = "exposed")]
        access: SecretText,
        #[serde(serialize_with = "exposed")]
        refresh: SecretText,
        /// When `access` expires, to the second.
        #[serde(with = "jiff::fmt::serde::timestamp::second::required")]
        expires_at: Timestamp,
        /// The scopes the issuer said it granted; `None` when it did not say.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        granted: Option<Vec<String>>,
    },
    /// A key that is no sign-in: what a Graph push's client state is signed with.
    ApiKey(#[serde(serialize_with = "exposed")] SecretText),
    /// A token the person pasted (a JMAP API token), presented as it is and never renewed.
    Bearer(#[serde(serialize_with = "exposed")] SecretText),
}

/// A credential no mail protocol signs in with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NotASignIn {
    #[error("a bearer token signs in to JMAP only")]
    Bearer,
    #[error("an API key is not a sign-in credential")]
    ApiKey,
}

/// A session that is handed no usable credential does not support the sign-in.
impl From<NotASignIn> for mail_proto::ProtoError {
    fn from(why: NotASignIn) -> Self {
        mail_proto::ProtoError::Unsupported(why.to_string())
    }
}

impl Credential {
    /// What a mail session presents: the password, or the access token. The refresh token, the
    /// expiry and the granted scopes stay here.
    pub fn session(&self) -> Result<mail_proto::Credential, NotASignIn> {
        match self {
            Credential::Password(password) => {
                Ok(mail_proto::Credential::password(password.expose()))
            }
            Credential::OAuth { access, .. } => Ok(mail_proto::Credential::oauth(access.expose())),
            Credential::Bearer(_) => Err(NotASignIn::Bearer),
            Credential::ApiKey(_) => Err(NotASignIn::ApiKey),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_is_handed_a_password_or_an_access_token_and_nothing_else() {
        let password = Credential::Password(SecretText::new("pw"));
        assert_eq!(
            password.session(),
            Ok(mail_proto::Credential::password("pw"))
        );
        let signed_in = Credential::OAuth {
            access: SecretText::new("access"),
            refresh: SecretText::new("refresh"),
            expires_at: Timestamp::UNIX_EPOCH,
            granted: None,
        };
        assert_eq!(
            signed_in.session(),
            Ok(mail_proto::Credential::oauth("access"))
        );
        let key = Credential::ApiKey(SecretText::new("k"));
        assert_eq!(key.session(), Err(NotASignIn::ApiKey));
        let bearer = Credential::Bearer(SecretText::new("b"));
        assert_eq!(bearer.session(), Err(NotASignIn::Bearer));
    }

    #[test]
    fn debug_shows_no_secret() {
        let shown = format!(
            "{:?}",
            Credential::OAuth {
                access: SecretText::new("s3cret-a"),
                refresh: SecretText::new("s3cret-r"),
                expires_at: Timestamp::UNIX_EPOCH,
                granted: None,
            }
        );
        assert!(!shown.contains("s3cret"), "{shown}");
    }
}
