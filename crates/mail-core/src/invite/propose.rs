//! Proposing another time for an invitation: the iTIP `COUNTER` (RFC 5546 §3.2.7) an attendee
//! sends the organiser, who may take the time (and send an update) or keep theirs.
//!
//! Like an answer it is mail to the organiser through the outbox, sent only when the person
//! presses Send, and from the identity the invitation names. Unlike an answer it changes nothing
//! on this side: the event stays as the organiser has it until the organiser says otherwise, so
//! no answer is recorded and no calendar is touched.

use super::{Asked, Itip, asked, one_line, product, queue, say_when};
use crate::error::CoreError;
use crate::invite::InviteError;
use jiff::Timestamp;
use mail_domain::MessageId;
use mail_domain::pim::When;
use mail_domain::pim::ical::{self, Proposing};
use mail_store::Write;

/// A proposal that is queued: who it goes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposed {
    /// The envelope recipients of the queued message: the organiser.
    pub to: Vec<String>,
}

/// How long an event lasts when its invitation does not say: the hour calendars start with.
const AN_HOUR: jiff::SignedDuration = jiff::SignedDuration::from_hours(1);

/// How long the event the invitation is for lasts, to give the proposed time the same length.
fn length(when: &When) -> jiff::SignedDuration {
    match when {
        When::Timed {
            start,
            end: Some(end),
            ..
        } => end.duration_since(*start),
        When::Floating {
            start,
            end: Some(end),
            ..
        } => end.duration_since(*start),
        When::AllDay { first, last } => {
            jiff::SignedDuration::from_hours(24 * (i64::from((*last - *first).get_days()) + 1))
        }
        When::Timed { end: None, .. } | When::Floating { end: None, .. } | When::Unstated => {
            AN_HOUR
        }
    }
}

/// When the event the invitation is for would end if it started at `start`.
fn end_from(start: Timestamp, when: &When) -> Result<Timestamp, InviteError> {
    // The length is the sender's: it can be thousands of years.
    start
        .checked_add(length(when))
        .map_err(|_| InviteError::EndsTooLate)
}

/// Propose to the organiser of the invitation in `message` that it start at `start` instead,
/// lasting as long as it does now, with a `comment` saying why when there is one.
///
/// Only an invitation to the reader that asks for an answer can be countered: not a
/// cancellation, an answer, an event the reader organised, or one that names no organiser.
pub async fn propose(
    write: &mut Write,
    message: MessageId,
    start: Timestamp,
    comment: Option<&str>,
    now: Timestamp,
) -> Result<Proposed, CoreError> {
    let Asked {
        original,
        bytes,
        calendar,
        invite,
        address,
        organiser,
        identity,
    } = asked(write, message).await?;
    let event = calendar
        .main_event()
        .ok_or(CoreError::from(InviteError::NoInvitation))?;
    let end = end_from(start, &invite.when).map_err(CoreError::from)?;
    let comment = comment.map(str::trim).filter(|c| !c.is_empty());
    let calendar_text = ical::counter(
        event,
        &Proposing {
            attendee: &address,
            start,
            end,
            comment,
            at: now,
            product: &product(),
        },
    )?;

    let title = invite.title.as_deref().unwrap_or("(no title)");
    let subject = format!("New time proposed: {}", one_line(title));
    let proposed = When::Timed {
        start,
        end: Some(end),
        zone: ical::EventZone::Utc,
    };
    // Written for the organiser in UTC, as an answer's is: their clock is not known here.
    let said = say_when(
        &proposed,
        &jiff::tz::TimeZone::UTC,
        mail_logic::when::HourCycle::H23,
    );
    let mut text = format!(
        "{} proposes a new time for \"{}\".\r\n\r\nProposed: {}\r\n",
        identity.from.shown(),
        one_line(title),
        said.yours
    );
    if let Some(comment) = comment {
        text.push_str(&format!("\r\n{}\r\n", comment.replace('\n', "\r\n")));
    }
    let sent = Itip {
        method: "COUNTER",
        subject: &subject,
        text: &text,
        calendar: &calendar_text,
    };
    let to = queue(
        write,
        &original,
        &bytes,
        &identity.from,
        &organiser,
        &sent,
        now,
    )
    .await?;
    Ok(Proposed { to })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_event_thousands_of_years_long_is_refused_not_a_panic() {
        let long = When::AllDay {
            first: jiff::civil::date(1, 1, 1),
            last: jiff::civil::date(9999, 12, 30),
        };
        let start: Timestamp = "2026-10-06T09:30:00Z".parse().expect("a timestamp");
        assert!(matches!(
            end_from(start, &long),
            Err(InviteError::EndsTooLate)
        ));
        let short = When::Unstated;
        assert!(matches!(end_from(start, &short), Ok(end) if end == start + AN_HOUR));
    }
}
