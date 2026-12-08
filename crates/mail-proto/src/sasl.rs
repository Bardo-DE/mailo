//! The SASL initial responses IMAP, POP3, SMTP and ManageSieve send, built once.
//!
//! Every mechanism here is sent up front, base64-encoded: PLAIN (RFC 4616) and XOAUTH2 (Google's
//! and Microsoft's bearer form). A session refuses a credential that holds a line break before
//! it gets here ([`forbidden`]), because the encoded form hides one from the wire but not from a
//! server that decodes it into a command of its own.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

/// `\0 user \0 password`, as RFC 4616 defines the PLAIN initial response.
pub(crate) fn plain(user: &str, password: &str) -> Vec<u8> {
    let mut raw = Vec::with_capacity(user.len() + password.len() + 2);
    raw.push(0);
    raw.extend_from_slice(user.as_bytes());
    raw.push(0);
    raw.extend_from_slice(password.as_bytes());
    raw
}

/// `user=<addr>\x01auth=Bearer <token>\x01\x01`: the same bytes for Gmail and Exchange Online,
/// which is why a provider is a preset row rather than a second code path.
pub(crate) fn xoauth2(user: &str, token: &str) -> Vec<u8> {
    format!("user={user}\x01auth=Bearer {token}\x01\x01").into_bytes()
}

/// `bytes` as the base64 a SASL line carries.
pub(crate) fn b64(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

/// Whether `value` holds CR, LF or NUL: bytes that would split a command, the shape of a
/// protocol injection.
pub(crate) fn forbidden(value: &str) -> bool {
    value.bytes().any(|b| matches!(b, b'\r' | b'\n' | 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_initial_response_matches_rfc4616() {
        let raw = plain("tim", "tanstaaftanstaaf");
        assert_eq!(raw, b"\0tim\0tanstaaftanstaaf");
        assert_eq!(b64(&raw), "AHRpbQB0YW5zdGFhZnRhbnN0YWFm");
    }

    #[test]
    fn xoauth2_initial_response_is_the_bearer_form() {
        let raw = xoauth2("user@example.com", "tok");
        assert_eq!(raw, b"user=user@example.com\x01auth=Bearer tok\x01\x01");
    }

    #[test]
    fn a_line_break_or_nul_is_forbidden() {
        assert!(forbidden("a\r"));
        assert!(forbidden("a\nb"));
        assert!(forbidden("a\0b"));
        assert!(!forbidden("a b\tc"));
    }
}
