//! Reading a typed time: the words people put off a conversation, a send or a reminder until.
//!
//! Resolved in the reader's zone against a `now` the caller supplies, so a call never depends on
//! when it runs. Putting a conversation off, and bringing it back, is `mail_core::snooze`.

use jiff::civil::{Date, DateTime, Time, Weekday};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use mail_domain::{MailboxRole, Snooze, ThreadSummary};

/// When `summary` came back to the inbox from a snooze, while it is there and has not been opened
/// since: opening it is what ends a snooze whose time has passed (`mail_core::history::record`).
pub fn back_since(summary: &ThreadSummary, now: Timestamp) -> Option<Timestamp> {
    match summary.snooze {
        Snooze::Until(at) if at <= now && summary.mailboxes.contains(MailboxRole::Inbox) => {
            Some(at)
        }
        _ => None,
    }
}

/// When the menu's row for `phrase` (one of [`snooze_until`]'s words) would bring a conversation
/// back, or `None` where the row would not mean what it says and is left out: "Later Today" when
/// three hours on is tomorrow, and "This Weekend" on a Saturday or Sunday, when the coming
/// Saturday is next week's. A typed phrase is read by [`snooze_until`] whatever the day.
pub fn offered(phrase: &str, now: Timestamp, zone: &TimeZone) -> Option<Timestamp> {
    // A phrase that names no time has no row.
    let at = snooze_until(phrase, now, zone).ok()?;
    let today = now.to_zoned(zone.clone()).date();
    let means_it = match phrase {
        "later" => at.to_zoned(zone.clone()).date() == today,
        "weekend" => !matches!(today.weekday(), Weekday::Saturday | Weekday::Sunday),
        _ => true,
    };
    means_it.then_some(at)
}

/// When a conversation should come back.
///
/// The vocabulary is small on purpose. "Snooze until a quarter past four on the third Tuesday"
/// is a calendar; what a mail client needs is the four or five answers people actually give,
/// plus an exact date for the rest.
///
/// Resolved in the reader's zone and against a `now` the caller supplies — a function that reads
/// the clock decides its own test's answer, and one that assumes UTC sends "tomorrow morning" to
/// the middle of tonight for anyone east of Greenwich.
///
/// | phrase | means |
/// | --- | --- |
/// | `later` | three hours from now |
/// | `tonight` | 19:00 today, or tomorrow if that has passed |
/// | `tomorrow` | 09:00 tomorrow |
/// | `weekend` | 09:00 on the coming Saturday |
/// | `monday` … `sunday` | 09:00 on the next such day |
/// | `today 17:00`, `tomorrow 9`, `fri 17:00` | that day, at that hour |
/// | `+90m`, `+2h`, `+3d` | that much from now |
/// | `2026-09-25` | 09:00 that day |
/// | `2026-09-25 14:30` | exactly that |
pub fn snooze_until(phrase: &str, now: Timestamp, zone: &TimeZone) -> Result<Timestamp, TimeError> {
    /// The hour a morning starts, for every phrase that means "a day" rather than "a time".
    const MORNING: i8 = 9;
    /// And an evening.
    const EVENING: i8 = 19;

    let here = now.to_zoned(zone.clone());
    let phrase = phrase.trim().to_ascii_lowercase();
    let at = |day: Date, hour: i8| -> Result<Timestamp, TimeError> {
        let time = Time::new(hour, 0, 0, 0).map_err(|_| TimeError::NotAnHour {
            hour: u32::from(hour.unsigned_abs()),
        })?;
        local_instant(zone, day.to_datetime(time))
    };

    if let Some(rest) = phrase.strip_prefix('+') {
        return relative(rest, now);
    }
    let today = here.date();
    match phrase.as_str() {
        "later" => return Ok(now + SignedDuration::from_hours(3)),
        "tonight" | "evening" => {
            // If the evening has already gone, the next one is tomorrow's — not one in the past.
            return if here.hour() < EVENING {
                at(today, EVENING)
            } else {
                at(
                    today.tomorrow().map_err(|_| TimeError::NoTomorrow)?,
                    EVENING,
                )
            };
        }
        "tomorrow" => {
            return at(
                today.tomorrow().map_err(|_| TimeError::NoTomorrow)?,
                MORNING,
            );
        }
        "weekend" | "saturday" | "sat" => {
            return at(next_weekday(today, Weekday::Saturday), MORNING);
        }
        _ => {}
    }
    if let Some(day) = weekday_named(&phrase) {
        return at(next_weekday(today, day), MORNING);
    }
    if let Ok(date) = Date::strptime("%Y-%m-%d", &phrase) {
        return at(date, MORNING);
    }
    if let Ok(naive) = DateTime::strptime("%Y-%m-%d %H:%M", &phrase) {
        return local_instant(zone, naive);
    }
    if let Some((day, clock)) = phrase.split_once(char::is_whitespace)
        && let Some((hour, minute)) = clock_of(clock.trim())
    {
        let date = match day {
            "today" => Some(today),
            "tomorrow" => today.tomorrow().ok(), // none past the last day a date can hold
            "weekend" | "saturday" | "sat" => Some(next_weekday(today, Weekday::Saturday)),
            _ => weekday_named(day)
                .map(|named| next_weekday(today, named))
                // Text that is no date in this form names no day.
                .or_else(|| Date::strptime("%Y-%m-%d", day).ok()),
        };
        if let Some(naive) = date.and_then(|date| {
            // `clock_of` gives an hour under 24 and a minute under 60, a time that always is.
            Time::new(hour, minute, 0, 0)
                // `Time::new` fails only outside a day, which the clamps above rule out
                .ok()
                .map(|time| date.to_datetime(time))
        }) {
            return local_instant(zone, naive);
        }
    }
    Err(TimeError::Unknown {
        phrase,
        example: example_day(today),
    })
}

/// The instant a local time names in `zone`. A time a daylight-saving jump skipped resolves to
/// the next valid instant, the honest answer rather than an error about clocks.
fn local_instant(zone: &TimeZone, local: DateTime) -> Result<Timestamp, TimeError> {
    zone.to_timestamp(local).map_err(|_| TimeError::NoLocalTime)
}

/// `9`, `17`, `9:30`, `17:00`: an hour of the day, with its minutes when they are written.
fn clock_of(text: &str) -> Option<(i8, i8)> {
    let (hour, minute) = match text.split_once(':') {
        Some((hour, minute)) if minute.len() == 2 => (hour, minute),
        Some(_) => return None,
        None => (text, "00"),
    };
    let all_digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    if !all_digits(hour) || hour.len() > 2 || !all_digits(minute) {
        return None;
    }
    // At most two digits each, checked above: they always parse.
    let (hour, minute) = (hour.parse::<i8>().ok()?, minute.parse::<i8>().ok()?);
    (hour < 24 && minute < 60).then_some((hour, minute))
}

/// `90m`, `2h`, `3d` — the part after a `+`.
fn relative(rest: &str, now: Timestamp) -> Result<Timestamp, TimeError> {
    let rest = rest.trim();
    let (digits, unit) = rest.split_at(rest.len().saturating_sub(1));
    let count: i64 = digits.parse().map_err(|_| TimeError::NotACount {
        rest: rest.to_owned(),
    })?;
    if count <= 0 {
        return Err(TimeError::Backwards);
    }
    let seconds_each: i64 = match unit {
        "m" => 60,
        "h" => 3600,
        "d" => 86_400,
        _ => {
            return Err(TimeError::BadUnit {
                unit: unit.to_owned(),
            });
        }
    };
    let too_long = || TimeError::TooLong {
        rest: rest.to_owned(),
    };
    let delta = count
        .checked_mul(seconds_each)
        .map(SignedDuration::from_secs)
        .ok_or_else(too_long)?;
    now.checked_add(delta).map_err(|_| too_long())
}

fn weekday_named(name: &str) -> Option<Weekday> {
    Some(match name {
        "monday" | "mon" => Weekday::Monday,
        "tuesday" | "tue" => Weekday::Tuesday,
        "wednesday" | "wed" => Weekday::Wednesday,
        "thursday" | "thu" => Weekday::Thursday,
        "friday" | "fri" => Weekday::Friday,
        "sunday" | "sun" => Weekday::Sunday,
        _ => return None,
    })
}

/// The next `want` strictly after `from`. Never today: "monday" said on a Monday means the one
/// coming, not the hour that has already passed.
fn next_weekday(from: Date, want: Weekday) -> Date {
    let mut day = from;
    for _ in 0..7 {
        day = day.tomorrow().unwrap_or(day);
        if day.weekday() == want {
            return day;
        }
    }
    day
}

/// A date a week on from `today`, for a message to show how one is written: never one that has
/// passed.
pub(crate) fn example_day(today: Date) -> Date {
    // The last week a date can hold has nothing a week on: today says the form as well.
    today
        .checked_add(jiff::Span::new().days(7))
        .unwrap_or(today)
}

/// A time that was typed and could not be read, or cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TimeError {
    #[error("{hour}:00 isn’t a time")]
    NotAnHour { hour: u32 },
    #[error("no tomorrow")]
    NoTomorrow,
    /// A daylight-saving jump skipped it, or the zone has no such instant.
    #[error("that local time doesn’t exist")]
    NoLocalTime,
    #[error(
        "{phrase:?} isn’t a time I know. Try: later, tonight, tomorrow, tomorrow 9, weekend, \
         monday…sunday, fri 17:00, +2h, +3d, {example}, or \"{example} 14:30\""
    )]
    Unknown { phrase: String, example: Date },
    #[error("{rest:?} isn’t a number of minutes, hours or days")]
    NotACount { rest: String },
    #[error("That time isn’t later than now. Pick a later one.")]
    Backwards,
    #[error("{unit:?} isn’t m, h or d")]
    BadUnit { unit: String },
    #[error("{rest:?} is longer than a mail client can wait")]
    TooLong { rest: String },
    /// A reminder was asked for with no time given.
    #[error("Type a time: tomorrow 9, fri 17:00, +3d, {example}")]
    Blank { example: Date },
    #[error("{stamp} has already passed. Pick a later time.")]
    Passed { stamp: String },
    #[error("{text:?} isn’t a date: write year-month-day, with Thour:minute after it for a time")]
    NotADate { text: String },
    #[error("{text} doesn’t exist in this time zone")]
    NoSuchInstant { text: String },
}

impl From<TimeError> for String {
    fn from(error: TimeError) -> Self {
        error.to_string()
    }
}

#[cfg(test)]
mod snoozing {
    use super::*;

    fn taipei() -> TimeZone {
        TimeZone::fixed(jiff::tz::Offset::from_seconds(8 * 3600).unwrap())
    }

    /// Tuesday 2026-09-22, 14:00 in Taipei (06:00 UTC).
    fn now() -> Timestamp {
        jiff::civil::date(2026, 9, 22)
            .at(6, 0, 0, 0)
            .to_zoned(TimeZone::UTC)
            .unwrap()
            .timestamp()
    }

    /// What a phrase resolves to, written in the reader's zone.
    fn until(phrase: &str) -> String {
        snooze_until(phrase, now(), &taipei())
            .map(|t| {
                t.to_zoned(taipei())
                    .strftime("%a %Y-%m-%d %H:%M")
                    .to_string()
            })
            .unwrap_or_else(|e| format!("error: {e}"))
    }

    #[test]
    fn what_people_type_resolves_to_a_time() {
        const CASES: &[(&str, &str)] = &[
            ("later", "Tue 2026-09-22 17:00"),
            ("tonight", "Tue 2026-09-22 19:00"),
            ("tomorrow", "Wed 2026-09-23 09:00"),
            ("weekend", "Sat 2026-09-26 09:00"),
            ("friday", "Fri 2026-09-25 09:00"),
            // Case and surrounding space are not part of what was meant.
            ("  ToMorrow ", "Wed 2026-09-23 09:00"),
            // Said on a Tuesday afternoon, "tuesday" cannot mean this morning.
            ("tuesday", "Tue 2026-09-29 09:00"),
            ("+90m", "Tue 2026-09-22 15:30"),
            ("+2h", "Tue 2026-09-22 16:00"),
            ("+3d", "Fri 2026-09-25 14:00"),
            ("2026-12-25", "Fri 2026-12-25 09:00"),
            ("2026-12-25 14:30", "Fri 2026-12-25 14:30"),
        ];
        for (phrase, want) in CASES {
            assert_eq!(until(phrase), *want, "{phrase:?}");
        }
    }

    #[test]
    fn a_refusal_shows_a_date_that_has_not_passed_and_says_what_was_wrong() {
        // A week on from the Tuesday it is now.
        assert!(
            until("nonsense").contains("2026-09-29, or \"2026-09-29 14:30\""),
            "{}",
            until("nonsense")
        );
        assert_eq!(
            until("+0h"),
            "error: That time isn’t later than now. Pick a later one."
        );
    }

    #[test]
    fn tonight_after_the_evening_is_tomorrow_evening() {
        // 22:00 in Taipei, which is 14:00 UTC. The alternative is a snooze into the past, which
        // `Filter::SnoozeDue` would make due immediately — a snooze that appears to do nothing.
        let late = jiff::civil::date(2026, 9, 22)
            .at(14, 0, 0, 0)
            .to_zoned(TimeZone::UTC)
            .unwrap()
            .timestamp();
        let got = snooze_until("tonight", late, &taipei()).unwrap();
        assert_eq!(
            got.to_zoned(taipei())
                .strftime("%a %Y-%m-%d %H:%M")
                .to_string(),
            "Wed 2026-09-23 19:00"
        );
        assert!(got > late, "a snooze must be in the future");
    }

    #[test]
    fn a_date_is_read_in_the_readers_zone_not_in_utc() {
        // 09:00 on Christmas morning in Taipei is 01:00 UTC. Read as UTC it would land at
        // 17:00 local — the afternoon of a day the user said "morning" about.
        let at = snooze_until("2026-12-25", now(), &taipei()).unwrap();
        assert_eq!(
            at.strftime("%Y-%m-%d %H:%M").to_string(),
            "2026-12-25 01:00"
        );
        let in_utc = snooze_until("2026-12-25", now(), &TimeZone::UTC).unwrap();
        assert_eq!(
            in_utc.strftime("%Y-%m-%d %H:%M").to_string(),
            "2026-12-25 09:00"
        );
    }

    #[test]
    fn everything_it_returns_is_in_the_future() {
        // The property that matters: a snooze into the past is due the instant it is made, so
        // the conversation never leaves the inbox and the feature silently does nothing.
        for phrase in [
            "later",
            "tonight",
            "tomorrow",
            "weekend",
            "monday",
            "tuesday",
            "wednesday",
            "thursday",
            "friday",
            "saturday",
            "sunday",
            "+1m",
            "+1h",
            "+1d",
        ] {
            let at =
                snooze_until(phrase, now(), &taipei()).unwrap_or_else(|e| panic!("{phrase}: {e}"));
            assert!(at > now(), "{phrase} resolved to {at}, which is not later");
        }
    }

    #[test]
    fn a_phrase_it_does_not_know_says_what_it_does() {
        let why = snooze_until("next fortnight", now(), &taipei())
            .unwrap_err()
            .to_string();
        assert!(why.contains("tomorrow") && why.contains("+2h"), "{why}");
        // Nonsense that looks like an offset, too.
        assert!(snooze_until("+", now(), &taipei()).is_err());
        assert!(snooze_until("+2y", now(), &taipei()).is_err());
        assert!(
            snooze_until("+0h", now(), &taipei()).is_err(),
            "zero is not forwards"
        );
        assert!(
            snooze_until("-2h", now(), &taipei()).is_err(),
            "nor is backwards"
        );
        assert!(snooze_until("", now(), &taipei()).is_err());
    }

    #[test]
    fn a_row_is_offered_only_while_it_means_what_it_says() {
        let zone = taipei();
        let local = |day: i8, hour: i8, minute: i8| {
            zone.to_timestamp(jiff::civil::date(2026, 9, day).at(hour, minute, 0, 0))
                .unwrap()
        };
        // 2026-09-25 is a Friday.
        let cases = [
            ("later", local(22, 20, 59), Some(local(22, 23, 59))),
            ("later", local(22, 21, 0), None),
            ("later", local(22, 22, 0), None),
            ("later", local(23, 0, 30), Some(local(23, 3, 30))),
            ("weekend", local(25, 22, 0), Some(local(26, 9, 0))),
            ("weekend", local(26, 8, 0), None),
            ("weekend", local(27, 12, 0), None),
            (
                "weekend",
                local(28, 9, 0),
                Some(
                    jiff::civil::date(2026, 10, 3)
                        .at(9, 0, 0, 0)
                        .to_zoned(taipei())
                        .unwrap()
                        .timestamp(),
                ),
            ),
            ("tomorrow", local(26, 23, 0), Some(local(27, 9, 0))),
        ];
        for (phrase, now, want) in cases {
            assert_eq!(offered(phrase, now, &zone), want, "{phrase} at {now}");
        }
        // Typed, the words mean what they did.
        assert!(snooze_until("later", local(22, 22, 0), &zone).is_ok());
        assert!(snooze_until("weekend", local(26, 8, 0), &zone).is_ok());
    }

    #[test]
    fn a_conversation_is_back_once_its_time_has_passed_and_while_it_is_in_the_inbox() {
        use mail_domain::{MailboxRole, MailboxSet, Snooze};
        let hour = jiff::SignedDuration::from_hours(1);
        let (passed, ahead) = (now() - hour, now() + hour);
        // (its snooze, where it is, since when it is back)
        let cases = [
            (Snooze::Until(passed), MailboxRole::Inbox, Some(passed)),
            (Snooze::Until(now()), MailboxRole::Inbox, Some(now())),
            (Snooze::Until(ahead), MailboxRole::Inbox, None),
            (Snooze::Until(passed), MailboxRole::Archive, None),
            (Snooze::Inactive, MailboxRole::Inbox, None),
        ];
        for (snooze, place, want) in cases {
            let summary = mail_domain::ThreadSummary {
                snooze,
                mailboxes: MailboxSet::only(place),
                ..mail_domain::testing::summary()
            };
            assert_eq!(
                super::back_since(&summary, now()),
                want,
                "{snooze:?} {place:?}"
            );
        }
    }
}
