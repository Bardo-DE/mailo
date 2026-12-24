//! The HTTP half of JMAP: fetching the session, posting requests, moving blobs.
//!
//! Everything protocol-shaped is `mail_proto::jmap`'s; this module turns its values into HTTP
//! requests and HTTP answers back into its values, and classifies what went wrong the one way
//! the outbox can act on — `Retryable`.

use crate::backend::Error;
use crate::net::refusal::{Class, classify, retry_after};
use crate::net::{NetError, TlsError};
use crate::secrets::Credential;
use crate::secrets::UnusableCredential;
use crate::secrets::tokens::{AfterRefusal, Token, TokenSource};
use mail_domain::{HttpAuth, JmapBlobId};
use mail_proto::jmap::{self, Call, Responses, Session};
use mail_proto::{ProtoError, Refusal};
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

/// The most a JMAP answer or download is read to: a message's bytes, with room to spare, and far
/// more than any method response.
const MAX_ANSWER: usize = 256 * 1024 * 1024;

/// How requests prove who is asking. The secret is never printed.
#[derive(Clone, PartialEq, Eq)]
pub enum Auth {
    Basic { username: String, password: String },
    Bearer(String),
}

// By hand, like `Credential`'s: a derived Debug would put the password in every error chain.
impl fmt::Debug for Auth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Auth::Basic { username, .. } => f
                .debug_struct("Auth::Basic")
                .field("username", username)
                .field("password", &"<redacted>")
                .finish(),
            Auth::Bearer(_) => f.write_str("Auth::Bearer(<redacted>)"),
        }
    }
}

impl Auth {
    fn apply(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match self {
            Auth::Basic { username, password } => request.basic_auth(username, Some(password)),
            Auth::Bearer(token) => request.bearer_auth(token),
        }
    }
}

/// A fetched session, and what is needed to use it.
#[derive(Debug, Clone)]
pub struct Client {
    http: reqwest::Client,
    login: Arc<Login>,
    pub session: Session,
}

/// How a session signs in: whose tokens it presents, and in which header.
pub struct Login {
    tokens: Arc<dyn TokenSource>,
    how: HttpAuth,
    username: String,
}

impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Login")
            .field("username", &self.username)
            .finish_non_exhaustive()
    }
}

impl Login {
    pub fn new(tokens: Arc<dyn TokenSource>, how: HttpAuth, username: String) -> Self {
        Self {
            tokens,
            how,
            username,
        }
    }

    /// The credential to present now, as the header the plan says it travels in.
    async fn auth(&self) -> Result<Auth, Error> {
        Ok(
            match (self.tokens.current(Token::Incoming).await?, self.how) {
                (Credential::Password(password), HttpAuth::Basic) => Auth::Basic {
                    username: self.username.clone(),
                    password: password.expose().to_owned(),
                },
                (Credential::Password(token), HttpAuth::Bearer) => {
                    Auth::Bearer(token.expose().to_owned())
                }
                (Credential::OAuth { access, .. }, _) => Auth::Bearer(access.expose().to_owned()),
                // A pasted JMAP API token is a bearer whatever the plan's header says: there is
                // no username to pair it with for Basic.
                (Credential::Bearer(token), _) => Auth::Bearer(token.expose().to_owned()),
                // Not a sign-in: an API key or key pair is never kept under this purpose.
                (Credential::ApiKey(_), _) => {
                    return Err(UnusableCredential::NotAPasswordOrToken.into());
                }
            },
        )
    }

    /// Send what `request` builds, and once more if its credential is refused and there is
    /// another. A `401` is refused before it is acted on, so sending it again does nothing twice.
    async fn send(
        &self,
        what: &'static str,
        request: impl Fn() -> reqwest::RequestBuilder,
    ) -> Result<reqwest::Response, Error> {
        let once = async |auth: &Auth| {
            auth.apply(request())
                .send()
                .await
                .map_err(|e| Error::Net(NetError::connect(what, e)))
        };
        self.tokens.ahead(Token::Incoming).await?;
        let presented = self.auth().await?;
        let first = once(&presented).await?;
        if first.status() != reqwest::StatusCode::UNAUTHORIZED {
            return Ok(first);
        }
        // Renewed already by a request that ran beside this one, or to be renewed now.
        let last = if self.auth().await? != presented {
            once(&self.auth().await?).await?
        } else {
            match self.tokens.after_refusal(Token::Incoming).await? {
                AfterRefusal::TryAgain => once(&self.auth().await?).await?,
                AfterRefusal::StillRefused => first,
                AfterRefusal::NotRenewable => return Ok(first),
            }
        };
        if last.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Err(Error::RefusedFresh(what.to_owned()));
        }
        Ok(last)
    }
}

/// Whether `url` may carry a credential: HTTPS, or plain HTTP to this machine alone.
///
/// A session resource names four more URLs, and a password sent to any of them in the clear is
/// a password given away — so every one is checked, not only the one the user typed. Loopback
/// is allowed because nothing crosses a network to reach it, and it is how the tests run.
pub fn safe_url(url: &url::Url) -> Result<(), Error> {
    let loopback = match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        None => false,
    };
    if url.scheme() == "https" || (url.scheme() == "http" && loopback) {
        Ok(())
    } else {
        Err(Error::Net(NetError::Tls(TlsError::Cleartext {
            url: url.to_string(),
        })))
    }
}

/// `relative` against `base`, and checked by [`safe_url`].
fn resolve(base: &url::Url, relative: &str) -> Result<String, Error> {
    // A template's `{…}` survive `join`: they are ordinary characters until expanded.
    let url = base
        .join(relative)
        .map_err(|e| ProtoError::Malformed(format!("JMAP: {relative:?} is not a URL: {e}")))?;
    safe_url(&url)?;
    // `join` percent-encodes braces; the templates need them back to be expanded.
    Ok(url.as_str().replace("%7B", "{").replace("%7D", "}"))
}

impl Client {
    /// Fetch the session resource at `session_url` and resolve every URL it names against it.
    pub async fn connect(
        http: &reqwest::Client,
        session_url: &str,
        login: Arc<Login>,
    ) -> Result<Client, Error> {
        let url = url::Url::parse(session_url).map_err(|source| {
            Error::Net(NetError::NotAUrl {
                text: session_url.to_owned(),
                source,
            })
        })?;
        safe_url(&url)?;
        let response = login
            .send("JMAP session", || {
                http.get(url.clone())
                    .header(reqwest::header::ACCEPT, "application/json")
            })
            .await?;
        // Relative URLs in the session are relative to where it was finally found.
        let base = response.url().clone();
        let body = checked(response, "the session").await?;
        let mut session = Session::parse(&body)?;
        session.api_url = resolve(&base, &session.api_url)?;
        session.download_url = resolve(&base, &session.download_url)?;
        session.upload_url = resolve(&base, &session.upload_url)?;
        session.event_source_url = session
            .event_source_url
            .as_deref()
            .map(|u| resolve(&base, u))
            .transpose()?;
        Ok(Client {
            http: http.clone(),
            login,
            session,
        })
    }

    /// Post `calls` in one request.
    pub async fn call(&self, using: &[&str], calls: &[Call]) -> Result<Responses, Error> {
        let body = jmap::request(using, calls);
        let response = self
            .login
            .send("JMAP", || self.http.post(&self.session.api_url).json(&body))
            .await?;
        let bytes = checked(response, "a request").await?;
        Ok(Responses::parse(&bytes)?)
    }

    /// Download a blob: a message's raw RFC 5322 bytes.
    pub async fn download(&self, blob: &JmapBlobId) -> Result<Vec<u8>, Error> {
        let url = jmap::expand(
            &self.session.download_url,
            &[
                ("accountId", self.session.account.as_str()),
                ("blobId", blob.as_str()),
                ("type", "message/rfc822"),
                ("name", "message.eml"),
            ],
        );
        let response = self
            .login
            .send("JMAP download", || self.http.get(&url))
            .await?;
        checked(response, "a download").await
    }

    /// Upload `bytes` as a message; returns the blob id to import it by.
    pub async fn upload(&self, bytes: Vec<u8>) -> Result<JmapBlobId, Error> {
        let limit = self.session.limits.max_size_upload;
        if limit > 0 && bytes.len() as u64 > limit {
            return Err(Error::Proto(ProtoError::Refused {
                kind: Refusal::Permanent,
                text: format!(
                    "the message is {} MB and the server accepts at most {} MB",
                    bytes.len() / (1024 * 1024),
                    limit / (1024 * 1024)
                ),
            }));
        }
        let url = jmap::expand(
            &self.session.upload_url,
            &[("accountId", self.session.account.as_str())],
        );
        let response = self
            .login
            .send("JMAP upload", || {
                self.http
                    .post(&url)
                    .header(reqwest::header::CONTENT_TYPE, "message/rfc822")
                    .body(bytes.clone())
            })
            .await?;
        let body = checked(response, "an upload").await?;
        let value: serde_json::Value = serde_json::from_slice(&body)
            .map_err(|e| ProtoError::Malformed(format!("JMAP upload answer: {e}")))?;
        value
            .get("blobId")
            .and_then(|b| b.as_str())
            .map(JmapBlobId::from)
            .ok_or_else(|| {
                Error::Proto(ProtoError::Malformed(
                    "JMAP upload answer has no blobId".to_owned(),
                ))
            })
    }

    /// Open the event source for email and mailbox changes, pinging every `ping`.
    ///
    /// `None` when the server offers none. `http` is the caller's: an event stream is held open
    /// for as long as it lasts, so it needs a client without the per-request timeout.
    pub async fn events(
        &self,
        http: &reqwest::Client,
        ping: Duration,
    ) -> Result<Option<reqwest::Response>, Error> {
        let Some(template) = &self.session.event_source_url else {
            return Ok(None);
        };
        let url = jmap::expand(
            template,
            &[
                ("types", "Email,Mailbox"),
                ("closeafter", "no"),
                ("ping", &ping.as_secs().to_string()),
            ],
        );
        let response = self
            .login
            .send("JMAP push", || {
                http.get(&url)
                    .header(reqwest::header::ACCEPT, "text/event-stream")
            })
            .await?;
        if response.status().is_success() {
            return Ok(Some(response));
        }
        Err(refusal(response, "push").await)
    }
}

/// The body of a successful response, or the refusal an unsuccessful one means.
async fn checked(response: reqwest::Response, what: &str) -> Result<Vec<u8>, Error> {
    if response.status().is_success() {
        return crate::net::http::body_up_to(response, MAX_ANSWER)
            .await
            .map_err(|e| Error::Net(NetError::connect(format!("JMAP {what}"), e)));
    }
    Err(refusal(response, what).await)
}

/// What an unsuccessful status means, classified by the status and, for a request-level error,
/// by the problem type RFC 8620 §3.6.1 fixes — never by prose.
async fn refusal(response: reqwest::Response, what: &str) -> Error {
    let status = response.status().as_u16();
    let after = retry_after(&response);
    let body = crate::net::http::text_up_to(response, crate::net::http::MAX_REFUSAL).await;
    // A refusal's body is only its words: one that does not arrive leaves the status to speak.
    let body = body.unwrap_or_default();
    Error::Proto(proto_error(status, &body, after, what))
}

/// [`refusal`] without the network, so it can be tested.
pub(crate) fn proto_error(
    status: u16,
    body: &str,
    after: Option<Duration>,
    what: &str,
) -> ProtoError {
    let problem = serde_json::from_str::<serde_json::Value>(body)
        // a body that is no JSON gives no problem to quote
        .ok()
        .and_then(|v| v.get("type").and_then(|t| t.as_str()).map(str::to_owned));
    let text = format!(
        "JMAP {what}: HTTP {status}{}",
        problem
            .as_deref()
            .map(|p| format!(" ({p})"))
            // with no problem to quote the message ends at the status
            .unwrap_or_default()
    );
    match classify(status, after) {
        Class::Unauthorized => ProtoError::AuthRejected(text),
        Class::Throttled { after } => ProtoError::Throttled {
            reason: text,
            retry_after: after,
        },
        Class::Transient => ProtoError::Refused {
            kind: Refusal::Transient,
            text,
        },
        Class::Permanent => ProtoError::Refused {
            kind: Refusal::Permanent,
            text,
        },
    }
}

/// Where the JMAP session at `url` really is, found without sending any credential.
///
/// For `account add --jmap` with no URL: `https://<domain>/.well-known/jmap` usually redirects
/// to the provider's own host, and the user is shown that final URL before any password goes
/// there. A session resource refuses a stranger, so `401` is the answer that says one exists;
/// `200` says so too. Anything else — `404`, a redirect to plain HTTP (refused by `http`), no
/// server at all — is "not found".
pub async fn find_session(http: &reqwest::Client, url: &str) -> Result<String, Error> {
    let response = http
        .get(url)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| Error::Net(NetError::connect(format!("no JMAP session at {url}"), e)))?;
    let found = response.url().clone();
    match response.status().as_u16() {
        200 | 401 => {
            safe_url(&found)?;
            Ok(found.to_string())
        }
        status => Err(Error::Net(NetError::Status {
            at: format!("no JMAP session at {url}"),
            status,
        })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::Retry;

    #[test]
    fn a_refusal_is_classified_by_its_status() {
        const CASES: &[(u16, &str)] = &[
            (401, "reauth"),
            (429, "after"),
            (500, "after"),
            (400, "fatal"),
            (404, "fatal"),
        ];
        for (status, want) in CASES {
            let got = match crate::backend::proto_retry(&proto_error(
                *status,
                r#"{"type":"urn:ietf:params:jmap:error:limit"}"#,
                None,
                "x",
            )) {
                Retry::NeedsReauth => "reauth",
                Retry::NeedsGrant => "grant",
                Retry::After(_) => "after",
                Retry::Fatal => "fatal",
                Retry::Now => "now",
            };
            assert_eq!(got, *want, "{status}");
        }
    }

    #[test]
    fn a_password_never_goes_anywhere_in_the_clear() {
        for (url, ok) in [
            ("https://jmap.example.com/api/", true),
            ("http://127.0.0.1:8080/api/", true),
            ("http://localhost/api/", true),
            ("http://jmap.example.com/api/", false),
            ("ftp://jmap.example.com/", false),
        ] {
            assert_eq!(
                safe_url(&url::Url::parse(url).unwrap()).is_ok(),
                ok,
                "{url}"
            );
        }
    }

    #[test]
    fn templates_survive_resolution() {
        let base = url::Url::parse("https://jmap.example.com/.well-known/jmap").unwrap();
        assert_eq!(
            resolve(&base, "/download/{accountId}/{blobId}/{name}?accept={type}").unwrap(),
            "https://jmap.example.com/download/{accountId}/{blobId}/{name}?accept={type}"
        );
    }

    #[test]
    fn the_secret_is_not_in_debug_output() {
        let basic = format!(
            "{:?}",
            Auth::Basic {
                username: "me".to_owned(),
                password: "hunter2".to_owned()
            }
        );
        assert!(!basic.contains("hunter2"), "{basic}");
        assert!(!format!("{:?}", Auth::Bearer("tok".to_owned())).contains("tok"));
    }
}
