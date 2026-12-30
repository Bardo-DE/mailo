//! The browser sign-in: PKCE, a loopback redirect, and the exchange of the code.
//!
//! The page and the exchange are [`crate::oauth`]'s, and the listener is
//! [`crate::loopback`]'s; this is the order they go in, and who it was that signed in.

use crate::clients::{OAuthClient, Whose};
use crate::loopback::Loopback;
use crate::{Credential, CredentialError, Declined, LoopbackError, oauth};
use jiff::Timestamp;
use mail_domain::OAuthIssuer;
use mail_net::NetError;
use std::time::Duration;

/// Give up if no browser arrives. The user may have closed the tab or never signed in.
const WAIT: Duration = Duration::from_secs(300);

/// Sign in as `client` in the user's browser and return the credential.
///
/// Binds first: the redirect URI has to name the port actually got. `on_url` is handed the
/// address to open before the wait begins. `hint` is the address the person means to sign in as,
/// which the issuer's page starts from: a browser signed in as someone else would otherwise
/// answer for them without asking.
pub async fn sign_in(
    client: &OAuthClient,
    scopes: &[String],
    hint: Option<&str>,
    on_url: &(dyn Fn(&str) + Sync),
    now: Timestamp,
) -> Result<Credential, CredentialError> {
    sign_in_within(client, scopes, hint, on_url, now, WAIT).await
}

/// [`sign_in`] giving up on the browser after `wait`. Cancel by dropping the future: the
/// listener goes with it.
pub async fn sign_in_within(
    client: &OAuthClient,
    scopes: &[String],
    hint: Option<&str>,
    on_url: &(dyn Fn(&str) + Sync),
    now: Timestamp,
    wait: Duration,
) -> Result<Credential, CredentialError> {
    sign_in_told(client, scopes, hint, on_url, now, wait)
        .await
        .map_err(CredentialError::from)
}

/// How a browser sign-in ended without a credential, told apart where a front end words them
/// differently: the person said no, nobody came back, or something else stopped it.
#[derive(Debug, thiserror::Error)]
pub enum SignInFault {
    /// The issuer sent the browser back with an error: the person said no, or the issuer did
    /// ([`Declined::by_the_person`]).
    #[error("authorization declined: {0}")]
    Declined(Declined),
    /// No browser came back before the wait ran out.
    #[error("the sign-in did not complete: {}", LoopbackError::TimedOut)]
    TimedOut,
    /// The browser came back with something that was not this sign-in's answer.
    #[error("the sign-in did not complete: {0}")]
    Unfinished(LoopbackError),
    /// The listener, the exchange or the issuer's answer failed.
    #[error(transparent)]
    Failed(CredentialError),
}

impl From<SignInFault> for CredentialError {
    /// As [`sign_in_within`] has always said it: every fault is the issuer's or the sign-in's
    /// (`Secrets`), except what failed on its own.
    fn from(fault: SignInFault) -> Self {
        match fault {
            SignInFault::Declined(said) => CredentialError::Declined(said.to_string()),
            SignInFault::TimedOut => CredentialError::Unfinished(LoopbackError::TimedOut),
            SignInFault::Unfinished(other) => CredentialError::Unfinished(other),
            SignInFault::Failed(error) => error,
        }
    }
}

/// [`sign_in_within`], with how it ended told apart ([`SignInFault`]).
pub async fn sign_in_told(
    client: &OAuthClient,
    scopes: &[String],
    hint: Option<&str>,
    on_url: &(dyn Fn(&str) + Sync),
    now: Timestamp,
    wait: Duration,
) -> Result<Credential, SignInFault> {
    let listener = Loopback::bind()
        .await
        .map_err(|e| SignInFault::Failed(CredentialError::Net(NetError::connect("loopback", e))))?;
    let page = oauth::page(client, scopes, hint, listener.redirect());
    on_url(page.url.as_str());
    let code = listener
        .code(&page.state, wait)
        .await
        .map_err(|fault| match fault {
            LoopbackError::Refused(said) => SignInFault::Declined(said),
            LoopbackError::TimedOut => SignInFault::TimedOut,
            other => SignInFault::Unfinished(other),
        })?;
    let granted = oauth::redeem(client, page, code, scopes, now)
        .await
        .map_err(SignInFault::Failed)?;
    // No refresh token means the account works until the access token expires and then stops,
    // with no way to recover but a new browser round trip. Fail loudly now.
    granted
        .credential(None)
        .ok_or(SignInFault::Failed(CredentialError::NoRefreshToken))
}

/// What `issuer`'s sign-in asks for beyond an account's own scopes, so that [`whoami`] can read
/// whose account it is: Google's `email` (its mail scopes already carry it) and Graph's profile for
/// Microsoft, whose mail token is for Exchange and says nothing of the person. A provider a person
/// added asks for the scopes its row lists and no more.
pub fn identity_scopes(issuer: &OAuthIssuer) -> Vec<&'static str> {
    match issuer {
        OAuthIssuer::Google => vec!["email"],
        OAuthIssuer::Microsoft => vec![mail_domain::providers::graph().profile_scope.as_str()],
        OAuthIssuer::Named(_) => Vec::new(),
    }
}

/// Whose account a sign-in was for, as its issuer says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Whom {
    /// The address mail is sent from, lowercased.
    pub address: String,
    /// The name the account signs in by, where the issuer keeps one that is an address too: a
    /// work account's can differ from its mail address. Lowercased.
    pub login: Option<String>,
}

impl Whom {
    /// Whether `address` is this account's, by either of its names, however it is spelt.
    pub fn is(&self, address: &str) -> bool {
        let asked = one_spelling(address);
        std::iter::once(&self.address)
            .chain(&self.login)
            .any(|own| one_spelling(own) == asked)
    }
}

/// `address` in the one spelling its account has. Gmail reads past case, dots and anything after
/// a `+` in the name, and `googlemail.com` is the same place; elsewhere only case is.
fn one_spelling(address: &str) -> String {
    let address = address.to_lowercase();
    match address.rsplit_once('@') {
        Some((name, "gmail.com" | "googlemail.com")) => {
            let name = name.split('+').next().unwrap_or(name).replace('.', "");
            format!("{name}@gmail.com")
        }
        _ => address,
    }
}

/// Whose account `credential` was just signed in as, asked of its issuer.
///
/// A userinfo address answers the sign-in's own access token. Microsoft's is for Exchange, so a token
/// for Graph's profile is minted from the refresh token first (the sign-in asked for it through
/// [`identity_scopes`]); Graph names the address as `mail`, or, for an account with no mailbox
/// address of its own, as its user principal name.
pub async fn whoami(
    client: &OAuthClient,
    credential: &Credential,
    now: Timestamp,
) -> Result<Whom, CredentialError> {
    let Credential::OAuth {
        access, refresh, ..
    } = credential
    else {
        return Err(CredentialError::NotABrowserSignIn);
    };
    let (url, token, fields): (&str, String, &[&str]) = match &client.whose {
        Whose::Userinfo(at) => (at.as_str(), access.expose().to_owned(), &["email"][..]),
        Whose::Graph(at) => {
            let minted = crate::tokens::refresh(
                client,
                refresh,
                &[mail_domain::providers::graph()
                    .profile_scope
                    .as_str()
                    .to_owned()],
                now,
            )
            .await?;
            let Credential::OAuth { access, .. } = minted else {
                return Err(CredentialError::NoTokenIssued);
            };
            (
                at.as_str(),
                access.expose().to_owned(),
                &["mail", "userPrincipalName"][..],
            )
        }
    };
    let http = mail_net::http::http_client()?;
    let answer = http
        .get(url)
        .bearer_auth(token)
        .send()
        .await
        .map_err(|e| NetError::connect("reading who signed in", e))?;
    let status = answer.status();
    // Who signed in is a few hundred bytes of JSON.
    let body = mail_net::http::body_up_to(answer, 1024 * 1024)
        .await
        .map_err(|e| NetError::connect("reading who signed in", e))?;
    if !status.is_success() {
        return Err(NetError::Status {
            at: "reading who signed in".to_owned(),
            status: status.as_u16(),
        }
        .into());
    }
    let profile: serde_json::Value =
        serde_json::from_slice(&body).map_err(|e| NetError::connect("reading who signed in", e))?;
    let mut named = fields
        .iter()
        .filter_map(|field| profile.get(field).and_then(serde_json::Value::as_str))
        .map(str::trim)
        .filter(|address| address.contains('@'))
        .map(str::to_lowercase);
    Ok(Whom {
        address: named.next().ok_or(CredentialError::NoAddress)?,
        login: named.next(),
    })
}

#[cfg(test)]
mod tests {
    use super::Whom;

    #[test]
    fn an_address_is_the_accounts_by_either_name_and_in_any_spelling_of_it() {
        let whom = |address: &str, login: Option<&str>| Whom {
            address: address.to_owned(),
            login: login.map(str::to_owned),
        };
        let work = whom("ada@contoso.com", Some("al@contoso.onmicrosoft.com"));
        let gmail = whom("adalovelace@gmail.com", None);
        for (who, address, is) in [
            (&work, "Ada@contoso.com", true),
            (&work, "al@contoso.onmicrosoft.com", true),
            (&work, "a.da@contoso.com", false),
            (&gmail, "Ada.Lovelace@googlemail.com", true),
            (&gmail, "ada.lovelace+lists@gmail.com", true),
            (&gmail, "ada@gmail.com", false),
            (&gmail, "adalovelace@example.test", false),
        ] {
            assert_eq!(who.is(address), is, "{address}");
        }
    }
}
