//! The sender's own copy of a message: the blind recipients its envelope carried.

use mail_parser::{HeaderName, MessageParser};

/// `message` as its sender keeps it: the blind recipients named in a `Bcc` field.
///
/// RFC 5322 §3.6.3 lets the sender's own copy carry the `Bcc` that the transmitted messages
/// omit, and a copy that forgets whom the user blind-copied has lost something they will want
/// to look up. `rcpt_to` is the envelope; those of its addresses the message does not already
/// name in `To`, `Cc` or `Bcc` are the blind ones, which is how the envelope and the headers
/// come apart (`Posting::rcpt_to`). Compared case-insensitively, so an address spelled two ways
/// is not counted blind. A message with none, or one that is not a message, comes back as it
/// was; every other byte always does.
///
/// A redirected message ([`email_headers::date::is_resent`]) comes back as it was: its `To` and `Cc` are its author's,
/// so every address it was redirected to would read as blind, and its `Resent-To` already names
/// them all.
pub fn with_blind(message: &[u8], rcpt_to: &[String]) -> Vec<u8> {
    if email_headers::date::is_resent(message) {
        return message.to_vec();
    }
    let Some(parsed) = MessageParser::default().parse_headers(message) else {
        return message.to_vec();
    };
    let headers = parsed.root().headers();
    let addressed: Vec<crate::Address> = [HeaderName::To, HeaderName::Cc, HeaderName::Bcc]
        .into_iter()
        .flat_map(|name| crate::mime::parse::addresses(headers, name))
        .collect();
    let named: Vec<&str> = addressed.iter().map(|a| a.email.as_str()).collect();
    let mut blind: Vec<&str> = Vec::new();
    for rcpt in rcpt_to.iter().map(|r| r.trim()).filter(|r| !r.is_empty()) {
        let known = named
            .iter()
            .chain(&blind)
            .any(|have| have.eq_ignore_ascii_case(rcpt));
        if !known {
            blind.push(rcpt);
        }
    }
    if blind.is_empty() {
        return message.to_vec();
    }

    // Folded before 78 columns (RFC 5322 §2.2.3), at the commas between addresses.
    let mut field = String::from("Bcc:");
    let mut line = field.len();
    for (at, address) in blind.iter().enumerate() {
        let item = if at + 1 < blind.len() {
            format!("{address},")
        } else {
            (*address).to_owned()
        };
        if at > 0 && line + 1 + item.len() > 76 {
            field.push_str("\r\n");
            line = 0;
        }
        field.push(' ');
        line += 1 + item.len();
        field.push_str(&item);
    }
    field.push_str("\r\n");

    // Before the blank line that ends the header block, which the last field's end is.
    let end = headers
        .iter()
        .next_back()
        .and_then(|header| usize::try_from(header.offset_end()).ok())
        .unwrap_or(0);
    let (head, body) = message
        .split_at_checked(end)
        .unwrap_or((message, <&[u8]>::default()));
    let mut out = Vec::with_capacity(message.len() + field.len() + 2);
    out.extend_from_slice(head);
    if !head.is_empty() && !head.ends_with(b"\n") {
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(field.as_bytes());
    out.extend_from_slice(body);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_built_message_reads_back_with_the_new_date() {
        let built = "From: a@example.test\r\nDate: Thu, 24 Sep 2026 17:00:00 +0000\r\n\
                     Subject: hi\r\nMIME-Version: 1.0\r\nContent-Type: text/plain\r\n\r\nbody\r\n";
        let leaving = jiff::civil::date(2026, 9, 25)
            .at(9, 0, 0, 0)
            .to_zoned(jiff::tz::TimeZone::UTC)
            .unwrap()
            .timestamp();
        let parsed = crate::mime::parse(&email_headers::date::replace(
            built.as_bytes(),
            leaving.into(),
        ))
        .unwrap();
        assert_eq!(parsed.date, Some(leaving));
        assert_eq!(parsed.subject, "hi");
    }

    #[test]
    fn a_redirects_recipients_are_none_of_them_blind() {
        let resent = b"Resent-To: b@example.test\r\nTo: a@example.test\r\n\r\nbody\r\n";
        assert_eq!(
            with_blind(resent, &["b@example.test".to_owned()]),
            resent.to_vec(),
            "a redirect's recipients are its Resent-To, none of them blind"
        );
    }
}
