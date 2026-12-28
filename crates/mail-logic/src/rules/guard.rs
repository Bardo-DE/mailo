//! When a rule may send mail on its own: the one question every automatic send asks.
//!
//! A rule that answers or forwards mail speaks without a person reading the message first, so it
//! must never speak to a machine, and never twice to one person in a row (RFC 3834). Reply and
//! Forward both ask `mail_core::rules::guard::guard` before they make a draft; nothing else
//! decides.
//!
//! Refused, whatever the rule says:
//! - mail with an `Auto-Submitted` header other than `no`;
//! - `Precedence: bulk`, `list` or `junk`;
//! - any `List-*` header (a mailing list's, or an unsubscribe link's);
//! - a `Return-Path` that is null (`<>`) or missing: a bounce, or mail with no one to answer;
//! - mail from the user's own addresses;
//! - for a Reply, a sender that takes no answers (`noreply@`, `mailer-daemon@`) and one already
//!   answered by this rule within its days;
//! - mail whose bytes are not here yet, which cannot be read for any of the above.
//!
//! - mail the server itself marked spam (`X-Spam-Flag: YES`, `X-Spam-Status: Yes`).
//!
//! And when the mail has just arrived (not when the person picked it and asked), mail dated
//! before the rule was made, mail already read, and mail older than a day: a re-download,
//! or a mailbox fetched anew after its UIDVALIDITY changed, never sends the history.

use crate::own::Own;
use jiff::{SignedDuration, Timestamp};
use mail_domain::{EmailAddress, Message, ReadState, RuleAction};

/// What the rule does with the mail it is guarded for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sends {
    Reply,
    Forward,
}

/// Why a rule did not send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The message was itself made by a machine (`Auto-Submitted`).
    AutoSubmitted,
    /// `Precedence: bulk`, `list` or `junk`.
    Bulk,
    /// It carries a `List-*` header.
    ListMail,
    /// No `Return-Path`: nothing says where an answer would go.
    NoReturnPath,
    /// `Return-Path: <>`: a bounce, which no one reads.
    NullReturnPath,
    /// From one of the user's own addresses.
    Own,
    /// From an address that takes no answers, or from none at all.
    NoSender,
    /// Only its headers are here: its bytes cannot be read yet.
    NotHere,
    /// Dated before the rule was made.
    BeforeTheRule,
    /// Said to have just arrived, but already read or dated long ago: history fetched again.
    Stale,
    /// The server marked it spam.
    Spam,
    /// This rule answered the sender within its days already.
    Recently,
}

/// How long after its date mail still counts as having just arrived: a day.
fn fresh() -> SignedDuration {
    SignedDuration::from_hours(24)
}

impl Sends {
    /// What `action` sends, or `None` when it sends nothing (saying it arrived is not sending).
    pub fn of(action: &RuleAction) -> Option<Sends> {
        match action {
            RuleAction::Reply(_) => Some(Sends::Reply),
            RuleAction::Forward(_) => Some(Sends::Forward),
            _ => None,
        }
    }
}

/// The header names in `raw`'s header section, as written.
fn header_names(raw: &[u8]) -> Vec<String> {
    let mut names = Vec::new();
    for line in raw.split(|b| *b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.is_empty() {
            break;
        }
        if line[0] == b' ' || line[0] == b'\t' {
            continue;
        }
        if let Some(colon) = line.iter().position(|b| *b == b':') {
            names.push(String::from_utf8_lossy(&line[..colon]).trim().to_owned());
        }
    }
    names
}

/// Whether the headers and sender of a message allow a rule to `sends` for it, with no memory of
/// what was sent before: the part of [`guard`] that is a function of the message alone.
pub fn headers_allow(
    raw: Option<&[u8]>,
    from: &EmailAddress,
    own: &Own,
    sends: Sends,
) -> Result<(), Refusal> {
    if own.includes(from) {
        return Err(Refusal::Own);
    }
    if sends == Sends::Reply && mail_domain::address::no_reply(from) {
        return Err(Refusal::NoSender);
    }
    let Some(raw) = raw else {
        return Err(Refusal::NotHere);
    };
    if crate::junk::server_says_spam(raw) {
        return Err(Refusal::Spam);
    }
    let header = |name: &str| mail_domain::archive::header(raw, name);
    if let Some(auto) = header("Auto-Submitted")
        && !auto.trim().eq_ignore_ascii_case("no")
    {
        return Err(Refusal::AutoSubmitted);
    }
    if let Some(precedence) = header("Precedence")
        && matches!(
            precedence.trim().to_ascii_lowercase().as_str(),
            "bulk" | "list" | "junk"
        )
    {
        return Err(Refusal::Bulk);
    }
    if header_names(raw).iter().any(|name| {
        // Bytes, not the text: byte 5 of a name may be inside a character.
        name.len() > 5 && name.as_bytes()[..5].eq_ignore_ascii_case(b"list-")
    }) {
        return Err(Refusal::ListMail);
    }
    match header("Return-Path") {
        None => Err(Refusal::NoReturnPath),
        Some(path) => {
            let path = path
                .trim()
                .trim_start_matches('<')
                .trim_end_matches('>')
                .trim();
            if path.is_empty() {
                Err(Refusal::NullReturnPath)
            } else {
                Ok(())
            }
        }
    }
}

/// How the mail came to be acted on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Occasion {
    /// It has just arrived: only mail dated after the rule was made.
    Arrival,
    /// The person picked it and asked (Apply Rules): older mail too.
    Asked,
}

/// Whether `message` is timely for a rule made at `made` to send for, on `occasion`: mail that has
/// just arrived must be dated after the rule, unread and no older than a day.
pub fn timely(
    occasion: Occasion,
    made: Timestamp,
    message: &Message,
    now: Timestamp,
) -> Result<(), Refusal> {
    if occasion == Occasion::Arrival && message.date < made {
        return Err(Refusal::BeforeTheRule);
    }
    if occasion == Occasion::Arrival
        && (message.read == ReadState::Read || message.date < now - fresh())
    {
        return Err(Refusal::Stale);
    }
    Ok(())
}

/// The key a sender is remembered by once answered: trimmed, in lower case.
pub fn replied_key(sender: &str) -> String {
    sender.trim().to_ascii_lowercase()
}

/// Whether a Reply may answer a sender now, given when it last did: at most once in `within`.
pub fn reply_allowed(last: Option<Timestamp>, now: Timestamp, within: SignedDuration) -> bool {
    last.is_none_or(|last| now >= last + within)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sender_is_answered_once_in_the_window_and_again_at_its_edge() {
        let within = SignedDuration::from_hours(24 * 4);
        let first = Timestamp::from_second(1_000_000).unwrap();
        assert!(reply_allowed(None, first, within));
        assert!(!reply_allowed(Some(first), first, within));
        assert!(!reply_allowed(
            Some(first),
            first + SignedDuration::from_hours(95),
            within
        ));
        assert!(reply_allowed(Some(first), first + within, within));
    }

    #[test]
    fn senders_are_remembered_trimmed_and_in_lower_case() {
        assert_eq!(replied_key("  Ada@Example.TEST "), "ada@example.test");
    }

    fn own() -> Own {
        Own::new(["me@example.test".parse().unwrap()])
    }

    fn mail(headers: &str) -> Vec<u8> {
        format!("{headers}Subject: Hello\r\n\r\nBody.\r\n").into_bytes()
    }

    const PATH: &str = "Return-Path: <ada@example.test>\r\n";

    #[test]
    fn what_a_rule_may_send_for_is_a_table_of_headers_and_senders() {
        type Case<'a> = (&'a str, Vec<u8>, &'a str, Sends, Result<(), Refusal>);
        let cases: Vec<Case> = vec![
            (
                "a person's mail",
                mail(PATH),
                "ada@example.test",
                Sends::Reply,
                Ok(()),
            ),
            (
                "a person's mail, forwarded",
                mail(PATH),
                "ada@example.test",
                Sends::Forward,
                Ok(()),
            ),
            (
                "Auto-Submitted: no is a person's",
                mail(&format!("{PATH}Auto-Submitted: no\r\n")),
                "ada@example.test",
                Sends::Reply,
                Ok(()),
            ),
            (
                "auto-replied",
                mail(&format!("{PATH}Auto-Submitted: auto-replied\r\n")),
                "ada@example.test",
                Sends::Reply,
                Err(Refusal::AutoSubmitted),
            ),
            (
                "auto-generated, forwarded too",
                mail(&format!("{PATH}Auto-Submitted: AUTO-GENERATED\r\n")),
                "ada@example.test",
                Sends::Forward,
                Err(Refusal::AutoSubmitted),
            ),
            (
                "bulk",
                mail(&format!("{PATH}Precedence: bulk\r\n")),
                "ada@example.test",
                Sends::Reply,
                Err(Refusal::Bulk),
            ),
            (
                "list",
                mail(&format!("{PATH}Precedence: List\r\n")),
                "ada@example.test",
                Sends::Forward,
                Err(Refusal::Bulk),
            ),
            (
                "junk",
                mail(&format!("{PATH}Precedence: junk\r\n")),
                "ada@example.test",
                Sends::Reply,
                Err(Refusal::Bulk),
            ),
            (
                "first class precedence is nothing",
                mail(&format!("{PATH}Precedence: first-class\r\n")),
                "ada@example.test",
                Sends::Reply,
                Ok(()),
            ),
            (
                "a list header",
                mail(&format!(
                    "{PATH}List-Unsubscribe: <mailto:u@list.example>\r\n"
                )),
                "ada@example.test",
                Sends::Reply,
                Err(Refusal::ListMail),
            ),
            (
                "another list header",
                mail(&format!("{PATH}list-id: <x.list.example>\r\n")),
                "ada@example.test",
                Sends::Forward,
                Err(Refusal::ListMail),
            ),
            (
                "a header name with a character across the fifth byte",
                mail(&format!("{PATH}X-Ab\u{e9}: 1\r\n")),
                "ada@example.test",
                Sends::Reply,
                Ok(()),
            ),
            (
                "no return path",
                mail(""),
                "ada@example.test",
                Sends::Reply,
                Err(Refusal::NoReturnPath),
            ),
            (
                "a null return path",
                mail("Return-Path: <>\r\n"),
                "ada@example.test",
                Sends::Forward,
                Err(Refusal::NullReturnPath),
            ),
            (
                "our own address",
                mail(PATH),
                "ME@example.test",
                Sends::Reply,
                Err(Refusal::Own),
            ),
            (
                "our own address, forwarded",
                mail(PATH),
                "me@example.test",
                Sends::Forward,
                Err(Refusal::Own),
            ),
            (
                "a machine's address",
                mail(PATH),
                "noreply@bank.example",
                Sends::Reply,
                Err(Refusal::NoSender),
            ),
            (
                "a machine's mail is forwarded",
                mail(PATH),
                "noreply@bank.example",
                Sends::Forward,
                Ok(()),
            ),
            (
                "spam by its flag",
                mail(&format!("{PATH}X-Spam-Flag: YES\r\n")),
                "ada@example.test",
                Sends::Forward,
                Err(Refusal::Spam),
            ),
            (
                "spam by its status",
                mail(&format!("{PATH}X-Spam-Status: Yes, score=9\r\n")),
                "ada@example.test",
                Sends::Forward,
                Err(Refusal::Spam),
            ),
            (
                "a header in the quoted body is not the message's",
                format!(
                    "{PATH}Subject: Re\r\n\r\nList-Id: <x>\r\nAuto-Submitted: auto-replied\r\n"
                )
                .into_bytes(),
                "ada@example.test",
                Sends::Reply,
                Ok(()),
            ),
        ];
        for (name, raw, from, sends, want) in cases {
            assert_eq!(
                headers_allow(Some(&raw), &from.parse().unwrap(), &own(), sends),
                want,
                "{name}"
            );
        }
        assert_eq!(
            headers_allow(
                None,
                &"ada@example.test".parse().unwrap(),
                &own(),
                Sends::Reply
            ),
            Err(Refusal::NotHere),
            "headers only"
        );
    }

    #[test]
    fn mail_that_arrives_again_is_not_new_mail() {
        use mail_domain::testing::{at, message};
        let now = at(10 * 86_400);
        let made = at(0);
        let timely = |read, secs, occasion| {
            let message = Message {
                date: at(secs),
                read,
                ..message(1, "ada@example.test", "Hello", "Body")
            };
            timely(occasion, made, &message, now)
        };
        // Dated after the rule, but a month old by now: fetched anew.
        assert_eq!(
            timely(ReadState::Unread, 86_400, Occasion::Arrival),
            Err(Refusal::Stale)
        );
        // Fresh, but already read.
        assert_eq!(
            timely(ReadState::Read, 10 * 86_400 - 60, Occasion::Arrival),
            Err(Refusal::Stale)
        );
        // Dated before the rule was made.
        assert_eq!(
            timely(ReadState::Unread, -60, Occasion::Arrival),
            Err(Refusal::BeforeTheRule)
        );
        // Asked for by the person: old and read mail is theirs to send for.
        assert_eq!(timely(ReadState::Read, 86_400, Occasion::Asked), Ok(()));
    }
}
