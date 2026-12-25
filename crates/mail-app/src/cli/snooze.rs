//! What `mailo snooze`, `mailo wake` and `mailo pin` say once they have done it.

use jiff::Timestamp;
use jiff::tz::TimeZone;
use mail_logic::when::{HourCycle, Stamp, stamp};

/// `mailo snooze`: the instant the phrase meant, in the user's time and by their `clock`.
pub fn snoozed(at: Timestamp, clock: HourCycle) -> String {
    format!(
        "snoozed until {}\n",
        stamp(at, &TimeZone::system(), Stamp::Full, clock)
    )
}

/// `mailo wake`.
pub fn woke() -> String {
    "back in the inbox\n".to_owned()
}

/// `mailo archive`.
pub fn archived() -> String {
    "archived\n".to_owned()
}

/// `mailo pin`: whether the conversation is pinned now.
pub fn pinned(now_pinned: bool) -> String {
    if now_pinned {
        "pinned\n".to_owned()
    } else {
        "unpinned\n".to_owned()
    }
}
