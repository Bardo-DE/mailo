//! What a mail domain may look like.

/// Whether `domain` is a plain ASCII host name: letters, digits, hyphens and dots, with no empty
/// label (no leading, trailing or doubled dot).
///
/// A name in Unicode (an internationalized domain) is not: convert it to its `xn--` form first.
/// For deciding what may be written into a `Message-ID` or looked up in DNS, not whether a
/// name exists.
///
/// ```
/// assert!(email_headers::is_domain("mail.example.com"));
/// assert!(!email_headers::is_domain("a..b"));
/// assert!(!email_headers::is_domain("münchen.de"));
/// ```
#[must_use]
pub fn is_domain(domain: &str) -> bool {
    !domain.is_empty()
        && !domain.starts_with('.')
        && !domain.ends_with('.')
        && !domain.contains("..")
        && domain
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'-'))
}
