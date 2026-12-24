//! Asking Microsoft Graph over HTTPS, signed in.

use super::error::{Asked, GraphError, Refused};
use crate::backend::Error;
use crate::backend::login::Login;
use crate::net::NetError;
use crate::net::http::{MAX_DOCUMENT, MAX_REFUSAL, body_up_to, text_up_to};
use crate::net::refusal::retry_after;
use crate::secrets::TokenSource;
use reqwest::{Method, RequestBuilder, Response, header};
use serde_json::Value;
use std::sync::Arc;

/// Who Graph is, in an error.
pub(super) const GRAPH: &str = "Microsoft Graph";

/// Graph for one signed-in user.
#[derive(Debug)]
pub struct Client {
    /// `…/v1.0/me`: Graph's, except under test.
    me: String,
    http: reqwest::Client,
    login: Login,
}

impl Client {
    /// Graph at its own address, presenting the tokens `tokens` gives.
    pub fn new(tokens: Arc<dyn TokenSource>) -> Result<Self, Error> {
        Ok(Self {
            me: mail_domain::providers::graph().me.as_str().to_owned(),
            http: crate::net::http::http_client()?,
            login: Login::bearer(tokens),
        })
    }

    /// Ask `me` instead of Graph: a test's own listener.
    pub fn at(mut self, me: impl Into<String>) -> Self {
        self.me = me.into();
        self
    }

    /// `…/me/<rest>`.
    pub(super) fn url(&self, rest: &str) -> String {
        format!("{}/{rest}", self.me)
    }

    /// Graph's `$batch`, which is beside `/me` and not under it.
    pub(super) fn batch(&self) -> String {
        format!("{}/$batch", self.me.trim_end_matches("/me"))
    }

    /// Send what `request` builds, for `asked`. Only an answer of acceptance is returned.
    pub(super) async fn send(
        &self,
        asked: Asked,
        request: impl Fn(&reqwest::Client) -> RequestBuilder,
    ) -> Result<Response, Error> {
        accepted(asked, self.login.send(GRAPH, || request(&self.http)).await?).await
    }

    /// One request, with `body` as JSON where it has one.
    pub(super) async fn ask(
        &self,
        asked: Asked,
        method: Method,
        url: &str,
        body: Option<&Value>,
    ) -> Result<Response, Error> {
        self.send(asked, |http| {
            let request = http.request(method.clone(), url);
            match body {
                Some(body) => request.json(body),
                // A POST with no body still says so, or an HTTP/1.1 server may refuse it with
                // `411 Length Required`.
                None if method == Method::POST => request.header(header::CONTENT_LENGTH, "0"),
                None => request,
            }
        })
        .await
    }
}

/// `response`, or the refusal it is.
pub(super) async fn accepted(asked: Asked, response: Response) -> Result<Response, Error> {
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let after = retry_after(&response);
    let text = refusal_text(response).await;
    Err(GraphError::refused(asked, status.as_u16(), &text, after).into())
}

/// `answer`, or `None` where Graph says there is nothing there (`404`): a message moved or deleted
/// since it was listed, most often.
pub(super) fn unless_gone(answer: Result<Response, Error>) -> Result<Option<Response>, Error> {
    match answer {
        Err(Error::Graph(GraphError::Refused(Refused { status: 404, .. }))) => Ok(None),
        answer => answer.map(Some),
    }
}

/// An answer's bytes, up to the largest message there is.
pub(super) async fn bytes(response: Response) -> Result<Vec<u8>, Error> {
    body_up_to(response, super::MAX_MESSAGE as usize)
        .await
        .map_err(|e| Error::Net(NetError::connect(GRAPH, e)))
}

/// An answer that has to be read, as JSON. `what` names it in the error when it is not.
pub(super) async fn json(response: Response, what: &str) -> Result<Value, Error> {
    serde_json::from_slice(&bytes(response).await?).map_err(|e| {
        Error::Proto(mail_proto::ProtoError::Malformed(format!(
            "Microsoft Graph's {what}: {e}"
        )))
    })
}

/// What Graph says of something it has done, or `Null`. Never a failure: it is done, and asking
/// again because its answer did not arrive would do it twice.
pub(super) async fn said(response: Response) -> Value {
    match text_up_to(response, MAX_DOCUMENT).await {
        Ok(text) => serde_json::from_str(&text).unwrap_or(Value::Null),
        Err(e) => {
            log::warn!("Microsoft Graph's answer could not be read: {e}");
            Value::Null
        }
    }
}

/// The words of a refusal's body, for [`GraphError::refused`] to read. Ignoring a body that does not arrive
/// is right: the status still speaks, and the refusal is never lost for want of its words.
pub(super) async fn refusal_text(response: reqwest::Response) -> String {
    let text = text_up_to(response, MAX_REFUSAL).await;
    // Deliberately: see above.
    text.unwrap_or_default()
}

/// What Graph's error body says, or the start of the body when it is not Graph's shape.
///
/// `{"error":{"code":"ErrorAccessDenied","message":"Access is denied. …"}}`
pub(super) fn detail(body: &str) -> String {
    serde_json::from_str::<serde_json::Value>(body)
        // a body that is no JSON has no detail to give
        .ok()
        .and_then(|v| {
            let error = v.get("error")?;
            let code = error.get("code")?.as_str()?.to_owned();
            let message = error.get("message").and_then(|m| m.as_str()).unwrap_or("");
            Some(format!("{code}: {message}"))
        })
        .unwrap_or_else(|| body.chars().take(300).collect())
}

/// A Graph id as one path segment. Ids are base64, so `/` and `+` can occur in them.
pub(super) fn segment(id: &str) -> String {
    percent_encoding::utf8_percent_encode(id, SEGMENT).to_string()
}

/// What a Graph id keeps as it is in a path segment: letters, digits and `-._~=`.
const SEGMENT: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'=');

#[cfg(test)]
mod tests {
    use super::segment;

    #[test]
    fn a_graph_id_is_one_path_segment() {
        assert_eq!(segment("AAMk/a+b=="), "AAMk%2Fa%2Bb==");
    }
}
