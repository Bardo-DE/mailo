//! What a row says, its menu and what a click on it opens, for each kind of row.

use super::listed::{Drafted, DuePlace, Listed, Opens};
use mail_core::client::compose::Kept;
use mail_core::client::query::{Held, HeldSend};
use mail_domain::*;
use mail_ui_kit::comes_back::Due;
use mail_ui_kit::list_search::RowHit;
use mail_ui_kit::row_menu::{self as menu, Pick};
use mail_ui_kit::widgets::thread_height::ThreadLines;
use mail_ui_model::copy;
use mail_ui_model::selection::Click;
use ui_components::components::menus::item::item::MenuItem;
use ui_components::prelude::*;

fn now() -> jiff::Timestamp {
    jiff::civil::date(2026, 10, 19)
        .at(12, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp()
}

fn summary(snippet: &str, read: ReadState) -> ThreadSummary {
    ThreadSummary {
        subject: "Offsite plans".into(),
        snippet: snippet.into(),
        from: Some(Address {
            name: Some("Ada Lovelace".into()),
            email: "ada@example.test".parse().unwrap(),
        }),
        last_date: now(),
        read,
        ..mail_domain::testing::summary()
    }
}

fn draft(subject: &str, to: &[&str], state: SendState) -> Draft {
    let identity = mail_domain::testing::identity();
    Draft {
        subject: subject.into(),
        to: to
            .iter()
            .map(|email| Address {
                name: None,
                email: (*email).parse().unwrap(),
            })
            .collect(),
        state,
        ..Draft::blank(&identity, now())
    }
}

fn picks(items: &[MenuItem<Pick>]) -> Vec<Pick> {
    items
        .iter()
        .filter_map(|item| match item {
            MenuItem::Item { value, .. } => Some(*value),
            _ => None,
        })
        .collect()
}

/// The lines a row draws: a snippet's line only when snippets are shown and there is one to
/// show; a draft's state on its third line; a held message's time where the time is, and no
/// third line.
#[test]
fn each_row_draws_the_lines_it_has() {
    let at = jiff::civil::date(2026, 10, 20)
        .at(9, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp();
    let cases: &[(Listed, bool, ThreadLines, &str)] = &[
        (
            Listed::Thread(summary("Three blockers left", ReadState::Read)),
            true,
            ThreadLines::Three,
            "Ada Lovelace",
        ),
        (
            Listed::Thread(summary("", ReadState::Read)),
            true,
            ThreadLines::Two,
            "Ada Lovelace",
        ),
        (
            Listed::Thread(summary("Three blockers left", ReadState::Read)),
            false,
            ThreadLines::Two,
            "Ada Lovelace",
        ),
        (
            Listed::Draft(draft("Notes", &["bea@example.test"], SendState::Editing)),
            true,
            ThreadLines::Three,
            "bea@example.test",
        ),
        (
            Listed::Draft(draft("Notes", &[], SendState::Editing)),
            false,
            ThreadLines::Two,
            copy::empty::NO_RECIPIENT,
        ),
        (
            Listed::Draft(draft(
                "Notes",
                &["bea@example.test"],
                SendState::Scheduled { at },
            )),
            true,
            ThreadLines::Two,
            "bea@example.test",
        ),
    ];
    for (listed, snippets, lines, name) in cases {
        let row = listed.row(
            None,
            None,
            *snippets,
            now(),
            &jiff::tz::TimeZone::UTC,
            mail_logic::when::HourCycle::H23,
        );
        assert_eq!(
            (row.lines, row.name.as_str()),
            (*lines, *name),
            "{listed:?}"
        );
        assert_eq!(
            row.snippet.is_some(),
            *lines == ThreadLines::Three,
            "{listed:?}"
        );
    }
    let held = Listed::Draft(draft("", &[], SendState::Scheduled { at }));
    let row = held.row(
        None,
        None,
        true,
        now(),
        &jiff::tz::TimeZone::UTC,
        mail_logic::when::HourCycle::H23,
    );
    assert_eq!(
        row.time,
        mail_ui_kit::menus::when_words(
            at,
            now(),
            &jiff::tz::TimeZone::UTC,
            mail_logic::when::HourCycle::H23
        )
    );
    assert_eq!(
        row.label,
        copy::aria::row(
            &row.name,
            false,
            false,
            mail_domain::ReplyMarks::empty(),
            (mail_domain::Mute::Unmuted, &mail_domain::Attachments::None),
            copy::empty::NO_SUBJECT,
            &row.time
        )
    );
    assert_eq!(held.held(), Some(at));
}

/// An unread conversation is drawn strong, a read one and a draft plain; a search marks both
/// lines.
#[test]
fn a_row_is_drawn_from_its_state_and_its_search() {
    let unread = Listed::Thread(summary("Three blockers left", ReadState::Unread));
    assert!(
        unread
            .row(
                None,
                None,
                true,
                now(),
                &jiff::tz::TimeZone::UTC,
                mail_logic::when::HourCycle::H23
            )
            .emphasis
    );
    let read = Listed::Thread(summary("Three blockers left", ReadState::Read));
    assert!(
        !read
            .row(
                None,
                None,
                true,
                now(),
                &jiff::tz::TimeZone::UTC,
                mail_logic::when::HourCycle::H23
            )
            .emphasis
    );
    let drafted = Listed::Draft(draft("Notes", &[], SendState::Editing));
    assert!(
        !drafted
            .row(
                None,
                None,
                true,
                now(),
                &jiff::tz::TimeZone::UTC,
                mail_logic::when::HourCycle::H23
            )
            .emphasis
    );

    let hit = RowHit {
        subject: std::iter::once(0..7).collect(),
        snippet: "blockers left".into(),
        snippet_marks: std::iter::once(0..8).collect(),
    };
    let row = read.row(
        Some(&hit),
        None,
        true,
        now(),
        &jiff::tz::TimeZone::UTC,
        mail_logic::when::HourCycle::H23,
    );
    assert!(
        matches!(row.subject, TextLine::Runs(_)),
        "{:?}",
        row.subject
    );
    assert!(
        matches!(row.snippet, Some(TextLine::Runs(_))),
        "{:?}",
        row.snippet
    );
}

/// A conversation's menu is its actions; a draft's is Delete Draft; a held message's is Cancel
/// Sending alone.
#[test]
fn each_row_has_its_own_menu() {
    let thread = summary("", ReadState::Read);
    let listed = Listed::Thread(thread.clone());
    assert_eq!(
        listed.menu(now(), None),
        menu::rows(&menu::groups(&thread), &thread, now())
    );
    let editing = Listed::Draft(draft("Notes", &[], SendState::Editing));
    assert_eq!(picks(&editing.menu(now(), None)), [Pick::DeleteDraft]);
    let held = Listed::Draft(draft("Notes", &[], SendState::Scheduled { at: now() }));
    assert_eq!(picks(&held.menu(now(), None)), [Pick::CancelSending]);
}

/// A click opens the row: a conversation as the click asks, a draft whatever is held with it.
#[test]
fn a_click_opens_the_row() {
    let thread = summary("", ReadState::Read);
    let listed = Listed::Thread(thread.clone());
    for click in [Click::Plain, Click::Toggle, Click::Range] {
        assert_eq!(listed.open(click), Opens::Thread(thread.id, click));
    }
    let message = MessageId::generate();
    let listed = Listed::Message(thread.clone(), message);
    assert_eq!(
        listed.open(Click::Plain),
        Opens::Message(thread.id, message)
    );
    assert_eq!(
        listed.open(Click::Toggle),
        Opens::Thread(thread.id, Click::Toggle)
    );
    assert_eq!(listed.open(Click::Range), Opens::Range(message));
    let drafted = draft("Notes", &[], SendState::Scheduled { at: now() });
    let id = drafted.id;
    let listed = Listed::Draft(drafted);
    for click in [Click::Plain, Click::Toggle, Click::Range] {
        assert_eq!(listed.open(click), Opens::Draft(id));
    }
}

/// A row's height is known without working the row out: it is the lines the working out draws.
#[test]
fn a_rows_lines_are_known_before_it_is_drawn() {
    let held = SendState::Scheduled { at: now() };
    let rows = [
        Listed::Thread(summary("", ReadState::Read)),
        Listed::Thread(summary("Lunch at noon", ReadState::Unread)),
        Listed::Draft(draft("Plans", &["ada@example.test"], SendState::Editing)),
        Listed::Draft(draft("Plans", &["ada@example.test"], held)),
    ];
    for row in &rows {
        for snippets in [true, false] {
            let model = row.row(
                None,
                None,
                snippets,
                now(),
                &jiff::tz::TimeZone::UTC,
                mail_logic::when::HourCycle::default(),
            );
            assert_eq!(model.lines, row.lines(snippets), "{row:?} {snippets}");
        }
    }
}

/// A row's time is when it comes back in Snoozed, for a snooze still ahead, and in Waiting, for a
/// reminder still waiting; everywhere else it is the newest message's.
#[test]
fn a_rows_time_is_when_it_comes_back_only_in_snoozed_and_waiting() {
    let zone = jiff::tz::TimeZone::UTC;
    let clock = mail_logic::when::HourCycle::H23;
    let day = jiff::SignedDuration::from_hours(24);
    let (ahead, passed) = (now() + day, now() - day);
    let snoozed = |at| ThreadSummary {
        snooze: Snooze::Until(at),
        ..summary("", ReadState::Read)
    };
    let reminding = |follow_up| ThreadSummary {
        follow_up,
        ..summary("", ReadState::Read)
    };
    let waiting = FollowUp::Until {
        at: ahead,
        set: passed,
    };
    let returned = FollowUp::Returned {
        at: passed,
        set: passed,
    };
    let cases = [
        (
            Some(DuePlace::Snoozed),
            snoozed(ahead),
            Some(Due::Snoozed(ahead)),
        ),
        (Some(DuePlace::Snoozed), snoozed(passed), None),
        (Some(DuePlace::Snoozed), reminding(waiting), None),
        (
            Some(DuePlace::Waiting),
            reminding(waiting),
            Some(Due::Reminder(ahead)),
        ),
        (Some(DuePlace::Waiting), reminding(returned), None),
        (Some(DuePlace::Waiting), snoozed(ahead), None),
        (None, snoozed(ahead), None),
        (None, reminding(waiting), None),
    ];
    for (place, summary, due) in cases {
        let row = Listed::Thread(summary.clone()).row(None, place, false, now(), &zone, clock);
        assert_eq!(
            row.due.as_ref().map(|(due, _)| *due),
            due,
            "{place:?} {summary:?}"
        );
        let time = match due {
            Some(due) => mail_ui_kit::menus::when_words(due.at(), now(), &zone, clock),
            None => mail_logic::when::listed(summary.last_date, now(), &zone, clock),
        };
        assert_eq!(row.time, time, "{place:?} {summary:?}");
        let name = due.map(|due| {
            due.name(&mail_ui_kit::menus::when_in_sentence(
                due.at(),
                now(),
                &zone,
                clock,
            ))
        });
        assert_eq!(row.due.map(|(_, name)| name), name);
    }
}

/// A conversation back from its snooze says so in any list, its time still its newest message's.
#[test]
fn a_row_back_from_its_snooze_says_since_when_and_keeps_its_time() {
    let zone = jiff::tz::TimeZone::UTC;
    let clock = mail_logic::when::HourCycle::H23;
    let hour = jiff::SignedDuration::from_hours(1);
    let snoozed = |at| ThreadSummary {
        snooze: Snooze::Until(at),
        ..summary("", ReadState::Read)
    };
    for (summary, want) in [
        (snoozed(now() - hour), Some("Back from snooze, 11:00")),
        (snoozed(now() + hour), None),
        (summary("", ReadState::Read), None),
    ] {
        let row = Listed::Thread(summary.clone()).row(None, None, false, now(), &zone, clock);
        assert_eq!(row.back.as_deref(), want, "{summary:?}");
        let time = mail_logic::when::listed(summary.last_date, now(), &zone, clock);
        assert_eq!(row.time, time, "{summary:?}");
    }
}

/// A draft's row says by its mark how it stands in its sending, whatever its words show; a
/// failure that needs the person wins over being only on this computer.
#[test]
fn a_drafts_mark_says_how_it_stands_in_its_sending() {
    let failed = |retry| SendState::Failed {
        reason: "refused".to_owned(),
        retry,
    };
    let here = Some(Kept::Here);
    let cases = [
        (SendState::Editing, None, Drafted::Nothing),
        (SendState::Editing, here, Drafted::OnlyHere),
        (SendState::Queued, here, Drafted::Leaving),
        (SendState::Sending, None, Drafted::Leaving),
        (failed(Retry::Now), None, Drafted::Leaving),
        (
            failed(Retry::Fatal),
            here,
            Drafted::NotSent("Not sent: refused".to_owned()),
        ),
        (
            failed(Retry::NeedsReauth),
            None,
            Drafted::NotSent(
                "Not sent · the sending server refused the sign-in: refused".to_owned(),
            ),
        ),
        (SendState::Scheduled { at: now() }, None, Drafted::Nothing),
    ];
    for (state, kept, want) in cases {
        assert_eq!(Drafted::of_draft(&state, kept), want, "{state:?} {kept:?}");
    }
}

/// What the outbox says of a send that has not gone is over the draft's state: a failure still
/// tried says so with its reason, and one that needs the person is never talked down to it.
#[test]
fn a_send_that_keeps_failing_is_marked_and_one_that_needs_the_person_stays_so() {
    let held = |failed: Retry| HeldSend {
        id: OutboxId::from_i64(1),
        account: mail_domain::id::account_id_from_uuid(uuid::Uuid::from_u128(1)),
        what: Held::Draft {
            draft: DraftId::generate(),
            thread: None,
            failed: Some(failed),
        },
        why: Some("connection refused".to_owned()),
    };
    let retrying = Drafted::Retrying("Not sent yet: connection refused".to_owned());
    let needs = Drafted::NotSent(
        "Not sent · the sending server refused the sign-in: connection refused".to_owned(),
    );
    let later = Retry::After(std::time::Duration::from_secs(60));
    for under in [Drafted::Leaving, Drafted::ReplyLeaving, Drafted::ReplyWaits] {
        assert_eq!(under.clone().over(None), under);
        assert_eq!(under.over(Some(&held(later.clone()))), retrying);
    }
    assert_eq!(
        Drafted::Leaving.over(Some(&held(Retry::NeedsReauth))),
        needs
    );
    assert_eq!(needs.clone().over(Some(&held(later))), needs);
}
