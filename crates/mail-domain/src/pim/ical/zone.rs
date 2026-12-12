//! Where a time written in an invitation falls: `TZID` to a zone, and a clock reading in it to
//! an instant.
//!
//! Most senders name an IANA zone (`Europe/Berlin`). Outlook and Exchange name Windows zones
//! (`W. Europe Standard Time`), mapped through CLDR's table in `windows_zones`; some programs
//! prefix an IANA name with a path of their own (`/example.org/20260101_1/Europe/Berlin`). A
//! name none of those recognise is looked up among the calendar's own `VTIMEZONE`s, whose
//! `STANDARD` and `DAYLIGHT` rules are evaluated here — which is what a sender's invented name
//! (`Customized Time Zone`) relies on. A zone found nowhere leaves the time as a clock reading,
//! said to be one, rather than guessed at.

use super::rrule::{parts, weekday};
use super::{Moment, Observance, ZoneRules};
use jiff::Timestamp;
use jiff::civil::{Date, DateTime, Weekday};
use jiff::tz::{Offset, TimeZone};

/// The zone an event's times were written in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventZone {
    /// Written in UTC, which says nothing about where the organiser is.
    Utc,
    /// An IANA zone, found by name.
    Iana(TimeZone),
    /// A zone known only by the calendar's own rules for it, and the offset they give at the
    /// time in question.
    Rules { tzid: String, offset: Offset },
}

/// A [`Moment`] placed on the time line, as far as it can be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Placed {
    /// A whole day, in no zone.
    Day(Date),
    At {
        utc: Timestamp,
        zone: EventZone,
    },
    /// A clock reading meant to be read in whatever zone the reader is in.
    Floating(DateTime),
    /// A clock reading in a zone nothing could identify.
    UnknownZone {
        local: DateTime,
        tzid: String,
    },
}

/// Place `moment`, using the calendar's `zones` for any `TZID` that is not a known name.
pub fn place(moment: &Moment, zones: &[ZoneRules]) -> Placed {
    match moment {
        Moment::Date(day) => Placed::Day(*day),
        Moment::Utc(utc) => Placed::At {
            utc: *utc,
            zone: EventZone::Utc,
        },
        Moment::Floating(local) => Placed::Floating(*local),
        Moment::Zoned { local, tzid } => {
            if let Some(tz) = resolve_iana(tzid) {
                return match from_local(&tz, *local) {
                    Some(utc) => Placed::At {
                        utc,
                        zone: EventZone::Iana(tz),
                    },
                    // A reading outside the time line's range.
                    None => Placed::UnknownZone {
                        local: *local,
                        tzid: tzid.clone(),
                    },
                };
            }
            let rules = zones.iter().find(|z| z.tzid == *tzid);
            let placed = rules
                .and_then(|rules| offset_at(rules, *local))
                .and_then(|offset| Some((offset, offset.to_timestamp(*local).ok()?)));
            match placed {
                Some((offset, utc)) => Placed::At {
                    utc,
                    zone: EventZone::Rules {
                        tzid: tzid.clone(),
                        offset,
                    },
                },
                None => Placed::UnknownZone {
                    local: *local,
                    tzid: tzid.clone(),
                },
            }
        }
    }
}

/// The IANA zone a `TZID` names: an IANA name, a Windows name, or an IANA name at the end of a
/// sender's path prefix.
pub fn resolve_iana(tzid: &str) -> Option<TimeZone> {
    let tzid = tzid.trim();
    if tzid.is_empty() || tzid.len() > 200 {
        return None;
    }
    if let Some(tz) = named(tzid) {
        return Some(tz);
    }
    if let Some(iana) = windows(tzid) {
        return named(iana);
    }
    // `/example.org/20260101_1/America/New_York`: the longest tail that is a zone name.
    let segments: Vec<&str> = tzid.split('/').filter(|s| !s.is_empty()).collect();
    (1..segments.len())
        .filter_map(|skip| named(&segments[skip..].join("/")))
        .next()
}

/// The zone IANA calls `name`, from the system's database, else from the one built in.
///
/// An older spelling (`Asia/Calcutta`) is in the IANA database only as a link, and some systems
/// install their database without the links (Debian's and Ubuntu's `tzdata` without
/// `tzdata-legacy`); the built-in copy has them. The system's comes first, as it is the newer.
fn named(name: &str) -> Option<TimeZone> {
    TimeZone::get(name)
        .ok()
        .or_else(|| jiff::tz::TimeZoneDatabase::bundled().get(name).ok())
}

fn windows(name: &str) -> Option<&'static str> {
    windows_zones::iana(name).or_else(|| {
        windows_zones::WINDOWS_ZONES
            .iter()
            .find(|(windows, _)| windows.eq_ignore_ascii_case(name))
            .map(|(_, iana)| *iana)
    })
}

/// A clock reading in `tz` as an instant. In an autumn overlap the earlier of the two; in a
/// spring gap, the reading an hour on — what a clock that skipped the hour would have shown.
/// `None` only for a reading outside the range of the time line.
fn from_local(tz: &TimeZone, local: DateTime) -> Option<Timestamp> {
    tz.to_ambiguous_timestamp(local).compatible().ok()
}

/// The offset `rules` give at the clock reading `local`: that of the latest onset at or before
/// it. Before every onset, the first observance's offset before it.
pub(super) fn offset_at(rules: &ZoneRules, local: DateTime) -> Option<Offset> {
    let latest = rules
        .observances
        .iter()
        .flat_map(|o| onsets_near(o, local.year()).map(move |onset| (onset, o.offset_to)))
        .filter(|(onset, _)| *onset <= local)
        .max_by_key(|(onset, _)| *onset);
    match latest {
        Some((_, offset)) => Some(offset),
        None => rules
            .observances
            .iter()
            .min_by_key(|o| o.start)
            .map(|o| o.offset_from),
    }
}

/// The observance's onsets in `year` and the year before: enough to find the latest one before
/// any reading in `year`.
fn onsets_near(o: &Observance, year: i16) -> impl Iterator<Item = DateTime> + '_ {
    let ruled = o
        .rule
        .as_deref()
        .into_iter()
        .flat_map(move |rule| [year - 1, year].map(|y| yearly_onset(rule, o.start, y)))
        .flatten();
    std::iter::once(o.start)
        .chain(o.dates.iter().copied())
        .chain(ruled)
}

/// Where a `FREQ=YEARLY` onset rule puts the onset in `year`, as VTIMEZONEs write them:
/// `BYMONTH` with an ordinal `BYDAY` (`2SU`, `-1SU`), or a plain `BYDAY` narrowed by
/// `BYMONTHDAY` (the older "first Sunday on or after the 8th"). Other rules give nothing, and
/// the observance's own start and dates stand.
fn yearly_onset(rule: &str, start: DateTime, year: i16) -> Option<DateTime> {
    if year < start.year() {
        return None;
    }
    let parts = parts(rule);
    let get = |key: &str| {
        parts
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    };
    if !get("FREQ")?.eq_ignore_ascii_case("YEARLY") {
        return None;
    }
    let month = match get("BYMONTH") {
        Some(m) => m.split(',').next()?.trim().parse().ok()?,
        None => start.month(),
    };
    let day = match get("BYDAY") {
        None => Date::new(year, month, start.day()).ok()?,
        Some(byday) => {
            let byday = byday.split(',').next()?.trim();
            let split = byday.len().checked_sub(2)?;
            let (ordinal, code) = byday.split_at_checked(split)?;
            let weekday = weekday(code)?;
            match ordinal {
                "" | "+" => {
                    let days: Vec<i8> = get("BYMONTHDAY")?
                        .split(',')
                        .filter_map(|d| d.trim().parse().ok())
                        .collect();
                    days.into_iter()
                        .filter_map(|d| Date::new(year, month, d).ok())
                        .find(|d| d.weekday() == weekday)?
                }
                n => nth_weekday(year, month, weekday, n.parse().ok()?)?,
            }
        }
    };
    let onset = day.to_datetime(start.time());
    let until = get("UNTIL").and_then(|u| {
        super::read::moment_value(u, false, None).and_then(|m| match m {
            Moment::Utc(at) => Some(at.to_zoned(TimeZone::UTC).datetime()),
            Moment::Floating(local) => Some(local),
            Moment::Date(day) => Some(day.at(23, 59, 59, 0)),
            Moment::Zoned { .. } => None,
        })
    });
    (onset >= start && until.is_none_or(|until| onset <= until)).then_some(onset)
}

/// The `n`th `weekday` of a month, counting from the end when `n` is negative.
fn nth_weekday(year: i16, month: i8, weekday: Weekday, n: i8) -> Option<Date> {
    Date::new(year, month, 1)
        .ok()?
        .nth_weekday_of_month(n, weekday)
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pim::ical::ObservanceKind;

    fn at(s: &str) -> DateTime {
        DateTime::strptime("%Y%m%dT%H%M%S", s).unwrap()
    }

    fn offset(hours: i32) -> Offset {
        Offset::from_seconds(hours * 3600).unwrap()
    }

    /// US Pacific as Outlook writes it: onsets since 1601, by rule.
    fn pacific() -> ZoneRules {
        ZoneRules {
            tzid: "Custom Pacific".into(),
            observances: vec![
                Observance {
                    kind: ObservanceKind::Standard,
                    start: at("16010101T020000"),
                    offset_from: offset(-7),
                    offset_to: offset(-8),
                    rule: Some("FREQ=YEARLY;INTERVAL=1;BYDAY=1SU;BYMONTH=11".into()),
                    dates: vec![],
                },
                Observance {
                    kind: ObservanceKind::Daylight,
                    start: at("16010101T020000"),
                    offset_from: offset(-8),
                    offset_to: offset(-7),
                    rule: Some("FREQ=YEARLY;INTERVAL=1;BYDAY=2SU;BYMONTH=3".into()),
                    dates: vec![],
                },
            ],
            lines: vec![],
        }
    }

    #[test]
    fn vtimezone_rules_give_the_offset_in_force() {
        const CASES: &[(&str, i32)] = &[
            ("20260115T090000", -8),
            ("20260307T090000", -8),
            // 8 March 2026 is the second Sunday; the onset is 02:00.
            ("20260308T010000", -8),
            ("20260308T030000", -7),
            ("20260701T120000", -7),
            // 1 November 2026 is the first Sunday.
            ("20261101T030000", -8),
            ("20261231T235959", -8),
        ];
        let rules = pacific();
        for (local, hours) in CASES {
            assert_eq!(
                offset_at(&rules, at(local)),
                Some(offset(*hours)),
                "{local}"
            );
        }
    }

    #[test]
    fn the_last_weekday_of_a_month_counts_from_its_end() {
        /// Year, month, which Sunday, and the (month, day) it falls on.
        type Case = (i16, i8, i8, Option<(i8, i8)>);
        const CASES: &[Case] = &[
            (2026, 3, -1, Some((3, 29))),
            (2026, 10, -1, Some((10, 25))),
            (2026, 12, -1, Some((12, 27))),
            (2026, 3, -2, Some((3, 22))),
            (2026, 3, 2, Some((3, 8))),
            (2026, 2, 5, None),
            (2026, 3, 0, None),
        ];
        for (year, month, n, expected) in CASES {
            let found =
                nth_weekday(*year, *month, Weekday::Sunday, *n).map(|d| (d.month(), d.day()));
            assert_eq!(found, *expected, "{year}-{month} {n}");
        }
    }

    #[test]
    fn a_tzid_is_found_by_iana_name_windows_name_or_path_tail() {
        const CASES: &[(&str, Option<&str>)] = &[
            ("Europe/Berlin", Some("Europe/Berlin")),
            ("Taipei Standard Time", Some("Asia/Taipei")),
            ("taipei standard time", Some("Asia/Taipei")),
            ("W. Europe Standard Time", Some("Europe/Berlin")),
            ("India Standard Time", Some("Asia/Kolkata")),
            (
                "/example.org/20260101_1/America/New_York",
                Some("America/New_York"),
            ),
            ("Customized Time Zone", None),
            ("", None),
            ("Mars/Olympus_Mons", None),
        ];
        for (tzid, expected) in CASES {
            let found = resolve_iana(tzid).and_then(|tz| tz.iana_name().map(str::to_owned));
            assert_eq!(found.as_deref(), *expected, "{tzid:?}");
        }
    }

    #[test]
    fn an_older_spelling_is_found_without_the_systems_links() {
        let built_in = jiff::tz::TimeZoneDatabase::bundled();
        assert!(
            built_in.get("Asia/Calcutta").is_ok(),
            "the built-in copy keeps the links"
        );
        let tz = resolve_iana("Asia/Calcutta").expect("an older spelling still resolves");
        let instant = jiff::Timestamp::from_second(1_767_225_600).unwrap(); // 2026-01-01T00:00Z
        assert_eq!(tz.to_offset(instant).seconds(), 5 * 3600 + 1800);
    }

    #[test]
    fn every_windows_name_maps_to_a_zone_this_build_knows() {
        for (windows, iana) in windows_zones::WINDOWS_ZONES {
            assert!(TimeZone::get(iana).is_ok(), "{windows} -> {iana}");
        }
    }

    #[test]
    fn a_reading_in_a_spring_gap_moves_on_an_hour() {
        let tz = TimeZone::get("Europe/Berlin").unwrap();
        // 29 March 2026, 02:30 does not exist in Berlin; 03:30 CEST is 01:30 UTC.
        assert_eq!(
            from_local(&tz, at("20260329T023000")),
            Some(
                at("20260329T013000")
                    .to_zoned(TimeZone::UTC)
                    .unwrap()
                    .timestamp()
            )
        );
    }
}
