use crate::{Error, ErrorKind};
use std::fmt;
use std::str::FromStr;

/// An absolute `https:` URL with a host and no credentials in it.
///
/// The only thing a one-click unsubscribe `POST` or a BIMI fetch should accept, so a plain
/// `http:` target is a type error rather than a check someone can forget. Credentials are
/// refused because RFC 8058 forbids the request from carrying any, and a URL with `user:pass@`
/// would make an HTTP client send them.
///
/// ```
/// use email_headers::HttpsUrl;
///
/// let url: HttpsUrl = "https://example.test/u/abc".parse().unwrap();
/// assert_eq!(url.as_str(), "https://example.test/u/abc");
/// assert!("http://example.test/".parse::<HttpsUrl>().is_err());
/// assert!("https://user:pw@example.test/".parse::<HttpsUrl>().is_err());
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HttpsUrl(String);

impl HttpsUrl {
    /// The URL, normalized as the `url` crate writes it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for HttpsUrl {
    type Err = Error;

    /// `raw`, if it is an `https:` URL with a host and no credentials.
    fn from_str(raw: &str) -> Result<HttpsUrl, Error> {
        let bad = || Error::new(ErrorKind::NotHttpsUrl);
        let url = url::Url::parse(raw).map_err(|_| bad())?;
        let usable = url.scheme() == "https"
            && url.host_str().is_some_and(|host| !host.is_empty())
            && url.username().is_empty()
            && url.password().is_none();
        usable.then(|| HttpsUrl(url.into())).ok_or_else(bad)
    }
}

impl TryFrom<&str> for HttpsUrl {
    type Error = Error;

    fn try_from(raw: &str) -> Result<HttpsUrl, Error> {
        raw.parse()
    }
}

impl AsRef<str> for HttpsUrl {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for HttpsUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
