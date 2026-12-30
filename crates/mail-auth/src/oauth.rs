//! OAuth 2.0 with an issuer: the page a person signs in on, and the exchanges at its token
//! endpoint. The protocol is the `oauth2` crate's; this module says what mailo asks for, sends the
//! requests over [`mail_net`], and decides what a refusal means.

use crate::clients::OAuthClient;
use crate::{Credential, CredentialError, ExchangeFault, SecretText};
use jiff::Timestamp;
use mail_domain::OAuthIssuer;
use mail_net::http::{BodyError, body_up_to};
use oauth2::basic::{BasicClient, BasicErrorResponse, BasicTokenResponse};
use oauth2::{
    AuthType, AuthUrl, AuthorizationCode, ClientId, ClientSecret, CsrfToken, EndpointNotSet,
    EndpointSet, HttpRequest, HttpResponse, PkceCodeChallenge, PkceCodeVerifier, RedirectUrl,
    RefreshToken, RequestTokenError, Scope, TokenResponse as _, TokenUrl,
};
use reqwest::StatusCode;

/// The most a token endpoint's answer is read to: real ones are a few kilobytes.
const MAX_ANSWER: usize = 1024 * 1024;

/// How long an access token lasts when the issuer does not say (RFC 6749 §5.1 only recommends
/// that it does), in seconds.
const UNSAID_LIFE: u64 = 3600;

/// The most of an issuer's own words that is shown.
const MAX_SAID: usize = 200;

/// Where an issuer signs a person in and issues tokens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoints {
    pub authorize: AuthUrl,
    pub token: TokenUrl,
}

/// An endpoint a sign-in is not sent to.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0} is not an https address an issuer can be at")]
pub struct BadEndpoint(String);

impl Endpoints {
    /// The two addresses. Each is `https`, or `http` on this computer, and nothing but a scheme,
    /// host, port and path: a code or a refresh token goes to no other.
    pub fn parse(authorize: &str, token: &str) -> Result<Self, BadEndpoint> {
        Ok(Self {
            authorize: AuthUrl::from_url(endpoint(authorize)?),
            token: TokenUrl::from_url(endpoint(token)?),
        })
    }
}

fn endpoint(text: &str) -> Result<url::Url, BadEndpoint> {
    let bad = || BadEndpoint(text.to_owned());
    let url = url::Url::parse(text).map_err(|_| bad())?;
    let here = match url.host() {
        Some(url::Host::Domain(name)) => name == "localhost",
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => return Err(bad()),
    };
    let secured = url.scheme() == "https" || (url.scheme() == "http" && here);
    let plain = url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none();
    (secured && plain).then_some(url).ok_or_else(bad)
}

type Issuing =
    BasicClient<EndpointSet, EndpointNotSet, EndpointNotSet, EndpointNotSet, EndpointSet>;

fn issuing(client: &OAuthClient) -> Issuing {
    let at = client.endpoints.clone();
    let issuing = BasicClient::new(ClientId::new(client.client_id.clone()))
        // Google and Microsoft both take the client in the form, and a client with no secret can
        // be named nowhere else.
        .set_auth_type(AuthType::RequestBody)
        .set_auth_uri(at.authorize)
        .set_token_uri(at.token);
    match &client.client_secret {
        Some(secret) => issuing.set_client_secret(ClientSecret::new(secret.expose().to_owned())),
        None => issuing,
    }
}

/// One sign-in under way: the page to open, and what its answer is checked and redeemed with.
pub(super) struct Page {
    pub url: url::Url,
    pub state: CsrfToken,
    verifier: PkceCodeVerifier,
    redirect: RedirectUrl,
}

/// The page to sign in as `client` on, starting from the address `hint`, coming back to `redirect`.
pub(super) fn page(
    client: &OAuthClient,
    scopes: &[String],
    hint: Option<&str>,
    redirect: RedirectUrl,
) -> Page {
    let issuing = issuing(client).set_redirect_uri(redirect.clone());
    let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
    let mut asking = issuing
        .authorize_url(CsrfToken::new_random)
        .add_scopes(scopes.iter().cloned().map(Scope::new))
        .set_pkce_challenge(challenge);
    for (name, value) in &client.parameters {
        asking = asking.add_extra_param(name, value);
    }
    if let Some(address) = hint {
        asking = asking.add_extra_param("login_hint", address);
    }
    let (url, state) = asking.url();
    Page {
        url,
        state,
        verifier,
        redirect,
    }
}

/// What an issuer gave.
pub(super) struct Granted {
    access: SecretText,
    refresh: Option<SecretText>,
    expires_at: Timestamp,
    scopes: Option<Vec<String>>,
}

impl Granted {
    fn of(answer: &BasicTokenResponse, now: Timestamp) -> Self {
        let life = answer
            .expires_in()
            .map_or(UNSAID_LIFE, |life| life.as_secs());
        let ends = now
            .as_second()
            // A life past an `i64` ends past any date there is.
            .saturating_add(i64::try_from(life).unwrap_or(i64::MAX));
        Self {
            access: SecretText::new(answer.access_token().secret().as_str()),
            refresh: answer
                .refresh_token()
                .map(|token| SecretText::new(token.secret().as_str())),
            // Likewise.
            expires_at: Timestamp::from_second(ends).unwrap_or(Timestamp::MAX),
            scopes: answer
                .scopes()
                .map(|scopes| scopes.iter().map(|scope| scope.to_string()).collect())
                .filter(|scopes: &Vec<String>| !scopes.is_empty()),
        }
    }

    /// The credential to keep. The refresh token is the one given, else `presented`, the one it
    /// was got with: an issuer that does not rotate them sends none back. `None` with neither.
    pub(super) fn credential(self, presented: Option<SecretText>) -> Option<Credential> {
        Some(Credential::OAuth {
            access: self.access,
            refresh: self.refresh.or(presented)?,
            expires_at: self.expires_at,
            granted: self.scopes,
        })
    }
}

/// Redeem the `code` that `page`'s redirect carried.
pub(super) async fn redeem(
    client: &OAuthClient,
    page: Page,
    code: AuthorizationCode,
    scopes: &[String],
    now: Timestamp,
) -> Result<Granted, CredentialError> {
    let issuing = issuing(client).set_redirect_uri(page.redirect);
    let mut exchange = issuing.exchange_code(code).set_pkce_verifier(page.verifier);
    // Only Microsoft issues a token for a part of what was agreed to, and has to be told which.
    if client.issuer == OAuthIssuer::Microsoft
        && let Some(scope) = redeem_scope(scopes)
    {
        exchange = exchange.add_extra_param("scope", scope);
    }
    let answer = exchange.request_async(&send).await;
    answer
        .map(|answer| Granted::of(&answer, now))
        .map_err(|why| failure("token exchange failed", why))
}

/// Spend `refresh` on a new access token, naming `scopes` when there are any.
pub(super) async fn renew(
    client: &OAuthClient,
    refresh: &SecretText,
    scopes: &[String],
    now: Timestamp,
) -> Result<Granted, CredentialError> {
    let issuing = issuing(client);
    let token = RefreshToken::new(refresh.expose().to_owned());
    let answer = issuing
        .exchange_refresh_token(&token)
        .add_scopes(scopes.iter().cloned().map(Scope::new))
        .request_async(&send)
        .await;
    answer
        .map(|answer| Granted::of(&answer, now))
        .map_err(|why| failure("the issuer could not renew the sign-in", why))
}

/// When `scopes` span more than one resource, the scopes a code is redeemed for.
///
/// Microsoft lets one sign-in consent to several resources (Exchange's IMAP and Graph's
/// `Mail.Send`) but issues each access token for one, and refuses to redeem such a code without
/// being told which (`AADSTS28003`). The first resource named is the one the sign-in is for; the
/// others are reached later by refreshing with their scopes. Scopes that belong to no resource
/// (`offline_access`, `openid`) go with it. One resource, or none: `None`.
pub(super) fn redeem_scope(scopes: &[String]) -> Option<String> {
    let resource = |scope: &String| -> Option<String> {
        let rest = scope.strip_prefix("https://")?;
        rest.split('/').next().map(str::to_owned)
    };
    let resources: Vec<String> = scopes.iter().filter_map(resource).collect();
    let first = resources.first()?;
    if resources.iter().all(|r| r == first) {
        return None;
    }
    let chosen: Vec<&str> = scopes
        .iter()
        .filter(|scope| resource(scope).is_none_or(|r| r == *first))
        .map(String::as_str)
        .collect();
    Some(chosen.join(" "))
}

/// Why a request to a token endpoint brought no tokens.
#[derive(Debug, thiserror::Error)]
enum Undelivered {
    /// It answered with a status that is not success.
    #[error("the token endpoint answered {status}")]
    Refused { status: StatusCode, body: Vec<u8> },
    /// It did not answer.
    #[error(transparent)]
    Unreached(#[from] mail_net::NetError),
    /// It answered past [`MAX_ANSWER`].
    #[error("the token endpoint answered at length")]
    TooLong,
}

/// Send one of `oauth2`'s requests. A status that is not success is an error here, because
/// `oauth2` reports it without the number, and the number says whether to sign in again.
async fn send(request: HttpRequest) -> Result<HttpResponse, Undelivered> {
    let unreached = |why| mail_net::NetError::connect("the token endpoint", why);
    let http = mail_net::http::token_client()?;
    let request = reqwest::Request::try_from(request).map_err(unreached)?;
    let answer = http.execute(request).await.map_err(unreached)?;
    let status = answer.status();
    let body = body_up_to(answer, MAX_ANSWER)
        .await
        .map_err(|why| match why {
            BodyError::TooLarge(_) => Undelivered::TooLong,
            BodyError::Read(why) => unreached(why).into(),
        })?;
    if !status.is_success() {
        return Err(Undelivered::Refused { status, body });
    }
    // The body alone: whatever type the issuer labels it, it is JSON or it is unreadable.
    Ok(HttpResponse::new(body))
}

/// What a failed exchange means. Only the issuer's own refusal is a sign-in to ask for: an issuer
/// that cannot be reached this minute has refused nothing, and calling it a rejected sign-in would
/// stop a watch that only had to wait.
fn failure(
    what: &'static str,
    why: RequestTokenError<Undelivered, BasicErrorResponse>,
) -> CredentialError {
    let (fault, said) = match why {
        RequestTokenError::Request(Undelivered::Refused { status, body }) => refusal(status, &body),
        RequestTokenError::Request(Undelivered::Unreached(why)) => {
            log::debug!("{what}: {why}");
            (ExchangeFault::Unreachable, None)
        }
        RequestTokenError::Request(Undelivered::TooLong)
        | RequestTokenError::ServerResponse(_)
        | RequestTokenError::Parse(..)
        | RequestTokenError::Other(_) => (ExchangeFault::Unreadable, None),
    };
    CredentialError::Exchange { what, fault, said }
}

/// What an answer of `status` says, and the issuer's own words when it gave any.
fn refusal(status: StatusCode, body: &[u8]) -> (ExchangeFault, Option<String>) {
    #[derive(Default, serde::Deserialize)]
    struct Said {
        error: Option<String>,
        error_description: Option<String>,
    }
    // A body that is not OAuth's (a proxy's page) says nothing.
    let said: Said = serde_json::from_slice(body).unwrap_or_default();
    let fault = match (status.as_u16(), said.error.as_deref()) {
        // Ask again later, in the issuer's own code or by the status.
        (429 | 500..=599, _) | (_, Some("temporarily_unavailable" | "server_error")) => {
            ExchangeFault::Unreachable
        }
        (401, _) => ExchangeFault::Refused,
        // The answers about the grant, the client, what was asked or what the person has to
        // do: none is different for waiting.
        (
            400 | 403,
            Some(
                "invalid_grant"
                | "invalid_client"
                | "unauthorized_client"
                | "invalid_scope"
                | "consent_required"
                | "interaction_required"
                | "access_denied",
            ),
        ) => ExchangeFault::Refused,
        _ => ExchangeFault::Unreadable,
    };
    let words = [said.error_description, said.error]
        .into_iter()
        .flatten()
        .map(|text| shown(&text))
        .find(|text| !text.is_empty());
    (fault, words)
}

/// Text from the network made safe to show: no control characters, and no more than
/// [`MAX_SAID`] of it.
pub(crate) fn shown(text: &str) -> String {
    let kept: String = text
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_SAID)
        .collect();
    kept.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scopes(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    fn asked(issuer: OAuthIssuer, scopes: &[String]) -> Vec<(String, String)> {
        let redirect = RedirectUrl::new("http://127.0.0.1:4000".to_owned()).unwrap();
        let client = crate::clients::entry(&issuer, "cid", None).unwrap();
        let page = page(&client, scopes, None, redirect);
        page.url.query_pairs().into_owned().collect()
    }

    fn value(pairs: &[(String, String)], name: &str) -> Option<String> {
        let found = pairs.iter().find(|(k, _)| k == name);
        found.map(|(_, v)| v.clone())
    }

    #[test]
    fn the_page_asks_for_a_code_with_a_challenge_and_google_for_a_refresh_token() {
        let google = asked(
            OAuthIssuer::Google,
            &scopes(&["https://mail.google.com/", "email"]),
        );
        for (name, wanted) in [
            ("response_type", "code"),
            ("client_id", "cid"),
            ("redirect_uri", "http://127.0.0.1:4000"),
            ("scope", "https://mail.google.com/ email"),
            ("code_challenge_method", "S256"),
            ("access_type", "offline"),
            ("prompt", "consent"),
            ("include_granted_scopes", "true"),
        ] {
            assert_eq!(value(&google, name).as_deref(), Some(wanted), "{name}");
        }
        for name in ["state", "code_challenge"] {
            assert!(
                value(&google, name).is_some_and(|v| v.len() >= 22),
                "{name}"
            );
        }
        let microsoft = asked(OAuthIssuer::Microsoft, &scopes(&["offline_access"]));
        assert_eq!(value(&microsoft, "access_type"), None);
        assert_eq!(value(&microsoft, "prompt"), None);
    }

    /// Only the issuer's own no is a sign-in to ask for.
    #[test]
    fn a_refusal_is_told_from_an_outage_and_from_an_answer_that_is_neither() {
        use ExchangeFault::{Refused, Unreachable, Unreadable};
        for (status, body, fault, said) in [
            (
                400,
                r#"{"error":"invalid_grant"}"#,
                Refused,
                Some("invalid_grant"),
            ),
            (
                400,
                r#"{"error":"invalid_grant","error_description":"Token has been\u0007 revoked. "}"#,
                Refused,
                Some("Token has been revoked."),
            ),
            (401, "", Refused, None),
            (
                400,
                r#"{"error":"invalid_client"}"#,
                Refused,
                Some("invalid_client"),
            ),
            (
                400,
                r#"{"error":"invalid_scope","error_description":""}"#,
                Refused,
                Some("invalid_scope"),
            ),
            (
                400,
                r#"{"error":"unauthorized_client","error_description":"Not this client."}"#,
                Refused,
                Some("Not this client."),
            ),
            (
                400,
                r#"{"error":"consent_required"}"#,
                Refused,
                Some("consent_required"),
            ),
            (
                400,
                r#"{"error":"interaction_required"}"#,
                Refused,
                Some("interaction_required"),
            ),
            (
                400,
                r#"{"error":"access_denied"}"#,
                Refused,
                Some("access_denied"),
            ),
            (
                400,
                r#"{"error":"server_error"}"#,
                Unreachable,
                Some("server_error"),
            ),
            (
                400,
                r#"{"error":"temporarily_unavailable"}"#,
                Unreachable,
                Some("temporarily_unavailable"),
            ),
            (429, "", Unreachable, None),
            (503, "<html>down</html>", Unreachable, None),
            (302, "", Unreadable, None),
            (404, "<html></html>", Unreadable, None),
        ] {
            let got = refusal(StatusCode::from_u16(status).unwrap(), body.as_bytes());
            assert_eq!(got, (fault, said.map(str::to_owned)), "{status} {body}");
        }
        let long = format!(
            r#"{{"error":"x","error_description":"{}"}}"#,
            "é".repeat(500)
        );
        let (_, said) = refusal(StatusCode::BAD_REQUEST, long.as_bytes());
        assert_eq!(said.unwrap().chars().count(), MAX_SAID);
    }

    #[test]
    fn a_code_is_sent_only_over_https_or_to_this_computer() {
        for (url, good) in [
            ("https://login.example/token", true),
            ("https://login.example:8443/a/token", true),
            ("http://127.0.0.1:9000/token", true),
            ("http://[::1]:9000/token", true),
            ("http://localhost/token", true),
            ("http://login.example/token", false),
            ("http://localhost.example/token", false),
            ("https://user:pw@login.example/token", false),
            ("https://login.example/token?to=x", false),
            ("ftp://login.example/token", false),
            ("not a url", false),
        ] {
            let parsed = Endpoints::parse("https://login.example/authorize", url);
            assert_eq!(parsed.is_ok(), good, "{url}");
        }
    }

    #[test]
    fn a_code_for_two_resources_is_redeemed_for_the_first() {
        let two = scopes(&[
            "https://outlook.office.com/IMAP.AccessAsUser.All",
            "offline_access",
            "https://graph.microsoft.com/Mail.Send",
        ]);
        assert_eq!(
            redeem_scope(&two).as_deref(),
            Some("https://outlook.office.com/IMAP.AccessAsUser.All offline_access")
        );
        let one = scopes(&["https://mail.google.com/", "email"]);
        assert_eq!(redeem_scope(&one), None);
        assert_eq!(redeem_scope(&scopes(&["openid"])), None);
    }
}
