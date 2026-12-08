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

impl Class {
    /// What to do about it. `fatal` is what a [`Class::Permanent`] refusal says to the person.
    pub fn retry(self, fatal: impl FnOnce() -> String) -> Retry {
        match self {
            Class::Unauthorized => Retry::NeedsReauth,
            Class::Throttled { after } => Retry::After(after.unwrap_or(WAIT)),
            Class::Transient => Retry::After(WAIT),
            Class::Permanent => Retry::Fatal(fatal()),
        }
    }
}

/// The wait a response's `Retry-After` asks for (RFC 9110 §10.2.3), as of `now`.
///
/// Either delay-seconds or an HTTP-date; a date already past is no wait at all. A header that is
/// neither is not there.
pub fn retry_after_at(headers: &HeaderMap, now: Timestamp) -> Option<Duration> {
    let value = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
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
    fn delay_seconds_are_read() {
        let now = at("2026-12-09T10:00:00Z");
        assert_eq!(
            retry_after_at(&header(" 120 "), now),
            Some(Duration::from_secs(120))
        );
    }

    #[test]
    fn an_http_date_is_a_wait_from_now_and_a_past_one_is_none() {
        let now = at("2026-12-09T10:00:00Z");
        // 2026-12-09 is a Wednesday.
        let later = header("Wed, 09 Dec 2026 10:02:30 GMT");
        assert_eq!(retry_after_at(&later, now), Some(Duration::from_secs(150)));
        let past = header("Wed, 09 Dec 2026 09:00:00 GMT");
        assert_eq!(retry_after_at(&past, now), Some(Duration::ZERO));
    }

    #[test]
    fn what_is_neither_is_absent() {
        let now = at("2026-12-09T10:00:00Z");
        assert_eq!(retry_after_at(&header("soon"), now), None);
        assert_eq!(retry_after_at(&HeaderMap::new(), now), None);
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
            classify(429, after).retry(String::new),
            Retry::After(Duration::from_secs(9))
        );
        assert_eq!(classify(502, None).retry(String::new), Retry::After(WAIT));
    }
}
