//! How mailo reads a message with the email-rs crates: the limits it reads with, and the one
//! parse each read starts from.
//!
//! Each crate bounds what it reads with its own `Limits`. What mailo reads with is said here and
//! nowhere else: the defaults, which are generous for real mail and cheap against a hostile
//! sender. A reader takes them from these functions, so a change to what mailo accepts is a
//! change to one file.
//!
//! A message is parsed once, with `mail-parser`, and the readers are handed its root. The bytes
//! that are parsed for the cryptography are the bytes as stored ([`parse`]), because a signature
//! covers them exactly. The bytes parsed for the header readers are first repaired when a legacy
//! charset wrote a field in 8 bits ([`with_headers`]), which no signature may see.

use mail_parser::{MessageParser, MessageRef};

/// What the header readers (`email_headers`) read with.
pub(crate) fn headers() -> email_headers::Limits {
    email_headers::Limits::default()
}

/// What OpenPGP, S/MIME and the mark certificate check (`email_crypto`) read with.
pub(crate) fn crypto() -> email_crypto::Limits {
    email_crypto::Limits::default()
}

/// What a BIMI or DMARC record is read with (`bimi`).
pub(crate) fn bimi() -> bimi::Limits {
    bimi::Limits::default()
}

/// `raw` parsed as stored, for a reader that checks a signature over its bytes. `None` when
/// the parser finds no message in it.
pub(crate) fn parse(raw: &[u8]) -> Option<mail_parser::Message<'_>> {
    MessageParser::default().parse(raw)
}

/// `read` applied to the root of `raw` parsed once, after the repair of header fields a legacy
/// charset wrote in 8 bits. `None` when the parser finds no message in it.
///
/// For the readers of headers only: the repair changes bytes, so the cryptography does not use
/// it.
pub(crate) fn with_headers<R>(
    raw: &[u8],
    read: impl for<'m> FnOnce(MessageRef<'m>) -> R,
) -> Option<R> {
    let repaired = email_headers::decode_headers(raw, &headers());
    let bytes = repaired.as_deref().unwrap_or(raw);
    let message = parse(bytes)?;
    Some(read(message.root()))
}

/// One part's content with its `Content-Transfer-Encoding` taken off: its `N.MIME` header and
/// its `N` bytes as a server sent them, which are still base64 or quoted-printable.
///
/// Decoded as a whole message's parts are, by parsing the part as a message of its own, so a
/// part fetched later is the same bytes it would have been fetched whole. When `content` cannot
/// be read as a part it is returned as it was.
pub(crate) fn decode_part(mime_header: &[u8], content: &[u8]) -> Vec<u8> {
    let document = [mime_header, content].concat();
    parse(&document)
        .map(|message| message.root_part().decoded().into_owned())
        .unwrap_or_else(|| content.to_vec())
}

#[cfg(test)]
mod tests {
    use super::decode_part;

    #[test]
    fn a_part_is_read_by_its_transfer_encoding() {
        for (header, content, want) in [
            ("Content-Transfer-Encoding: base64", "aGk=", "hi"),
            ("Content-Type: text/plain", "plain", "plain"),
        ] {
            let mime = format!("{header}\r\n\r\n");
            let read = decode_part(mime.as_bytes(), content.as_bytes());
            assert_eq!(read, want.as_bytes(), "{header}");
        }
    }
}
