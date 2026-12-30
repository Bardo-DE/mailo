//! The listener a browser sign-in comes back to (RFC 8252 §7.3): 127.0.0.1 only, on a port the
//! system chose, for as long as the sign-in waits.

use oauth2::{AuthorizationCode, CsrfToken, RedirectUrl};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// The most of one request that is read.
const MAX_REQUEST: u64 = 8 * 1024;

/// How many requests that are not the answer (a wrong `state`, a page icon, a probe) are put up
/// with before the sign-in ends.
const MAX_STRAYS: usize = 8;

/// How long one connection may take to send its request.
const READ_WAIT: Duration = Duration::from_secs(5);

/// Why the browser brought no code.
#[derive(Debug, thiserror::Error)]
pub enum LoopbackError {
    /// The issuer sent the browser back with an error.
    #[error("the issuer refused: {0}")]
    Refused(Declined),
    /// Nobody came before the wait ran out.
    #[error("timed out waiting for the browser")]
    TimedOut,
    /// The right sign-in came back with no code in it.
    #[error("no code")]
    NoCode,
    /// Too many requests came that were not this sign-in's answer.
    #[error("not a redirect request")]
    Strays,
    #[error("could not accept the browser's connection")]
    Accept(#[source] std::io::Error),
}

/// What an issuer said when it sent the browser back with an error. Its words are a
/// stranger's: cleaned of control characters and cut short.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declined {
    /// The error code (RFC 6749 §4.1.2.1).
    pub error: String,
    /// The issuer's sentence about it, when it gave one.
    pub description: Option<String>,
}

impl Declined {
    /// Whether this is the person saying no: the plain `access_denied`, or Microsoft's code for
    /// a consent declined. A tenant or an app registration that will not allow the sign-in
    /// answers `access_denied` too, and says why.
    pub fn by_the_person(&self) -> bool {
        self.error == "access_denied"
            && self
                .description
                .as_deref()
                .is_none_or(|why| why.contains("AADSTS65004"))
    }
}

impl std::fmt::Display for Declined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.description.as_deref().unwrap_or(&self.error))
    }
}

#[derive(Debug)]
pub(super) struct Loopback {
    listener: TcpListener,
    redirect: RedirectUrl,
}

/// What one request was.
enum Visit {
    Answer(Result<AuthorizationCode, LoopbackError>),
    Stray,
}

impl Loopback {
    /// Bound to 127.0.0.1, never the wildcard, which would take a code from the whole network.
    pub(super) async fn bind() -> std::io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        // With no trailing slash: an issuer that compares the address byte for byte has it
        // registered this way.
        let address = format!("http://{}", listener.local_addr()?);
        let redirect = RedirectUrl::new(address)
            .unwrap_or_else(|_| unreachable!("a socket address after http:// is a URL"));
        Ok(Self { listener, redirect })
    }

    /// Where the issuer sends the browser back to.
    pub(super) fn redirect(&self) -> RedirectUrl {
        self.redirect.clone()
    }

    /// Wait for the redirect that carries `state`, for at most `wait`. Drop the future to stop:
    /// the port closes with it.
    pub(super) async fn code(
        self,
        state: &CsrfToken,
        wait: Duration,
    ) -> Result<AuthorizationCode, LoopbackError> {
        tokio::time::timeout(wait, self.answered(state))
            .await
            .unwrap_or(Err(LoopbackError::TimedOut))
    }

    async fn answered(self, state: &CsrfToken) -> Result<AuthorizationCode, LoopbackError> {
        for _ in 0..MAX_STRAYS {
            let (browser, _) = self
                .listener
                .accept()
                .await
                .map_err(LoopbackError::Accept)?;
            let visit = tokio::time::timeout(READ_WAIT, serve(browser, state))
                .await
                // One that sent nothing in time was not the browser with the answer.
                .unwrap_or(Visit::Stray);
            if let Visit::Answer(answer) = visit {
                return answer;
            }
        }
        Err(LoopbackError::Strays)
    }
}

/// Read one request, tell the person how it went, and say what it was.
async fn serve(mut browser: TcpStream, state: &CsrfToken) -> Visit {
    let visit = match target(&mut browser).await {
        Some(target) => read(&target, state),
        None => Visit::Stray,
    };
    // Fixed words: nothing of the request is put on the page.
    let words = match &visit {
        Visit::Answer(Ok(_)) => "Signed in. You can close this tab.",
        Visit::Answer(Err(LoopbackError::Refused(_))) => "Authorization was declined.",
        Visit::Answer(Err(_)) | Visit::Stray => "Not what this port is for.",
    };
    let page = format!("<!doctype html><meta charset=utf-8><p>{words}");
    let answer = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{page}",
        page.len()
    );
    let told = async {
        browser.write_all(answer.as_bytes()).await?;
        browser.shutdown().await
    };
    if let Err(why) = told.await {
        log::debug!("the sign-in's browser left before it was told: {why}");
    }
    visit
}

/// What a whole `GET` request asks for, or `None` when it is not one. Read to its end, so closing
/// the connection does not take the answer with it.
async fn target(browser: &mut TcpStream) -> Option<String> {
    let mut lines = BufReader::new(browser.take(MAX_REQUEST)).lines();
    // A request that stops or is not text is not one.
    let first = lines.next_line().await.ok()??;
    // As above.
    while !lines.next_line().await.ok()??.is_empty() {}
    let mut words = first.split(' ');
    match (words.next(), words.next(), words.next(), words.next()) {
        (Some("GET"), Some(target), Some("HTTP/1.1" | "HTTP/1.0"), None) => Some(target.to_owned()),
        _ => None,
    }
}

/// What a request for `target` carries. The `state` is checked before anything else is believed,
/// an issuer's error included: a refusal nobody asked for is as foreign as a code nobody asked for.
fn read(target: &str, state: &CsrfToken) -> Visit {
    let query = target.split_once('?').map_or("", |(_, query)| query);
    let value = |name: &str| {
        url::form_urlencoded::parse(query.as_bytes())
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    };
    if !value("state").is_some_and(|given| CsrfToken::new(given) == *state) {
        return Visit::Stray;
    }
    Visit::Answer(match (value("error"), value("code")) {
        (Some(error), _) => Err(LoopbackError::Refused(Declined {
            error: crate::oauth::shown(&error),
            description: value("error_description")
                .map(|said| crate::oauth::shown(&said))
                .filter(|said| !said.is_empty()),
        })),
        (None, Some(code)) if !code.is_empty() => Ok(AuthorizationCode::new(code)),
        _ => Err(LoopbackError::NoCode),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Make each of `requests` in turn, as a browser would, and give back what the sign-in got and
    /// what each request was answered.
    async fn visit(
        requests: &[&str],
        wait: Duration,
    ) -> (Result<AuthorizationCode, LoopbackError>, Vec<String>) {
        let loopback = Loopback::bind().await.unwrap();
        let address = loopback.redirect().url().socket_addrs(|| None).unwrap()[0];
        assert!(address.ip().is_loopback());
        let state = CsrfToken::new("right".to_owned());
        let visits = async {
            let mut answers = Vec::new();
            for request in requests {
                let mut browser = TcpStream::connect(address).await.unwrap();
                browser.write_all(request.as_bytes()).await.unwrap();
                let mut answer = String::new();
                browser.read_to_string(&mut answer).await.unwrap();
                answers.push(answer);
            }
            answers
        };
        tokio::join!(loopback.code(&state, wait), visits)
    }

    const LONG: Duration = Duration::from_secs(20);

    #[tokio::test]
    async fn strays_are_told_so_and_the_answer_after_them_is_taken() {
        let (got, told) = visit(
            &[
                "GET /icon.png HTTP/1.1\r\n\r\n",
                "GET /?code=stolen&state=wrong HTTP/1.1\r\n\r\n",
                "GET /?error=access_denied HTTP/1.1\r\n\r\n",
                "POST /?code=c&state=right HTTP/1.1\r\n\r\n",
                "\x16\x03\x01\r\n\r\n",
                "GET /?code=a%2Fb+c&state=right HTTP/1.1\r\nHost: x\r\n\r\n",
            ],
            LONG,
        )
        .await;
        assert_eq!(got.unwrap().secret(), "a/b c");
        let (last, strays) = told.split_last().unwrap();
        assert!(last.ends_with("You can close this tab."), "{last}");
        for told in strays {
            assert!(told.ends_with("Not what this port is for."), "{told}");
        }
    }

    #[tokio::test]
    async fn the_issuers_no_ends_the_wait_and_is_not_put_on_the_page() {
        let (got, told) = visit(
            &["GET /?error=%3Cb%3Eno&state=right HTTP/1.1\r\n\r\n"],
            LONG,
        )
        .await;
        assert!(matches!(got, Err(LoopbackError::Refused(said)) if said.error == "<b>no"));
        assert!(!told[0].contains("<b>"), "{}", told[0]);
    }

    #[tokio::test]
    async fn only_a_plain_no_is_the_persons_own() {
        for (query, mine, words) in [
            ("error=access_denied", true, "access_denied"),
            (
                "error=access_denied&error_description=AADSTS65004%3A+User+declined",
                true,
                "AADSTS65004: User declined",
            ),
            (
                "error=access_denied&error_description=AADSTS50105%3A+Not+assigned",
                false,
                "AADSTS50105: Not assigned",
            ),
            (
                "error=server_error&error_description=",
                false,
                "server_error",
            ),
        ] {
            let request = format!("GET /?{query}&state=right HTTP/1.1\r\n\r\n");
            let (got, _) = visit(&[&request], LONG).await;
            let Err(LoopbackError::Refused(said)) = got else {
                panic!("{got:?}")
            };
            assert_eq!(
                (said.by_the_person(), said.to_string()),
                (mine, words.to_owned()),
                "{query}"
            );
        }
    }

    #[tokio::test]
    async fn the_right_sign_in_without_a_code_ends_the_wait() {
        let (got, _) = visit(&["GET /?code=&state=right HTTP/1.1\r\n\r\n"], LONG).await;
        assert!(matches!(got, Err(LoopbackError::NoCode)));
    }

    #[tokio::test]
    async fn the_port_is_not_held_open_by_strays_or_by_nobody() {
        let (got, _) = visit(&["GET / HTTP/1.1\r\n\r\n"; MAX_STRAYS], LONG).await;
        assert!(matches!(got, Err(LoopbackError::Strays)));
        let (got, _) = visit(&[], Duration::from_millis(50)).await;
        assert!(matches!(got, Err(LoopbackError::TimedOut)));
    }

    #[tokio::test]
    async fn a_request_past_the_limit_is_a_stray() {
        let long = format!(
            "GET /?code=c&state=right HTTP/1.1\r\nX: {}\r\n\r\n",
            "x".repeat(MAX_REQUEST as usize)
        );
        let cut = &long[..MAX_REQUEST as usize];
        let (got, _) = visit(&[cut, "GET /?code=c&state=right HTTP/1.1\r\n\r\n"], LONG).await;
        assert!(got.is_ok());
    }
}
