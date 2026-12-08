//! Where mailo's mail types meet the accounts service's.
//!
//! `mail-domain` and `mail-proto` own the types a mail account is made of, and know nothing of the
//! accounts service. The service speaks `account-core` and `account-provider`. This crate is the
//! one place the two are converted, as named functions: `*_to_service` takes a mail value to the
//! service's, `*_from_service` takes the service's to a mail value. A conversion that can fail
//! says why in its own error.

pub mod add_account;
pub mod calendar;
pub mod discover;
pub mod provider;
pub mod sign_in;

use account_core::{
    AccountId as ServiceAccountId, Credential as ServiceCredential, SecretKey, SecretPurpose,
};
use account_provider::Issuer;
use mail_domain::{AccountId, OAuthIssuer};
use mail_proto::{Credential, ProtoError};

/// The accounts service's id for this account: the same text.
pub fn account_id_to_service(id: &AccountId) -> ServiceAccountId {
    ServiceAccountId::parse(id.as_str()).expect("both account id grammars are one")
}

/// This account's id from the accounts service's: the same text.
pub fn account_id_from_service(id: &ServiceAccountId) -> AccountId {
    AccountId::parse(id.as_str()).expect("both account id grammars are one")
}

/// Where the accounts service files the secret of this account that serves `purpose`.
pub fn secret_key(account: &AccountId, purpose: SecretPurpose) -> SecretKey {
    SecretKey {
        account: account_id_to_service(account),
        purpose,
    }
}

/// The accounts service's issuer for this one.
pub fn issuer_to_service(issuer: OAuthIssuer) -> Issuer {
    match issuer {
        OAuthIssuer::Google => Issuer::Google,
        OAuthIssuer::Microsoft => Issuer::Microsoft,
    }
}

/// An issuer of the accounts service's that mail is read through.
pub fn issuer_from_service(issuer: Issuer) -> Result<OAuthIssuer, NoMailUse> {
    match issuer {
        Issuer::Google => Ok(OAuthIssuer::Google),
        Issuer::Microsoft => Ok(OAuthIssuer::Microsoft),
        Issuer::Dropbox
        | Issuer::Box
        | Issuer::Fastmail
        | Issuer::OpenRouter
        | Issuer::OpenAi
        | Issuer::Yahoo => Err(NoMailUse(issuer)),
    }
}

/// An issuer of the accounts service's that hosts no mail mailo reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} hosts no mail that mailo reads")]
pub struct NoMailUse(pub Issuer);

/// What a mail session presents for the accounts service's credential: a password, or an OAuth
/// access token. The refresh token, the expiry and the granted scopes stay with the service's.
pub fn credential_from_service(credential: &ServiceCredential) -> Result<Credential, NotASignIn> {
    match credential {
        ServiceCredential::Password(password) => Ok(Credential::password(password.expose())),
        ServiceCredential::OAuth { access, .. } => Ok(Credential::oauth(access.expose())),
        ServiceCredential::Bearer(_) => Err(NotASignIn::Bearer),
        ServiceCredential::ApiKey(_) => Err(NotASignIn::ApiKey),
        ServiceCredential::KeyPair { .. } => Err(NotASignIn::KeyPair),
    }
}

/// A credential no mail protocol signs in with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NotASignIn {
    /// A bearer token, which signs in to JMAP only.
    #[error("a bearer token signs in to JMAP only")]
    Bearer,
    /// An API key.
    #[error("an API key is not a sign-in credential")]
    ApiKey,
    /// An access key pair.
    #[error("an access key pair is not a sign-in credential")]
    KeyPair,
}

/// A session that is handed no usable credential does not support the sign-in.
impl From<NotASignIn> for ProtoError {
    fn from(why: NotASignIn) -> Self {
        ProtoError::Unsupported(why.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use account_core::SecretText;

    #[test]
    fn the_two_account_id_grammars_accept_and_refuse_the_same_text() {
        let (longest, too_long) = ("a".repeat(64), "a".repeat(65));
        let cases = [
            "a",
            "0",
            "acct-a",
            "llama3.2",
            "a_b.c-d",
            "67e55044-10b1-426f-9247-bb680e5fe0c8",
            longest.as_str(),
            "",
            "Acct",
            "-x",
            ".x",
            "a/b",
            "a b",
            too_long.as_str(),
        ];
        for text in cases {
            let ours = AccountId::parse(text);
            let theirs = ServiceAccountId::parse(text);
            assert_eq!(ours.is_ok(), theirs.is_ok(), "{text:?}");
            if let (Ok(ours), Ok(theirs)) = (ours, theirs) {
                assert_eq!(account_id_to_service(&ours), theirs);
                assert_eq!(account_id_from_service(&theirs), ours);
            }
        }
    }

    #[test]
    fn a_mail_issuer_goes_to_the_service_and_back() {
        for issuer in [OAuthIssuer::Google, OAuthIssuer::Microsoft] {
            assert_eq!(issuer_from_service(issuer_to_service(issuer)), Ok(issuer));
        }
        assert_eq!(
            issuer_from_service(Issuer::Dropbox),
            Err(NoMailUse(Issuer::Dropbox))
        );
    }

    #[test]
    fn only_a_password_or_an_access_token_signs_in() {
        let password = ServiceCredential::Password(SecretText::new("pw"));
        assert_eq!(
            credential_from_service(&password),
            Ok(Credential::password("pw"))
        );
        let token = ServiceCredential::ApiKey(SecretText::new("k"));
        assert_eq!(credential_from_service(&token), Err(NotASignIn::ApiKey));
        let bearer = ServiceCredential::Bearer(SecretText::new("b"));
        assert_eq!(credential_from_service(&bearer), Err(NotASignIn::Bearer));
    }
}
