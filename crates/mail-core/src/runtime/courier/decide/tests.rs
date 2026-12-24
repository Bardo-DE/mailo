use super::*;
use mail_domain::SyncCursor;

fn at(secs: i64) -> Timestamp {
    Timestamp::from_second(1_700_000_000 + secs).unwrap()
}

fn imap(validity: u32, next: u32) -> SyncCursor {
    SyncCursor::Imap {
        uidvalidity: validity,
        uidnext: next,
        modseq: Some(7),
    }
}

fn uid(n: u32) -> RemoteRef {
    RemoteRef::Imap {
        mailbox: "INBOX".to_owned(),
        uidvalidity: 1,
        uid: n,
    }
}

const EVERY: Duration = Duration::from_secs(900);

fn state(held: Option<SyncCursor>, cursor: Option<SyncCursor>, swept: Option<i64>) -> MailboxState {
    MailboxState {
        held_through: held,
        cursor,
        expunges_swept: swept.map(at),
    }
}

#[test]
fn a_survey_resumes_only_from_a_state_that_means_something_in_the_mailbox() {
    let held = imap(1, 50);
    let cases: Vec<(&str, MailboxState, Option<SyncCursor>)> = vec![
        (
            "held through a state, recently listed whole",
            state(Some(held.clone()), Some(imap(1, 50)), Some(0)),
            Some(held.clone()),
        ),
        (
            "nothing held yet",
            state(None, Some(imap(1, 50)), Some(0)),
            None,
        ),
        (
            "not an IMAP state",
            state(Some(SyncCursor::Pop), None, Some(0)),
            None,
        ),
        (
            "a validity of zero is the server not saying",
            state(Some(imap(0, 50)), None, Some(0)),
            None,
        ),
        (
            "a next UID of zero is the server not saying",
            state(Some(imap(1, 0)), None, Some(0)),
            None,
        ),
        (
            "the server numbered the mailbox afresh since",
            state(Some(held.clone()), Some(imap(2, 9)), Some(0)),
            None,
        ),
        (
            "no cursor stored is not a reset",
            state(Some(held.clone()), None, Some(0)),
            Some(held.clone()),
        ),
        (
            "the whole listing for deletions is due",
            state(Some(held.clone()), Some(imap(1, 50)), Some(-900)),
            None,
        ),
        (
            "and was never made",
            state(Some(held.clone()), Some(imap(1, 50)), None),
            None,
        ),
        (
            "not yet due, a second short of the interval",
            state(Some(held.clone()), Some(imap(1, 50)), Some(-899)),
            Some(held),
        ),
    ];
    for (name, state, want) in cases {
        assert_eq!(resume_point(&state, EVERY, at(0)), want, "{name}");
    }
}

#[test]
fn nothing_is_new_only_when_a_resumed_survey_left_the_cursor_and_listed_what_is_held() {
    let (a, b) = (imap(1, 50), imap(1, 51));
    assert!(may_have_found_nothing(true, &a, Some(&a)));
    assert!(!may_have_found_nothing(true, &b, Some(&a)));
    assert!(!may_have_found_nothing(false, &a, Some(&a)));

    let held: HashSet<RemoteRef> = [uid(1), uid(2)].into();
    assert!(all_held(&[(uid(2), 5)], &held));
    assert!(all_held(&[], &held));
    assert!(!all_held(&[(uid(2), 5), (uid(3), 5)], &held));
}

#[test]
fn headers_are_wanted_newest_first_less_what_is_held_or_resting_the_smaller_band_ahead() {
    let kb = 1024;
    let listed = vec![
        (uid(6), u64::MAX),
        (uid(5), 10 * kb),
        (uid(4), 200 * kb),
        (uid(3), 10 * kb),
        (uid(2), 5 * kb * kb),
        (uid(1), 10 * kb),
    ];
    let held: HashSet<RemoteRef> = [uid(1)].into();
    let resting: HashSet<RemoteRef> = [uid(5)].into();
    let wanted = headers_wanted(listed, &held, &resting);
    assert_eq!(
        wanted.iter().map(|(r, _)| r.clone()).collect::<Vec<_>>(),
        [uid(3), uid(4), uid(6), uid(2)]
    );
}

#[test]
fn a_batch_is_one_band_in_order_and_no_more_than_is_left() {
    let wanted = vec![
        (uid(1), 10),
        (uid(2), 20),
        (uid(3), 500),
        (uid(4), 30),
        (uid(5), u64::MAX),
    ];
    assert_eq!(header_batch(&wanted, 100, 10), [uid(1), uid(2), uid(4)]);
    assert_eq!(header_batch(&wanted, 100, 2), [uid(1), uid(2)]);
    assert_eq!(header_batch(&wanted, 100, 0), Vec::<RemoteRef>::new());
    assert_eq!(header_batch(&wanted, u64::MAX, 10).len(), 5);
}

#[test]
fn everything_listed_is_held_through_where_the_cursor_stands_without_its_modseq() {
    let through = Some(SyncCursor::Imap {
        uidvalidity: 1,
        uidnext: 50,
        modseq: None,
    });
    assert_eq!(held_mark(&Some(imap(1, 50)), &None), through);
    assert_eq!(held_mark(&Some(imap(1, 50)), &Some(imap(1, 40))), through);
    // Remembered already, whatever the cursor's modseq has since become.
    assert_eq!(held_mark(&Some(imap(1, 50)), &through), None);
    assert_eq!(held_mark(&Some(SyncCursor::Pop), &None), None);
    assert_eq!(held_mark(&None, &None), None);
}

#[test]
fn a_task_that_has_never_run_is_due() {
    // So a fresh account sweeps once immediately rather than waiting out a full interval.
    assert!(due(None, Duration::from_secs(120), at(0)));
}

#[test]
fn a_task_is_due_exactly_on_its_interval_not_after() {
    let last = Some(at(0));
    assert!(!due(last, Duration::from_secs(120), at(119)));
    assert!(due(last, Duration::from_secs(120), at(120)));
    assert!(due(last, Duration::from_secs(120), at(121)));
}

#[test]
fn a_clock_that_went_backwards_does_not_make_everything_due() {
    // NTP corrections and suspend/resume both do this. Sweeping constantly because the clock
    // moved is worse than sweeping late.
    assert!(!due(Some(at(1000)), Duration::from_secs(120), at(0)));
}
