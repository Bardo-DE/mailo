//! Writing an instant the way the person reading it keeps time: the list's column, the
//! reader's header, the attribution line above quoted text.

use jiff::civil::{Date, Time};
use jiff::tz::TimeZone;
use jiff::{Timestamp, Zoned};

/// How the person reading keeps the hours of the day: `14:05` or `2:05 PM`.
///
/// One setting for the whole desktop, which the application reads and hands down; this crate
/// reads no locale and no settings file. Twenty-four hours when nothing says otherwise, because
/// that is what every stamp here wrote before there was a choice, and it is the reading no one
/// mistakes for the other half of the day.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HourCycle {
    /// `2:05 PM`, `12:00 AM` at midnight.
    H12,
    /// `14:05`, `00:00` at midnight.
    #[default]
    H23,
}

/// A time of day as the person keeps time: `14:05`, or `2:05 PM`.
///
/// The one place an hour is written for a person. The snooze menu wrote twelve hours while
/// everything around it wrote twenty-four, each with its own pattern; every stamp below, and
/// every surface that shows an hour, now comes here. A calendar's floating times (no zone) come through
/// `hour_text`, which writes them the same way.
pub fn time_of_day(at: &Zoned, clock: HourCycle) -> String {
    hour_text(at.time(), clock)
}

/// An hour on the person's clock: `14`, or `2 PM`.
pub fn hour_name(hour: i8, clock: HourCycle) -> String {
    match clock {
        HourCycle::H12 => {
            let half = if hour < 12 { "AM" } else { "PM" };
            format!("{} {half}", (hour + 11) % 12 + 1)
        }
        HourCycle::H23 => format!("{hour:02}"),
    }
}

/// [`time_of_day`] for a time with no zone: a calendar's floating times.
pub(crate) fn hour_text(at: Time, clock: HourCycle) -> String {
    let pattern = match clock {
        HourCycle::H12 => "%-I:%M %p",
        HourCycle::H23 => "%H:%M",
    };
    at.strftime(pattern).to_string()
}

/// Where an instant appears, and therefore how much of it is written.
///
/// An enum rather than a format string at each call site, because the call sites disagreed
/// about the pattern and agreed about the bug.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stamp {
    /// A row in a list: `09-22 09:02`. The year is omitted; the column is narrow and the
    /// question a list answers is "when today".
    Row,
    /// A message in the reader: `2026-09-22 09:02`. Opened deliberately, so it says everything.
    Full,
    /// The attribution line above quoted text: `Tue, 22 Sep 2026 at 09:02`.
    ///
    /// The one stamp that leaves this machine. It is written into the body of a reply, so a
    /// wrong one is wrong in someone else's mailbox, permanently, and no later fix reaches it.
    Quote,
    /// A moment a few days off, where the day matters less than the hour: `Tue 08:00`.
    Weekday,
    /// The time of day alone: `08:00`.
    Clock,
}

impl Stamp {
    /// What is written ahead of the time of day, which [`time_of_day`] writes.
    fn day(self) -> Option<&'static str> {
        match self {
            Stamp::Row => Some("%m-%d"),
            Stamp::Full => Some("%Y-%m-%d"),
            Stamp::Quote => Some("%a, %d %b %Y at"),
            Stamp::Weekday => Some("%a"),
            Stamp::Clock => None,
        }
    }
}

/// How a list row writes an instant: precisely enough to be useful, briefly enough to fit.
///
/// The time for today, a weekday for the last week, a day and month within the year, and a full
/// date beyond it. This is what every mail client does and for the same reason — the shell wrote
/// `Sep 22` on a message that arrived an hour ago, which is both the least useful answer
/// available and the same answer it gives for a message from three weeks ago.
///
/// `now` is a parameter for the usual reason: a function that reads the clock decides its own
/// test's answer.
pub fn listed(instant: Timestamp, now: Timestamp, zone: &TimeZone, clock: HourCycle) -> String {
    let then = instant.to_zoned(zone.clone());
    let today = now.to_zoned(zone.clone());
    // Calendar days, not elapsed hours: 23:50 yesterday is not "today" because it is within
    // twenty-four hours, and 00:10 this morning is.
    let days = days_between(then.date(), today.date());
    if days == 0 {
        time_of_day(&then, clock)
    } else if (1..7).contains(&days) {
        then.strftime("%a").to_string()
    } else if then.year() == today.year() {
        then.strftime("%b %d").to_string()
    } else {
        // A year old. The year is the only part that still says anything.
        then.strftime("%Y-%m-%d").to_string()
    }
}

/// How many calendar days `to` is after `from`; negative when it is before.
fn days_between(from: Date, to: Date) -> i64 {
    i64::from((to - from).get_days())
}

/// A time to come as a person says it: `Today 17:00`, `Tomorrow 08:00`, `Tue 08:00` within the
/// week, `Tue 6 Oct 08:00` past it, with the year only when it is not this one. The one wording
/// for a time something waits until: the window's Sends menu and outbox pill, and the command
/// line's scheduled sends.
pub fn upcoming(instant: Timestamp, now: Timestamp, zone: &TimeZone, clock: HourCycle) -> String {
    let there = instant.to_zoned(zone.clone());
    let here = now.to_zoned(zone.clone());
    let clock = time_of_day(&there, clock);
    match days_between(here.date(), there.date()) {
        -1 => format!("Yesterday {clock}"),
        0 => format!("Today {clock}"),
        1 => format!("Tomorrow {clock}"),
        2..=6 => format!("{} {clock}", there.strftime("%a")),
        _ if there.year() == here.year() => format!("{} {clock}", there.strftime("%a %-d %b")),
        _ => format!("{} {clock}", there.strftime("%a %-d %b %Y")),
    }
}

/// Write an instant the way the person reading it keeps time.
///
/// Every instant is stored in UTC, which is the only sane way to keep one, and every instant a
/// person reads is in their own zone. Nothing converted between the two: the list, the reader
/// and the drafts list each formatted the `Timestamp` directly. On this machine —
/// `Asia/Taipei`, `+0800` — mail that arrived at 09:02 was shown as 01:02, and every message
/// that arrived after 16:00 was filed under the previous day. At the moment this was found the
/// clock read 07:25 on the 22nd and the whole application was showing the 21st.
///
/// The zone is a parameter and not `Local` read from inside, because a function that reads the
/// machine's zone can only be tested against whatever that machine is set to — which on a
/// machine set to UTC is the bug passing.
///
/// The hour is written as `clock` says ([`time_of_day`]).
pub fn stamp(instant: Timestamp, zone: &TimeZone, stamp: Stamp, clock: HourCycle) -> String {
    let there = instant.to_zoned(zone.clone());
    let time = time_of_day(&there, clock);
    match stamp.day() {
        Some(day) => format!("{} {time}", there.strftime(day)),
        None => time,
    }
}

/// Dates, which were shown in UTC everywhere.
#[cfg(test)]
mod stamps {
    use super::*;
    use jiff::tz::Offset;

    fn taipei() -> TimeZone {
        TimeZone::fixed(Offset::from_seconds(8 * 3600).unwrap())
    }

    /// 2026-09-22 09:02 in Taipei, which is 01:02 the same day in UTC.
    fn morning() -> Timestamp {
        jiff::civil::date(2026, 9, 22)
            .at(1, 2, 0, 0)
            .to_zoned(TimeZone::UTC)
            .unwrap()
            .timestamp()
    }

    #[test]
    fn an_hour_is_named_on_the_persons_clock() {
        for (hour, twelve, twenty_four) in [
            (0, "12 AM", "00"),
            (9, "9 AM", "09"),
            (12, "12 PM", "12"),
            (23, "11 PM", "23"),
        ] {
            assert_eq!(hour_name(hour, HourCycle::H12), twelve);
            assert_eq!(hour_name(hour, HourCycle::H23), twenty_four);
        }
    }

    #[test]
    fn an_instant_is_written_in_the_readers_zone_not_in_utc() {
        let utc = |day, h, m| {
            jiff::civil::date(2026, 9, day)
                .at(h, m, 0, 0)
                .to_zoned(TimeZone::UTC)
                .unwrap()
                .timestamp()
        };
        // Five behind, so an instant just after midnight is the day before: a client that only
        // ever shifted forward would be wrong here.
        let newyork = TimeZone::fixed(Offset::from_seconds(-5 * 3600).unwrap());
        // 23:30 UTC is 07:30 the next morning in Taipei. Shown as UTC, every message that
        // arrived after 16:00 local carried the previous day's date.
        let evening = utc(21, 23, 30);
        let cases = [
            ("a row", morning(), taipei(), Stamp::Row, "09-22 09:02"),
            (
                "in full",
                morning(),
                taipei(),
                Stamp::Full,
                "2026-09-22 09:02",
            ),
            (
                "an evening, ahead",
                evening,
                taipei(),
                Stamp::Row,
                "09-22 07:30",
            ),
            (
                "an evening, in UTC",
                evening,
                TimeZone::UTC,
                Stamp::Row,
                "09-21 23:30",
            ),
            (
                "behind UTC",
                utc(22, 3, 15),
                newyork,
                Stamp::Row,
                "09-21 22:15",
            ),
        ];
        for (case, instant, zone, shape, want) in cases {
            assert_eq!(stamp(instant, &zone, shape, HourCycle::H23), want, "{case}");
        }
    }

    /// The clock reads 2026-09-22 14:00 in Taipei.
    fn now() -> Timestamp {
        jiff::civil::date(2026, 9, 22)
            .at(6, 0, 0, 0)
            .to_zoned(TimeZone::UTC)
            .unwrap()
            .timestamp()
    }

    #[test]
    fn todays_mail_shows_a_time_and_older_mail_does_not() {
        let utc = |year, month, day, h, m| {
            jiff::civil::date(year, month, day)
                .at(h, m, 0, 0)
                .to_zoned(TimeZone::UTC)
                .unwrap()
                .timestamp()
        };
        let newyork = TimeZone::fixed(Offset::from_seconds(-5 * 3600).unwrap());
        let cases = [
            ("this morning", morning(), taipei(), "09:02"),
            // A different calendar day, so not a time.
            (
                "yesterday evening",
                utc(2026, 9, 21, 12, 0),
                taipei(),
                "Mon",
            ),
            // Today is a calendar day and not the last twenty-four hours: 00:10 this morning and
            // 23:50 last night are both fourteen hours ago.
            (
                "just after midnight",
                utc(2026, 9, 21, 16, 10),
                taipei(),
                "00:10",
            ),
            ("late last night", utc(2026, 9, 21, 15, 50), taipei(), "Mon"),
            // Past the weekday window, inside the year.
            ("three weeks ago", utc(2026, 9, 1, 2, 0), taipei(), "Sep 01"),
            (
                "another year",
                utc(2024, 11, 14, 22, 13),
                taipei(),
                "2024-11-15",
            ),
            // The instant that is today in Taipei is yesterday in New York.
            ("this morning, behind UTC", morning(), newyork, "Mon"),
        ];
        for (case, instant, zone, want) in cases {
            assert_eq!(
                listed(instant, now(), &zone, HourCycle::H23),
                want,
                "{case}"
            );
        }
    }

    #[test]
    fn the_hour_is_written_as_the_person_keeps_time() {
        let at = |h, m| Time::new(h, m, 0, 0).unwrap();
        for (time, h24, h12) in [
            (at(14, 5), "14:05", "2:05 PM"),
            (at(0, 0), "00:00", "12:00 AM"),
            (at(12, 0), "12:00", "12:00 PM"),
            (at(9, 30), "09:30", "9:30 AM"),
            (at(23, 59), "23:59", "11:59 PM"),
        ] {
            assert_eq!(hour_text(time, HourCycle::H23), h24);
            assert_eq!(hour_text(time, HourCycle::H12), h12);
        }
        // Twenty-four hours is what nothing chosen means: what every stamp wrote before.
        assert_eq!(HourCycle::default(), HourCycle::H23);
    }

    #[test]
    fn every_stamp_writes_its_hour_by_the_persons_clock() {
        let zone = taipei();
        assert_eq!(
            stamp(morning(), &zone, Stamp::Row, HourCycle::H12),
            "09-22 9:02 AM"
        );
        assert_eq!(
            stamp(morning(), &zone, Stamp::Quote, HourCycle::H12),
            "Tue, 22 Sep 2026 at 9:02 AM"
        );
        assert_eq!(
            stamp(morning(), &zone, Stamp::Quote, HourCycle::H23),
            "Tue, 22 Sep 2026 at 09:02"
        );
        assert_eq!(
            stamp(morning(), &zone, Stamp::Weekday, HourCycle::H12),
            "Tue 9:02 AM"
        );
        assert_eq!(
            stamp(morning(), &zone, Stamp::Clock, HourCycle::H12),
            "9:02 AM"
        );
    }

    #[test]
    fn the_list_and_a_time_to_come_follow_the_clock() {
        let zone = taipei();
        assert_eq!(listed(morning(), now(), &zone, HourCycle::H12), "9:02 AM");
        // Only today's row is an hour; the other shapes have none to write.
        let yesterday = jiff::civil::date(2026, 9, 21)
            .at(12, 0, 0, 0)
            .to_zoned(TimeZone::UTC)
            .unwrap()
            .timestamp();
        assert_eq!(listed(yesterday, now(), &zone, HourCycle::H12), "Mon");
        let tomorrow_evening = jiff::civil::date(2026, 9, 23)
            .at(11, 0, 0, 0)
            .to_zoned(TimeZone::UTC)
            .unwrap()
            .timestamp();
        assert_eq!(
            upcoming(tomorrow_evening, now(), &zone, HourCycle::H12),
            "Tomorrow 7:00 PM"
        );
        assert_eq!(
            upcoming(tomorrow_evening, now(), &zone, HourCycle::H23),
            "Tomorrow 19:00"
        );
    }
}
