//! Setting a message's `Date` to the moment it leaves.
//!
//! The bytes of a message are frozen when the user presses Send, so that an edit made while the
//! outbox waits cannot change what goes out. The `Date` written then is the moment it was
//! frozen — and for a send the user asked to go at nine tomorrow, that is today, which the
//! recipient's client would file it under. RFC 5322 §3.6.1 makes `Date` the moment the message
//! was ready to enter the mail system, and a scheduled message is not ready until its time.
//!
//! So the field is replaced as the message is handed over, and nothing else is touched. That is
//! only safe because nothing here signs the bytes: a DKIM signature added by the caller would
//! cover `Date` and break. Signing, when it exists, has to happen after this.

use crate::header::{self, fields, split_head};
use jiff::Timestamp;

/// `message` with its `Date` header field saying `at`, and every other byte as it was.
///
/// Exactly one `Date` comes out: the first one in the header is replaced in place, any later
/// duplicate is dropped (RFC 5322 §3.6 allows one), and a message with none gains one at the top.
/// A folded `Date` is replaced whole, continuation lines included. The field name is compared as
/// a token, so `X-Date` and `Date-Sent` are other fields and stay; the body is never read, so a
/// line in it that happens to begin `Date:` is text.
///
/// A redirected message (one [`is_resent`] says yes to) is the exception: its `Date` is its author's
/// and goes out unchanged, and the moment it leaves is its newest `Resent-Date`, the one at the
/// top of the block the redirect put first (RFC 5322 §3.6.6). That one is replaced in place, and
/// an older block's, from an earlier redirect, is history and stays.
#[must_use]
pub fn replace(message: &[u8], at: Timestamp) -> Vec<u8> {
    if is_resent(message) {
        return replace_resent(message, at);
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

/// Whether this field is `Date`, by its name and nothing else.
fn is_date(field: &[u8]) -> bool {
    header::name(field).is_some_and(|name| name.eq_ignore_ascii_case(b"Date"))
}

/// Whether `message` is a redirect (RFC 5322 §3.6.6): its first field opens a `Resent-` block,
/// which is where a redirect puts it and where a message written from scratch never has one.
#[must_use]
pub fn is_resent(message: &[u8]) -> bool {
    let (head, _) = split_head(message);
    fields(head)
        .first()
        .and_then(|field| header::name(field))
        .is_some_and(|name| {
            name.get(..7)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"Resent-"))
                && name.len() > 7
        })
}

/// [`replace`] for a redirected message: its first `Resent-Date` says `at`, or one is put at the
/// top of its block when the block has none.
fn replace_resent(message: &[u8], at: Timestamp) -> Vec<u8> {
    let stamped = format!(
        "Resent-Date: {}\r\n",
        at.strftime("%a, %-d %b %Y %H:%M:%S %z")
    );
    let (head, body) = split_head(message);
    let mut out = Vec::with_capacity(message.len() + stamped.len());
    let mut placed = false;
    for field in fields(head) {
        let resent_date =
            header::name(field).is_some_and(|name| name.eq_ignore_ascii_case(b"Resent-Date"));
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
        String::from_utf8(replace(message.as_bytes(), leaving())).unwrap()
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
    }

    #[test]
    fn stamping_twice_is_stamping_once() {
        let once = replace(b"Date: old\r\nSubject: hi\r\n\r\nbody\r\n", leaving());
        assert_eq!(replace(&once, leaving()), once);
    }
}
