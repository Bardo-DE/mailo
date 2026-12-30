//! What a message sent with no draft behind it is, read from the bytes queued, which are all that
//! is kept of it: an answer to an invitation, a proposed time, or a redirect.

use crate::RfcMessageId;
use crate::mime::imip::calendar_part;
use mail_parser::{HeaderName, MessageParser};

/// A message mailo wrote and sends without a draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Alone {
    /// An answer to an invitation: the event's `title`, and the message it answers.
    Answer {
        title: String,
        to: Option<RfcMessageId>,
    },
    /// A proposed time for an invitation, as [`Alone::Answer`].
    Proposal {
        title: String,
        to: Option<RfcMessageId>,
    },
    /// A message passed on as it came, under `Resent-` fields.
    Redirect,
}

/// What `raw` is; `None` for anything else, a read receipt among them.
pub fn alone(raw: &[u8]) -> Option<Alone> {
    let parsed = MessageParser::default().parse_headers(raw)?;
    let message = parsed.root();
    // First: what is redirected may itself be an answer or an invitation.
    if message
        .headers()
        .all(HeaderName::ResentFrom)
        .next()
        .is_some()
    {
        return Some(Alone::Redirect);
    }
    let part = calendar_part(raw)?;
    // Titled "Accepted: Weekly sync" by mailo: the event is what follows the verb.
    let subject = message.subject().unwrap_or_default(); // No subject: an empty title.
    let title = subject
        .split_once(": ")
        .map_or(subject, |(_, title)| title)
        .to_owned();
    let to = crate::mime::parse::ids(message.headers(), HeaderName::InReplyTo).last();
    Some(match part.method {
        Some(method) if method.eq_ignore_ascii_case("COUNTER") => Alone::Proposal { title, to },
        _ => Alone::Answer { title, to },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calendar(method: &str) -> String {
        format!(
            "Subject: Accepted: Weekly: sync\r\nIn-Reply-To: <One@Example.test>\r\n\
             Content-Type: text/calendar; method={method}\r\n\r\nBEGIN:VCALENDAR\r\n"
        )
    }

    #[test]
    fn what_goes_without_a_draft_is_told_apart_by_its_bytes() {
        let to = RfcMessageId::parse("one@example.test");
        let title = "Weekly: sync".to_owned();
        assert_eq!(
            alone(calendar("REPLY").as_bytes()),
            Some(Alone::Answer {
                title: title.clone(),
                to: to.clone()
            })
        );
        assert_eq!(
            alone(calendar("COUNTER").as_bytes()),
            Some(Alone::Proposal { title, to })
        );
        let redirect = format!("Resent-From: me@example.test\r\n{}", calendar("REPLY"));
        assert_eq!(alone(redirect.as_bytes()), Some(Alone::Redirect));
        let receipt = b"Subject: Read: hi\r\n\
            Content-Type: multipart/report; report-type=disposition-notification; boundary=b\r\n\
            \r\n--b\r\nContent-Type: text/plain\r\n\r\nread\r\n--b--\r\n";
        assert_eq!(alone(receipt), None);
    }
}
