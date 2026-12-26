//! A calendar store: the calendars a person keeps, and an event put into one, found in one by
//! its `UID`, and taken out of one.
//!
//! [`CalendarStore`] is the seam an invitation's answer goes through. Each platform implements
//! it over its own store: the Mac over EventKit (`mail-appkit`), and elsewhere the system's
//! calendar app, handed the event as a file (`mail-ui`'s reader). The iCalendar text stays the
//! caller's: an [`Event`] carries it whole, beside the few fields a store that takes no iCalendar
//! needs, read from that text by the caller's own parser.

use jiff::Timestamp;
use jiff::civil::Date;
use std::error::Error;
use std::future::Future;
use std::sync::Arc;

/// A store of calendars and their events.
///
/// Every method is one exchange with the store, or a few: nothing is cached between calls, so a
/// caller that puts and then finds sees the store's own answer.
pub trait CalendarStore: Send + Sync {
    /// Whether the store can say what it holds, so that an event put there can be found and
    /// changed later. One that only hands events on to another program cannot.
    fn answers(&self) -> bool {
        true
    }

    /// Every calendar the store holds, in its order.
    fn calendars(&self) -> impl Future<Output = Result<Vec<CalendarRef>, CalendarError>> + Send;

    /// The event with `uid` in `calendar`, `None` when there is none.
    fn find(
        &self,
        calendar: &str,
        uid: &str,
    ) -> impl Future<Output = Result<Option<Stored>, CalendarError>> + Send;

    /// Put `event` into `calendar`: a new one, or the one with its `UID` replaced. The answer is
    /// the event as stored.
    fn put(
        &self,
        calendar: &str,
        event: &Event,
    ) -> impl Future<Output = Result<Stored, CalendarError>> + Send;

    /// Take the event with `uid` out of `calendar`. `true` when there was one.
    fn remove(
        &self,
        calendar: &str,
        uid: &str,
    ) -> impl Future<Output = Result<bool, CalendarError>> + Send;
}

/// One calendar of a store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarRef {
    /// What the store knows it by, and what [`CalendarStore`]'s methods take.
    pub id: String,
    /// The name a person gave it.
    pub name: String,
    /// Its colour as the store writes it (`#0082c9`, `#0082c9FF`), when it has one.
    pub color: Option<String>,
    /// Whether events may be put into it. A store that does not say is taken as writable.
    pub writable: bool,
}

/// An event to put into a store.
///
/// `ics` is the whole iCalendar object (a `VCALENDAR` with the event and any `VTIMEZONE` it
/// names), as the caller wrote or received it. The other fields are the same event as the
/// caller's parser read it, for a store that keeps only these.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// The event's `UID`.
    pub uid: String,
    /// The iCalendar text.
    pub ics: String,
    /// `SUMMARY`.
    pub summary: String,
    /// `DTSTART` and `DTEND` (or `DURATION`).
    pub when: When,
    /// `LOCATION`.
    pub location: Option<String>,
    /// `DESCRIPTION`.
    pub description: Option<String>,
}

/// When an event is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    /// Whole days, `last` included, on whatever clock the calendar is read by.
    AllDay {
        /// The first day.
        first: Date,
        /// The last day.
        last: Date,
    },
    /// From `start` until `end`.
    Timed {
        /// When it starts.
        start: Timestamp,
        /// When it ends.
        end: Timestamp,
    },
}

/// An event as a store holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stored {
    /// The calendar it is in.
    pub calendar: String,
    /// Its `UID`.
    pub uid: String,
    /// What the store knows it by.
    pub id: String,
    /// Its version as the store last said it, when the store says one.
    pub version: Option<String>,
    /// Its iCalendar text, from a store that keeps one.
    pub ics: Option<String>,
}

/// What a failure in the calendar service came from.
pub type Cause = Arc<dyn Error + Send + Sync>;

/// Why a calendar store did not do what it was asked.
#[derive(Debug, Clone, thiserror::Error)]
pub enum CalendarError {
    /// The person has not let mailo use their calendars, or took that back.
    #[error("the calendar store refused access")]
    Unauthorized,
    /// What was asked cannot be put in the store as it is (an all-day event on a day the
    /// store's clock cannot place).
    #[error("the calendar store cannot hold this: {what}")]
    Malformed {
        /// What could not be held.
        what: String,
    },
    /// The calendar service refused or failed a call.
    #[error("the calendar service failed: {what}")]
    Service {
        /// What was asked.
        what: String,
        /// Why, when the service said.
        #[source]
        source: Option<Cause>,
    },
}

impl CalendarError {
    /// Something the store cannot hold, as `what` says.
    pub fn malformed(what: impl Into<String>) -> Self {
        CalendarError::Malformed { what: what.into() }
    }

    /// A call the calendar service failed, because of `source`.
    pub fn service(what: impl Into<String>, source: impl Error + Send + Sync + 'static) -> Self {
        CalendarError::Service {
            what: what.into(),
            source: Some(Arc::new(source)),
        }
    }

    /// A call the calendar service failed, with nothing more to say why.
    pub fn service_failed(what: impl Into<String>) -> Self {
        CalendarError::Service {
            what: what.into(),
            source: None,
        }
    }
}
