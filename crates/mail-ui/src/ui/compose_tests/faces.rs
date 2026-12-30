//! What the outbox pill says, for every state a send can be in.

use super::*;
use crate::compose::composer::desk::Outgoing;
use crate::compose::composer::page::When;
use crate::compose::composer::pill::{Face, Mood, Offer, Ring, face};

/// A name, the send, its stored state, how long after sending, and the face wanted.
type Case = (&'static str, When, SendState, i64, Option<Want>);
type Want = (&'static str, Ring, Mood, Offer);

fn outgoing(when: When, due: jiff::Timestamp) -> Outgoing {
    let page = page_of("hello");
    Outgoing {
        draft: page.draft,
        due,
        when,
        grace: jiff::SignedDuration::from_secs(5),
        page,
        refused: None,
    }
}

#[test]
fn the_pill_wears_the_face_of_the_send() {
    let due = at(0) + jiff::SignedDuration::from_secs(5);
    let failed = |retry: Retry| SendState::Failed {
        reason: "the server said no".to_owned(),
        retry,
    };
    let sent = SendState::Sent {
        at: at(0) + jiff::SignedDuration::from_secs(6),
        message: None,
    };
    let cases: Vec<Case> = vec![
        (
            "counting down",
            When::Now,
            SendState::Queued,
            0,
            Some(("Sending in 5 s", Ring::Countdown, Mood::Calm, Offer::Undo)),
        ),
        (
            "one second later",
            When::Now,
            SendState::Queued,
            1100,
            Some(("Sending in 4 s", Ring::Countdown, Mood::Calm, Offer::Undo)),
        ),
        (
            "past the grace, still queued",
            When::Now,
            SendState::Queued,
            6000,
            Some(("Waiting in the outbox", Ring::Spin, Mood::Calm, Offer::Undo)),
        ),
        (
            "on the wire",
            When::Now,
            SendState::Sending,
            6000,
            Some(("Sending…", Ring::Spin, Mood::Calm, Offer::Nothing)),
        ),
        (
            "sent",
            When::Now,
            sent.clone(),
            6500,
            Some(("Sent", Ring::Full, Mood::Calm, Offer::Nothing)),
        ),
        ("sent a while ago", When::Now, sent, 60_000, None),
        (
            "retry after",
            When::Now,
            failed(Retry::After(std::time::Duration::from_secs(60))),
            7000,
            Some((
                "Not sent yet · will try again: the server said no",
                Ring::Still,
                Mood::Nudge,
                Offer::Cancel,
            )),
        ),
        (
            "needs reauth",
            When::Now,
            failed(Retry::NeedsReauth),
            7000,
            Some((
                "Not sent · the sending server refused the sign-in: the server said no",
                Ring::Still,
                Mood::Shake,
                Offer::Cancel,
            )),
        ),
        (
            "fatal",
            When::Now,
            failed(Retry::Fatal),
            7000,
            Some((
                "Not sent: the server said no",
                Ring::Still,
                Mood::Fatal,
                Offer::Nothing,
            )),
        ),
        ("undone", When::Now, SendState::Editing, 1000, None),
    ];
    for (name, when, state, after_ms, want) in cases {
        let now = at(0) + jiff::SignedDuration::from_millis(after_ms);
        let got = face(
            &outgoing(when, due),
            Some(&state),
            now,
            &jiff::tz::TimeZone::UTC,
            mail_logic::when::HourCycle::H23,
        );
        let want = want.map(|(text, ring, mood, offer)| Face {
            text: text.to_owned(),
            ring,
            mood,
            offer,
        });
        assert_eq!(got, want, "{name}");
    }
}

#[test]
fn a_scheduled_send_reads_scheduled_for_with_cancel() {
    // 2026-09-23 is a Wednesday. The wording is the snooze menu's, in a sentence.
    let cases: &[(When, &str)] = &[
        (When::Tomorrow, "Scheduled for tomorrow 08:00"),
        (When::Monday, "Scheduled for Mon 09:00"),
        (When::At(at(7 * 60)), "Scheduled for today 17:00"),
        (When::At(at(60 * 24 * 20)), "Scheduled for Tue 13 Oct 10:00"),
    ];
    for (when, want) in cases {
        let due = when
            .due(at(0), &jiff::tz::TimeZone::UTC)
            .unwrap_or_else(|| panic!("{when:?} is a time"));
        let got = face(
            &outgoing(*when, due),
            Some(&SendState::Scheduled { at: due }),
            at(0),
            &jiff::tz::TimeZone::UTC,
            mail_logic::when::HourCycle::H23,
        )
        .unwrap_or_else(|| panic!("no pill for {when:?}"));
        assert_eq!(got.text, *want, "{when:?}");
        assert_eq!(
            (got.ring, got.offer),
            (Ring::Full, Offer::Cancel),
            "{when:?}"
        );
    }
}
