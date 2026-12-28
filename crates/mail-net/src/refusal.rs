//! What an HTTP refusal asks of the caller: the one place a status and a `Retry-After` become a
//! [`Class`], and from it a [`Retry`].
//!
//! Microsoft Graph, JMAP, CardDAV and a list's unsubscribe page each refuse in their own words,
//! and each site keeps its words and the statuses that are its own (Graph's `403` names a
//! permission, a subscription's `400` waits six hours). What it shares is this: a `401` is a
//! sign-in, a `429` is "slow down", a `503` or `504` with a `Retry-After` is the same, any other
//! `5xx` is a server having a bad minute, and anything else will be answered the same next time.

use jiff::Timestamp;
use mail_domain::Retry;
use reqwest::header::{HeaderMap, RETRY_AFTER};
use std::time::Duration;

/// How long a throttled or failing server is left alone when it did not say.
pub const WAIT: Duration = Duration::from_secs(60);

/// What a refusal's status means, before a site says it in its own words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// `401`: the credential was not accepted.
    Unauthorized,
    /// `429`, or `503`/`504` that said when to come back: wait that long, or [`WAIT`].
    Throttled { after: Option<Duration> },
    /// Any other `5xx`: the server is broken this minute and may not be the next.
    Transient,
    /// Anything else: asking again changes nothing.
    Permanent,
}

/// `status`, as refused with `after` from the `Retry-After` header.
pub fn classify(status: u16, after: Option<Duration>) -> Class {
    match status {
        401 => Class::Unauthorized,
        429 => Class::Throttled { after },
        503 | 504 if after.is_some() => Class::Throttled { after },
        500..=599 => Class::Transient,
        _ => Class::Permanent,
    }
}

/// Whether the refusal is a gateway's word for a server behind it that did not answer (`502`,
/// `504`), which leaves open whether that server did what was asked. One that says when to come
/// back is turning the request away.
pub fn from_gateway(status: u16, after: Option<Duration>) -> bool {
    matches!(status, 502 | 504) && after.is_none()
}

impl Class {
    /// What to do about it.
    pub fn retry(self) -> Retry {
        match self {
            Class::Unauthorized => Retry::NeedsReauth,
            Class::Throttled { after } => Retry::After(after.unwrap_or(WAIT)),
            Class::Transient => Retry::After(WAIT),
            Class::Permanent => Retry::Fatal,
        }
    }
}

/// The wait a response's `Retry-After` asks for (RFC 9110 §10.2.3), as of `now`.
///
/// Either delay-seconds or an HTTP-date; a date already past is no wait at all. A header that is
/// neither is not there.
pub fn retry_after_at(headers: &HeaderMap, now: Timestamp) -> Option<Duration> {
    // a header that is not text is not there
    let value = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    // a header that is neither seconds nor a date is not there
    let date = jiff::fmt::rfc2822::parse(value).ok()?.timestamp();
    let wait = date.duration_since(now).as_secs().max(0);
    Some(Duration::from_secs(wait.unsigned_abs()))
}

/// [`retry_after_at`] for `response`, as of now.
pub fn retry_after(response: &reqwest::Response) -> Option<Duration> {
    retry_after_at(response.headers(), Timestamp::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(value: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(RETRY_AFTER, value.parse().unwrap());
        headers
    }

    fn at(text: &str) -> Timestamp {
        text.parse().unwrap()
    }

    #[test]
    fn retry_after_is_a_delay_or_a_date_and_anything_else_is_absent() {
        let now = at("2026-12-09T10:00:00Z");
        let secs = |n| Some(Duration::from_secs(n));
        // 2026-12-09 is a Wednesday.
        let cases = [
            ("delay seconds", header(" 120 "), secs(120)),
            (
                "a date ahead",
                header("Wed, 09 Dec 2026 10:02:30 GMT"),
                secs(150),
            ),
            (
                "a date past",
                header("Wed, 09 Dec 2026 09:00:00 GMT"),
                Some(Duration::ZERO),
            ),
            ("neither", header("soon"), None),
            ("no header", HeaderMap::new(), None),
        ];
        for (name, headers, want) in cases {
            assert_eq!(retry_after_at(&headers, now), want, "{name}");
        }
    }

    #[test]
    fn a_status_is_classified() {
        let after = Some(Duration::from_secs(9));
        assert_eq!(classify(401, None), Class::Unauthorized);
        assert_eq!(classify(429, None), Class::Throttled { after: None });
        assert_eq!(classify(503, after), Class::Throttled { after });
        assert_eq!(classify(503, None), Class::Transient);
        assert_eq!(classify(500, after), Class::Transient);
        assert_eq!(classify(404, None), Class::Permanent);
        assert_eq!(
            classify(429, after).retry(),
            Retry::After(Duration::from_secs(9))
        );
        assert_eq!(classify(502, None).retry(), Retry::After(WAIT));
    }
}
