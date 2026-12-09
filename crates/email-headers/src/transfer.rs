//! A MIME part's content with its `Content-Transfer-Encoding` taken off.

use mail_parser::MessageParser;

/// One part's content, transfer-decoded: its `N.MIME` header and its `N` bytes as a server sent
/// them, which are still base64 or quoted-printable.
///
/// Decoded exactly as a whole message's parts are, by parsing the part as a message of its own,
/// so a part fetched later is the same bytes it would have been fetched whole. When `content`
/// cannot be read as a part it is returned as it was.
///
/// ```
/// let decoded = email_headers::decode_part(b"Content-Transfer-Encoding: base64\r\n\r\n", b"aGk=");
/// assert_eq!(decoded, b"hi");
/// ```
#[must_use]
pub fn decode_part(mime_header: &[u8], content: &[u8]) -> Vec<u8> {
    let mut doc = mime_header.to_vec();
    doc.extend_from_slice(content);
    MessageParser::default()
        .parse(&doc)
        .and_then(|message| message.parts.first().map(|part| part.contents().to_vec()))
        .unwrap_or_else(|| content.to_vec())
}
