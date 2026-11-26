//! Setting a built message's `Date` to the moment it leaves.
//!
//! The bytes of a message are frozen when the user presses Send, so that an edit made while the
//! outbox waits cannot change what goes out. The `Date` written then is the moment it was
//! frozen — and for a send the user asked to go at nine tomorrow, that is today, which the
//! recipient's client would file it under. RFC 5322 §3.6.1 makes `Date` the moment the message
//! was ready to enter the mail system, and a scheduled message is not ready until its time.
//!
//! So the field is replaced as the message is handed over, and nothing else is touched. That is
//! only safe because nothing here signs the bytes: a DKIM signature added by this client would
//! cover `Date` and break. Signing, when it exists, has to happen after this.

use jiff::Timestamp;

/// `message` with its `Date` header field saying `at`, and every other byte as it was.
///
/// Exactly one `Date` comes out: the first one in the header is replaced in place, any later
/// duplicate is dropped (RFC 5322 §3.6 allows one), and a message with none gains one at the top.
/// A folded `Date` is replaced whole, continuation lines included. The field name is compared as
/// a token, so `X-Date` and `Date-Sent` are other fields and stay; the body is never read, so a
/// line in it that happens to begin `Date:` is text.
///
/// A redirected message ([`crate::build::resent`]) is the exception: its `Date` is its author's
/// and goes out unchanged, and the moment it leaves is its newest `Resent-Date`, the one at the
/// top of the block the redirect put first (RFC 5322 §3.6.6). That one is replaced in place, and
/// an older block's, from an earlier redirect, is history and stays.
pub fn restamp(message: &[u8], at: Timestamp) -> Vec<u8> {
    if is_resent(message) {
        return restamp_resent(message, at);
    }
    let stamped = format!("Date: {}\r\n", at.strftime("%a, %-d %b %Y %H:%M:%S %z"));
    let (head, body) = split_head(message);

    let mut out = Vec::with_capacity(message.len() + stamped.len());
    let mut placed = false;
    for field in fields(head) {
        if !is_date(field) {
            out.extend_from_slice(field);
        } else if !placed {
            out.extend_from_slice(stamped.as_bytes());
            placed = true;
        }
    }
    if !placed {
        out.splice(0..0, stamped.bytes());
    }
    out.extend_from_slice(body);
    out
}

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
/// A redirected message ([`is_resent`]) comes back as it was: its `To` and `Cc` are its author's,
/// so every address it was redirected to would read as blind, and its `Resent-To` already names
/// them all.
pub fn with_blind(message: &[u8], rcpt_to: &[String]) -> Vec<u8> {
    if is_resent(message) {
        return message.to_vec();
    }
    let Ok(parsed) = crate::parse::parse(message) else {
        return message.to_vec();
    };
    let named: Vec<&str> = parsed
        .to
        .iter()
        .chain(&parsed.cc)
        .chain(&parsed.bcc)
        .map(|a| a.email.as_str())
        .collect();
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

    let (head, body) = split_head(message);
    let mut out = Vec::with_capacity(message.len() + field.len() + 2);
    out.extend_from_slice(head);
    if !head.is_empty() && !head.ends_with(b"\n") {
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(field.as_bytes());
    out.extend_from_slice(body);
    out
}

/// The header block, and everything from the blank line that ends it.
///
/// A message with no blank line is all header, which is what a reader would make of it too.
pub fn split_head(message: &[u8]) -> (&[u8], &[u8]) {
    let mut start = 0;
    while start < message.len() {
        let end = message[start..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(message.len(), |at| start + at + 1);
        let line = &message[start..end];
        if line == b"\r\n" || line == b"\n" {
            return message.split_at(start);
        }
        start = end;
    }
    (message, &[])
}

/// Each header field, with its continuation lines and line endings.
pub fn fields(head: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut field_start = 0;
    let mut line_start = 0;
    while line_start < head.len() {
        let line_end = head[line_start..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(head.len(), |at| line_start + at + 1);
        // A line that opens with white space continues the field above it (RFC 5322 §2.2.3).
        let continues = matches!(head[line_start], b' ' | b'\t');
        if !continues && line_start > field_start {
            out.push(&head[field_start..line_start]);
            field_start = line_start;
        }
        line_start = line_end;
    }
    if field_start < head.len() {
        out.push(&head[field_start..]);
    }
    out
}

/// Whether this field is `Date`, by its name and nothing else.
fn is_date(field: &[u8]) -> bool {
    named(field).is_some_and(|name| name.eq_ignore_ascii_case(b"Date"))
}

/// A field's name, without the space some senders put before the colon.
fn named(field: &[u8]) -> Option<&[u8]> {
    let colon = field.iter().position(|&b| b == b':')?;
    Some(field[..colon].trim_ascii_end())
}

/// Whether `message` is one this client redirects: its first field opens a `Resent-` block,
/// which is where a redirect puts it and where nothing this client composes ever has one.
pub fn is_resent(message: &[u8]) -> bool {
    let (head, _) = split_head(message);
    fields(head)
        .first()
        .and_then(|field| named(field))
        .is_some_and(|name| name.len() > 7 && name[..7].eq_ignore_ascii_case(b"Resent-"))
}

/// [`restamp`] for a redirected message: its first `Resent-Date` says `at`, or one is put at the
/// top of its block when the block has none.
fn restamp_resent(message: &[u8], at: Timestamp) -> Vec<u8> {
    let stamped = format!(
        "Resent-Date: {}\r\n",
        at.strftime("%a, %-d %b %Y %H:%M:%S %z")
    );
    let (head, body) = split_head(message);
    let mut out = Vec::with_capacity(message.len() + stamped.len());
    let mut placed = false;
    for field in fields(head) {
        let resent_date =
            named(field).is_some_and(|name| name.eq_ignore_ascii_case(b"Resent-Date"));
        if resent_date && !placed {
            out.extend_from_slice(stamped.as_bytes());
            placed = true;
        } else {
            out.extend_from_slice(field);
        }
    }
    if !placed {
        out.splice(0..0, stamped.bytes());
    }
    out.extend_from_slice(body);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaving() -> Timestamp {
        jiff::civil::date(2026, 9, 25)
            .at(9, 0, 0, 0)
            .to_zoned(jiff::tz::TimeZone::UTC)
            .unwrap()
            .timestamp()
    }

    const STAMP: &str = "Date: Fri, 25 Sep 2026 09:00:00 +0000\r\n";

    fn stamped(message: &str) -> String {
        String::from_utf8(restamp(message.as_bytes(), leaving())).unwrap()
    }

    #[test]
    fn the_date_says_when_it_left_and_nothing_else_moves() {
        const CASES: &[(&str, &str, &str)] = &[
            (
                "in the middle",
                "From: a@example.test\r\nDate: Thu, 24 Sep 2026 17:00:00 +0000\r\nSubject: hi\r\n\r\nbody\r\n",
                "From: a@example.test\r\n{STAMP}Subject: hi\r\n\r\nbody\r\n",
            ),
            (
                "folded over two lines",
                "Date: Thu, 24 Sep 2026\r\n 17:00:00 +0000\r\nSubject: hi\r\n\r\nbody\r\n",
                "{STAMP}Subject: hi\r\n\r\nbody\r\n",
            ),
            (
                "spelled in another case, with space before the colon",
                "DATE : Thu, 24 Sep 2026 17:00:00 +0000\r\nSubject: hi\r\n\r\nbody\r\n",
                "{STAMP}Subject: hi\r\n\r\nbody\r\n",
            ),
            (
                "missing",
                "From: a@example.test\r\n\r\nbody\r\n",
                "{STAMP}From: a@example.test\r\n\r\nbody\r\n",
            ),
            (
                "twice",
                "Date: one\r\nSubject: hi\r\nDate: two\r\n\r\nbody\r\n",
                "{STAMP}Subject: hi\r\n\r\nbody\r\n",
            ),
            (
                "beside fields whose names only start or end with it",
                "X-Date: keep\r\nDate-Sent: keep\r\nDate: old\r\n\r\nbody\r\n",
                "X-Date: keep\r\nDate-Sent: keep\r\n{STAMP}\r\nbody\r\n",
            ),
            (
                "and a body line that looks like one",
                "Date: old\r\n\r\nDate: this is the body\r\n",
                "{STAMP}\r\nDate: this is the body\r\n",
            ),
            (
                "with bare line feeds",
                "Date: old\nSubject: hi\n\nbody\n",
                "{STAMP}Subject: hi\n\nbody\n",
            ),
        ];
        for (case, input, expected) in CASES {
            assert_eq!(
                stamped(input),
                expected.replace("{STAMP}", STAMP),
                "a Date {case}"
            );
        }
    }

    #[test]
    fn a_built_message_reads_back_with_the_new_date() {
        let built = "From: a@example.test\r\nDate: Thu, 24 Sep 2026 17:00:00 +0000\r\n\
                     Subject: hi\r\nMIME-Version: 1.0\r\nContent-Type: text/plain\r\n\r\nbody\r\n";
        let parsed = crate::parse(&restamp(built.as_bytes(), leaving())).unwrap();
        assert_eq!(parsed.date, Some(leaving()));
        assert_eq!(parsed.subject, "hi");
    }

    /// A redirect keeps its author's `Date`: the moment it leaves is its own `Resent-Date`, and an
    /// earlier redirect's stays as it was.
    #[test]
    fn a_redirect_is_stamped_on_its_resent_date_and_its_date_is_left() {
        const CASES: &[(&str, &str, &str)] = &[
            (
                "one redirect",
                "Resent-Date: old\r\nResent-From: me@example.test\r\nDate: theirs\r\n\r\nbody\r\n",
                "Resent-Date: Fri, 25 Sep 2026 09:00:00 +0000\r\nResent-From: me@example.test\r\nDate: theirs\r\n\r\nbody\r\n",
            ),
            (
                "over an earlier one",
                "Resent-From: me@example.test\r\nResent-Date: new\r\nResent-Date: earlier\r\nDate: theirs\r\n\r\nbody\r\n",
                "Resent-From: me@example.test\r\nResent-Date: Fri, 25 Sep 2026 09:00:00 +0000\r\nResent-Date: earlier\r\nDate: theirs\r\n\r\nbody\r\n",
            ),
        ];
        for (case, input, expected) in CASES {
            assert_eq!(stamped(input), *expected, "{case}");
        }
        let resent = b"Resent-To: b@example.test\r\nTo: a@example.test\r\n\r\nbody\r\n";
        assert_eq!(
            with_blind(resent, &["b@example.test".to_owned()]),
            resent.to_vec(),
            "a redirect's recipients are its Resent-To, none of them blind"
        );
    }

    #[test]
    fn stamping_twice_is_stamping_once() {
        let once = restamp(b"Date: old\r\nSubject: hi\r\n\r\nbody\r\n", leaving());
        assert_eq!(restamp(&once, leaving()), once);
    }
}
