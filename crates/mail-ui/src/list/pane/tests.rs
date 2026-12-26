//! What a row is as tall as and what the search shown says, without a window.

use super::{Said, pitch, searched};
use mail_domain::{SortDir, ThreadSummary};
use mail_logic::history::Opened;
use mail_ui_model::settings::GroupByDate;
/// A row is as tall as what it draws: one of two lines is shorter than one of three, and a
/// heading is shorter still. Which a row draws is `row::listed`'s.
#[test]
fn a_row_is_as_tall_as_the_lines_it_draws() {
    use mail_ui_kit::widgets::thread_height::ThreadLines;
    let three = pitch(Some(ThreadLines::Three));
    let two = pitch(Some(ThreadLines::Two));
    let heading = pitch(None);
    assert!(three > two && two > heading, "{three} {two} {heading}");
}

/// What the end of the search shown in the header says: where the search looked, or why it
/// could not be run.
#[test]
fn the_search_shown_says_where_it_looked() {
    use mail_ui_kit::list_search::Scope;
    let broken = regex::Regex::new(&String::from("("))
        .expect_err("an unclosed group")
        .to_string();
    let ada = ["ada@example.test".to_owned()];
    let both = ["ada@example.test".to_owned(), "me@example.test".to_owned()];
    let said = |text: &str, bad: bool| Said {
        text: text.to_owned(),
        bad,
    };
    // A case's name, the list's answer, the accounts looked at, how many there are, and what is said.
    type Case<'a> = (&'a str, Scope, &'a [String], usize, Said);
    let cases: &[Case] = &[
        (
            "the only account",
            Scope::Searched,
            &ada,
            1,
            said("in all mail", false),
        ),
        (
            "one of two, its tile pressed",
            Scope::Searched,
            &ada,
            2,
            said("in ada@example.test", false),
        ),
        (
            "every account",
            Scope::Searched,
            &both,
            2,
            said("in all mail", false),
        ),
        (
            "not answered yet",
            Scope::Place,
            &both,
            2,
            said("in all mail", false),
        ),
        (
            "a bare pattern",
            Scope::OverPage,
            &both,
            2,
            said("on this page of Inbox", false),
        ),
        (
            "a broken pattern",
            Scope::Invalid(broken),
            &both,
            2,
            said("unclosed group", true),
        ),
    ];
    for (name, scope, looked, all, want) in cases {
        assert_eq!(searched(scope, "Inbox", looked, *all), *want, "{name}");
    }
}

/// A row's element is made when it is mounted: drawing a window of a long list makes that many,
/// and a new page of rows listed under the same keys makes none of its own.
#[test]
fn a_page_costs_the_rows_it_shows() {
    use super::{Held, Slot};
    use crate::list::row::listed::Listed;
    use dioxus::prelude::*;
    use std::cell::Cell;

    let listed = |n: usize| {
        let mut held = Held::default();
        for at in 0..n {
            held.rows.insert(
                Slot::Draft(format!("{at}")),
                (Listed::Thread(mail_domain::testing::summary()), false),
            );
        }
        held
    };
    let made = Cell::new(0usize);
    let window: Vec<Slot> = (0..30).map(|at| Slot::Draft(format!("{at}"))).collect();
    for n in [1_000, 1_100] {
        made.set(0);
        let held = listed(n);
        for slot in &window {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "drawing is counted through the closure; its output is not looked at"
            )]
            let _ = held.draw(slot, |_, _| {
                made.set(made.get() + 1);
                rsx! {}
            });
        }
        assert_eq!(made.get(), 30, "{n} rows listed");
    }
}

/// History's rows are banded and timed by when each was opened, not by when its mail arrived,
/// with days counted in the reader's zone: two opens ten minutes apart either side of local
/// midnight are two days.
#[test]
fn history_bands_and_times_rows_by_when_they_were_opened() {
    use super::rows_of;
    use crate::list::page::group_page;
    use crate::list::row::listed::Listed;
    use mail_ui_model::copy::headers;
    let zone =
        jiff::tz::TimeZone::fixed(jiff::tz::Offset::from_seconds(8 * 3600).expect("an offset"));
    let at = |day: i8, hour: i8, minute: i8| {
        jiff::civil::date(2026, 9, day)
            .at(hour, minute, 0, 0)
            .to_zoned(zone.clone())
            .expect("a time")
            .timestamp()
    };
    // All three opens are on 22 September by UTC.
    let (now, after, before) = (at(23, 0, 30), at(23, 0, 5), at(22, 23, 55));
    let summary = |subject: &str| ThreadSummary {
        subject: subject.to_owned(),
        last_date: at(1, 9, 0),
        ..mail_domain::testing::summary()
    };
    let threads = vec![summary("after"), summary("before")];
    let opened = [
        Opened {
            thread: threads[0].id,
            at: after,
        },
        Opened {
            thread: threads[1].id,
            at: before,
        },
    ];
    let bands = group_page(
        rows_of(threads.clone(), &[], &opened),
        GroupByDate::On,
        SortDir::Desc,
        now,
        &zone,
    );
    let said: Vec<(Option<&str>, Vec<&str>)> = bands
        .iter()
        .map(|band| {
            let subjects = band.threads.iter().map(|row| row.summary.subject.as_str());
            (band.title.as_deref(), subjects.collect())
        })
        .collect();
    assert_eq!(
        said,
        [
            (Some(headers::TODAY), vec!["after"]),
            (Some(headers::YESTERDAY), vec!["before"]),
        ]
    );
    let time = |listed: Listed| {
        listed
            .row(
                None,
                None,
                false,
                now,
                &zone,
                mail_logic::when::HourCycle::H12,
            )
            .time
    };
    assert_eq!(time(Listed::Opened(threads[0].clone(), after)), "12:05 AM");
    assert_eq!(time(Listed::Opened(threads[1].clone(), before)), "Tue");
}
