//! An invitation in a calendar: the event a message holds as a calendar store takes it, and what
//! an answer or a cancellation does to the one already stored.
//!
//! The store is [`account_calendar::CalendarStore`], whatever the platform's is (EventKit,
//! Evolution Data Server, a CalDAV or Graph account); this module is generic over it and knows
//! none of them, so the window's tests hand it a fake. The iCalendar text is `mail_domain::pim`'s, from
//! the message; the store keeps it whole where it can, and takes the few fields beside it where
//! it cannot.
//!
//! Nothing here runs by itself. Opening a message touches no calendar: a calendar may ask the
//! person for access the first time it is used, and reading mail is no reason to ask. Each call
//! is the answer to something the person asked for.

use super::{product, raw_of};
use crate::error::{CoreError, Logged};
use crate::invite::InviteError;
use crate::message::MessageError;
use account_calendar::{CalendarRef, CalendarStore, Date, Event, Instant, Stored};
use jiff::tz::TimeZone;
use mail_accounts::calendar::Followed;
use mail_domain::pim::ical::{self, PartStat, Standing};
use mail_domain::pim::{Me, When};
use mail_domain::{Attendance, EmailAddress, MessageId};
use crate::compose::message_of;
use mail_store::Reads;

/// The event `message` holds, as a store takes it. With `attendance`, the reader's own line in
/// it says that answer; without, the invitation is as it was sent.
///
/// A time written without a zone is placed in `zone`, the reader's: a store keeps instants.
/// [`InviteError::NoTimeToKeep`] when the event has no time at all.
pub async fn event_of(
    reads: &mut impl Reads,
    message: MessageId,
    attendance: Option<Attendance>,
    zone: &TimeZone,
) -> Result<Event, CoreError> {
    let original = message_of(reads, message).await?;
    let bytes = raw_of(reads, &original)
        .await?
        .ok_or(CoreError::from(MessageError::NotDownloaded))?;
    let me = super::own(reads, original.account).await;
    event_in(&bytes, &me, attendance, zone)
}

/// [`event_of`] over a message's bytes: pure, for the window to call on bytes it holds.
pub fn event_in(
    raw: &[u8],
    me: &[EmailAddress],
    attendance: Option<Attendance>,
    zone: &TimeZone,
) -> Result<Event, CoreError> {
    let part =
        mail_domain::mime::calendar_part(raw).ok_or(CoreError::from(InviteError::NoCalendar))?;
    let calendar = ical::parse(&part.text)?;
    let invite = mail_domain::pim::summarise(&calendar, me)
        .ok_or(CoreError::from(InviteError::NoInvitation))?;
    let main = calendar
        .main_event()
        .ok_or(CoreError::from(InviteError::NoInvitation))?;
    let standing = match (&invite.me, attendance) {
        (Me::Invited { address, .. }, Some(attendance)) => Some(Standing {
            address,
            answer: PartStat::from(attendance),
        }),
        _ => None,
    };
    Ok(Event {
        uid: invite.uid.clone(),
        ics: ical::stored(&calendar, main, standing, &product()),
        // An event with no title is put in with none: the store shows its own word for it.
        summary: invite.title.clone().unwrap_or_default(),
        when: placed(&invite.when, zone)?,
        location: invite.location.clone(),
        description: invite.description.clone(),
    })
}

/// A store's time for `when`.
fn placed(when: &When, zone: &TimeZone) -> Result<account_calendar::When, CoreError> {
    let date = |day: jiff::civil::Date| Date {
        year: i32::from(day.year()),
        month: day.month() as u8,
        day: day.day() as u8,
    };
    // The earlier of two readings a clock change repeats; a reading it skips has none.
    let local = |at: jiff::civil::DateTime| {
        zone.to_ambiguous_timestamp(at)
            .earlier()
            // a local time that falls in no instant is no time
            .ok()
            .map(|at| Instant(at.as_second()))
    };
    Ok(match when {
        When::Unstated => return Err(CoreError::from(InviteError::NoTimeToKeep)),
        When::AllDay { first, last } => account_calendar::When::AllDay {
            first: date(*first),
            last: date(*last),
        },
        When::Timed { start, end, .. } => {
            let start = Instant(start.as_second());
            account_calendar::When::Timed {
                start,
                end: end.map_or(start, |end| Instant(end.as_second())),
            }
        }
        When::Floating { start, end, .. } => {
            let first = local(*start).ok_or(CoreError::from(InviteError::NoTimeToKeep))?;
            account_calendar::When::Timed {
                start: first,
                end: end.and_then(local).unwrap_or(first),
            }
        }
    })
}

/// Put `event` into `calendar`: a new event, or the one with its `UID` replaced.
pub async fn add<S: CalendarStore>(
    store: &S,
    calendar: &str,
    event: &Event,
) -> Result<Stored, CoreError> {
    store.put(calendar, event).await.map_err(CoreError::from)
}

/// Bring the calendar in step with an answer.
///
/// Accepting or saying maybe puts `event` (written with that answer) in the calendar, adding it
/// or updating the stored one. Declining takes the event out if it is there, and does not add
/// it if it is not: a store keeps no attendee status of its own that a declined event could
/// carry, and a calendar full of what the person declined is no calendar.
pub async fn follow_answer<S: CalendarStore>(
    store: &S,
    calendar: &str,
    event: &Event,
    attendance: Attendance,
) -> Result<Followed, CoreError> {
    match attendance {
        Attendance::Accepted | Attendance::Tentative => {
            add(store, calendar, event).await.map(Followed::Kept)
        }
        Attendance::Declined => {
            let gone = store.remove(calendar, &event.uid).await?;
            Ok(if gone {
                Followed::Removed
            } else {
                Followed::Absent
            })
        }
    }
}

/// Take the event a cancellation names out of `calendar`. `true` when it was there.
pub async fn follow_cancellation<S: CalendarStore>(
    store: &S,
    calendar: &str,
    uid: &str,
) -> Result<bool, CoreError> {
    store.remove(calendar, uid).await.map_err(CoreError::from)
}

/// A calendar store's calendars, or none when it cannot say: a store that cannot be reached
/// offers nothing to choose, and the reason is logged for whoever looks.
pub async fn calendars<S: CalendarStore>(store: &S) -> Vec<CalendarRef> {
    store
        .calendars()
        .await
        .or_log_default("the calendar store's calendars could not be listed")
}
