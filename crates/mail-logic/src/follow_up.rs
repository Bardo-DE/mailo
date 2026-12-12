//! What a reminder to follow up means, apart from the store that keeps it: the times it offers, when
//! a typed one comes due, which conversations a list narrowed to a scope holds, and how a returned
//! reminder reads. Sweeping the reminders is `mail_core::follow_up`.

use crate::own::Own;
use crate::snooze::TimeError;
use jiff::{Span, Timestamp};
use mail_domain::{Filter, FollowUp, MatchCtx, Message, Op, ThreadId, ThreadSummary};

/// The times a reminder offers by name, as `(key, what it says)`. A typed time is the rest.
pub const CHOICES: [(&str, &str); 3] = [
    ("tomorrow", "Tomorrow morning"),
    ("three-days", "In 3 days"),
    ("next-week", "Next week"),
];

/// The instant a reminder chosen as `choice` comes due, counted from `from` in `zone`: one of
/// [`CHOICES`]' keys, or a time typed the way snooze reads one (`fri 17:00`, `+2h`,
/// `2026-10-02`). A time that is not after `from` is refused, in words (its hour as `clock`
/// writes it): a reminder for a moment already gone would come back before anyone could answer.
pub fn due(
    choice: &str,
    from: Timestamp,
    zone: &jiff::tz::TimeZone,
    clock: crate::when::HourCycle,
) -> Result<Timestamp, TimeError> {
    let phrase = match choice {
        "tomorrow" => "tomorrow".to_owned(),
        // Three mornings on: the day someone can be expected to have answered by.
        "three-days" => {
            let day = from
                .to_zoned(zone.clone())
                .date()
                .checked_add(Span::new().days(3))
                .map_err(|_| TimeError::NoSuchInstant {
                    text: choice.to_owned(),
                })?;
            day.strftime("%Y-%m-%d").to_string()
        }
        "next-week" => "monday".to_owned(),
        typed => typed.trim().to_owned(),
    };
    if phrase.is_empty() {
        return Err(TimeError::Blank);
    }
    let at = crate::snooze::snooze_until(&phrase, from, zone)?;
    if at <= from {
        return Err(TimeError::Passed {
            stamp: crate::when::stamp(at, zone, crate::when::Stamp::Full, clock),
        });
    }
    Ok(at)
}

/// Whether a conversation belongs where the list is narrowed to.
pub fn in_scope(summary: &ThreadSummary, scope: Option<&Filter>, now: Timestamp) -> bool {
    scope.is_none_or(|filter| {
        filter.fit(&MatchCtx {
            summary,
            corpus: None,
            folders: &[],
            sizes: &[],
            cc: &[],
            vips: &[],
            now,
        })
    })
}

/// `top` above `rows`, each conversation once.
pub fn on_top(top: Vec<ThreadSummary>, rows: Vec<ThreadSummary>) -> Vec<ThreadSummary> {
    let ids: Vec<ThreadId> = top.iter().map(|summary| summary.id).collect();
    top.into_iter()
        .chain(
            rows.into_iter()
                .filter(|summary| !ids.contains(&summary.id)),
        )
        .collect()
}

/// Conversations with a reminder, soonest due first, ties by thread id. A summary with no
/// reminder is dropped: it is waiting on nothing.
pub fn in_due_order(summaries: impl IntoIterator<Item = ThreadSummary>) -> Vec<ThreadSummary> {
    let mut out: Vec<ThreadSummary> = summaries
        .into_iter()
        .filter(|summary| summary.follow_up != FollowUp::Inactive)
        .collect();
    out.sort_by_key(|summary| {
        let due = match summary.follow_up {
            FollowUp::Until { at, .. } | FollowUp::Returned { at, .. } => Some(at),
            FollowUp::Inactive => None,
        };
        (due, summary.id)
    });
    out
}

/// What a row says about its reminder, when it says anything: the one words a returned
/// conversation shows, beside nothing for a reminder still waiting.
pub fn returned_words(follow_up: &FollowUp) -> Option<&'static str> {
    match follow_up {
        FollowUp::Returned { .. } => Some("No reply yet"),
        FollowUp::Until { .. } | FollowUp::Inactive => None,
    }
}

/// The op a menu applies to set a reminder at `at`, asked for at `set`.
pub fn remind(at: Timestamp, set: Timestamp) -> Op {
    Op::SetFollowUp(FollowUp::Until { at, set })
}

/// Whether anyone other than the user has written in `messages` since `set`.
pub fn replied(messages: &[Message], own: &Own, set: Timestamp) -> bool {
    messages
        .iter()
        // A message with no sender is not the user's own.
        .any(|message| {
            message.date > set
                && !message
                    .from
                    .as_ref()
                    .is_some_and(|from| own.includes(&from.email))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::SignedDuration;

    /// Noon on a Monday, 2026-09-28, and whole days from it.
    fn day(n: i64) -> Timestamp {
        jiff::civil::date(2026, 9, 28)
            .at(12, 0, 0, 0)
            .to_zoned(jiff::tz::TimeZone::UTC)
            .unwrap()
            .timestamp()
            + SignedDuration::from_hours(24 * n)
    }

    #[test]
    fn the_named_times_and_a_typed_one_resolve_from_when_it_leaves() {
        // Monday noon in UTC.
        let from = day(0);
        let cases: [(&str, Result<Timestamp, ()>); 7] = [
            (
                "tomorrow",
                Ok(jiff::civil::date(2026, 9, 29)
                    .at(9, 0, 0, 0)
                    .to_zoned(jiff::tz::TimeZone::UTC)
                    .unwrap()
                    .timestamp()),
            ),
            (
                "three-days",
                Ok(jiff::civil::date(2026, 10, 1)
                    .at(9, 0, 0, 0)
                    .to_zoned(jiff::tz::TimeZone::UTC)
                    .unwrap()
                    .timestamp()),
            ),
            (
                "next-week",
                Ok(jiff::civil::date(2026, 10, 5)
                    .at(9, 0, 0, 0)
                    .to_zoned(jiff::tz::TimeZone::UTC)
                    .unwrap()
                    .timestamp()),
            ),
            ("+2h", Ok(from + SignedDuration::from_hours(2))),
            (
                "2026-10-02 17:30",
                Ok(jiff::civil::date(2026, 10, 2)
                    .at(17, 30, 0, 0)
                    .to_zoned(jiff::tz::TimeZone::UTC)
                    .unwrap()
                    .timestamp()),
            ),
            // Gone already, and not a time at all.
            ("2026-09-01", Err(())),
            ("", Err(())),
        ];
        for (choice, want) in cases {
            let got = due(
                choice,
                from,
                &jiff::tz::TimeZone::UTC,
                crate::when::HourCycle::H23,
            );
            match want {
                Ok(at) => assert_eq!(got, Ok(at), "{choice:?}"),
                Err(()) => assert!(got.is_err(), "{choice:?} should be refused: {got:?}"),
            }
        }
    }

    #[test]
    fn a_reply_is_someone_else_writing_after_the_reminder_was_set() {
        use mail_domain::MailboxRole;
        use mail_domain::testing::message as made;
        let thread = |n: u128| mail_domain::ThreadId::from_uuid(uuid::Uuid::from_u128(0x7000 + n));
        const ME: &str = "me@example.test";
        let message = |n: u128, t, from: &str, date, mailbox| Message {
            thread: t,
            date,
            mailbox,
            ..made(n, from, "s", "t")
        };
        let own = Own::new([ME.parse().unwrap(), "alias@example.test".parse().unwrap()]);
        let set = day(0);
        let t = thread(1);
        let mine = message(1, t, ME, day(-1), MailboxRole::Sent);
        // (name, the conversation's messages, replied)
        let cases: [(&str, Vec<Message>, bool); 5] = [
            ("only what I sent", vec![mine.clone()], false),
            (
                "their earlier mail, which I was answering",
                vec![
                    message(2, t, "ada@example.test", day(-2), MailboxRole::Inbox),
                    mine.clone(),
                ],
                false,
            ),
            (
                "my own later note, from another of my addresses",
                vec![
                    mine.clone(),
                    message(3, t, "ALIAS@example.test", day(1), MailboxRole::Sent),
                ],
                false,
            ),
            (
                "their answer after",
                vec![
                    mine.clone(),
                    message(4, t, "ada@example.test", day(1), MailboxRole::Inbox),
                ],
                true,
            ),
            (
                "an answer a rule filed away still counts",
                vec![
                    mine,
                    message(5, t, "grace@example.test", day(2), MailboxRole::Archive),
                ],
                true,
            ),
        ];
        for (name, messages, want) in cases {
            assert_eq!(replied(&messages, &own, set), want, "{name}");
        }
    }

    #[test]
    fn the_waiting_list_is_soonest_due_first_ties_by_thread_and_drops_the_unreminded() {
        let waiting = |n: u128, follow_up| ThreadSummary {
            id: mail_domain::ThreadId::from_uuid(uuid::Uuid::from_u128(n)),
            follow_up,
            ..mail_domain::testing::summary()
        };
        let until = |d| FollowUp::Until {
            at: day(d),
            set: day(-1),
        };
        let listed = in_due_order([
            waiting(4, until(3)),
            waiting(3, FollowUp::Inactive),
            waiting(2, until(1)),
            waiting(
                1,
                FollowUp::Returned {
                    at: day(3),
                    set: day(-1),
                },
            ),
        ]);
        let ids: Vec<u128> = listed.iter().map(|s| s.id.as_uuid().as_u128()).collect();
        assert_eq!(ids, [2, 1, 4]);
    }
}
