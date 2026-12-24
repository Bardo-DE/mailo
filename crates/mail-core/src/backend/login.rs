//! Signing in to a server asked over HTTPS: whose credential, in which header, and once more when
//! it is refused and can be renewed.

use super::Error;
use crate::net::NetError;
use crate::secrets::tokens::{AfterRefusal, Token, TokenSource};
use crate::secrets::{Credential, UnusableCredential};
use mail_domain::HttpAuth;
use std::fmt;
use std::sync::Arc;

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

/// How requests sign in: whose tokens it presents, and in which header.
pub struct Login {
    tokens: Arc<dyn TokenSource>,
    token: Token,
    how: How,
    username: String,
}

/// What a credential may be, and the header it goes in.
#[derive(Debug, Clone, Copy)]
enum How {
    Header(HttpAuth),
    /// Microsoft Graph's token, which no password stands in for.
    Graph,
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
            token: Token::Incoming,
            how: How::Header(how),
            username,
        }
    }

    /// Microsoft Graph's token, whether the account reads through Graph or only sends.
    pub fn graph(tokens: Arc<dyn TokenSource>) -> Self {
        Self {
            tokens,
            token: Token::Sending,
            how: How::Graph,
            username: String::new(),
        }
    }

    /// The credential to present now, as the header the plan says it travels in.
    async fn auth(&self) -> Result<Auth, Error> {
        Ok(match (self.tokens.current(self.token).await?, self.how) {
            (Credential::Password(password), How::Header(HttpAuth::Basic)) => Auth::Basic {
                username: self.username.clone(),
                password: password.expose().to_owned(),
            },
            (Credential::Password(token), How::Header(HttpAuth::Bearer)) => {
                Auth::Bearer(token.expose().to_owned())
            }
            (Credential::OAuth { access, .. }, _) => Auth::Bearer(access.expose().to_owned()),
            (_, How::Graph) => return Err(UnusableCredential::GraphNeedsToken.into()),
            // A pasted JMAP API token is a bearer whatever the plan's header says: there is
            // no username to pair it with for Basic.
            (Credential::Bearer(token), _) => Auth::Bearer(token.expose().to_owned()),
            // Not a sign-in: an API key or key pair is never kept under this purpose.
            (Credential::ApiKey(_), _) => {
                return Err(UnusableCredential::NotAPasswordOrToken.into());
            }
        })
    }

    /// Send what `request` builds, and once more if its credential is refused and there is
    /// another. A `401` is refused before it is acted on, so sending it again does nothing twice.
    pub async fn send(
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
        self.tokens.ahead(self.token).await?;
        let presented = self.auth().await?;
        let first = once(&presented).await?;
        if first.status() != reqwest::StatusCode::UNAUTHORIZED {
            return Ok(first);
        }
        // Renewed already by a request that ran beside this one, or to be renewed now.
        let last = if self.auth().await? != presented {
            once(&self.auth().await?).await?
        } else {
            match self.tokens.after_refusal(self.token).await? {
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

#[cfg(test)]
mod tests {
    use super::Auth;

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
