//! Send later in the window: the Sends choice as the outbox reads it, a scheduled send on the
//! pill and in the Scheduled place, and Cancel, against a real store.

use super::*;
use crate::compose::composer::later::{choose_time, leaves, pick_time, scheduled};
use crate::compose::composer::page::{Float, Phase, When};
use crate::compose::composer::props::pick_sends;
use crate::ui::fixtures::{click, pick_named, right_click, seeded, settle};
use mail_logic::compose::Leaves;
use mail_logic::editor::to_html;
use mail_ui_kit::space::Scope;

/// 2026-09-23 10:00 UTC, a Wednesday, read in UTC.
fn wednesday(hour: u32, minute: u32) -> jiff::Timestamp {
    jiff::civil::date(2026, 9, 23)
        .at(
            i8::try_from(hour).unwrap(),
            i8::try_from(minute).unwrap(),
            0,
            0,
        )
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap_or_else(|why| panic!("a real instant: {why}"))
        .timestamp()
}

fn day(date: u32, hour: u32, minute: u32) -> jiff::Timestamp {
    jiff::civil::date(2026, 9, i8::try_from(date).unwrap())
        .at(
            i8::try_from(hour).unwrap(),
            i8::try_from(minute).unwrap(),
            0,
            0,
        )
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap_or_else(|why| panic!("a real instant: {why}"))
        .timestamp()
}

#[test]
fn the_sends_choice_is_when_the_outbox_lets_it_leave() {
    let now = wednesday(10, 0);
    let cases: &[(&str, When, Result<Leaves, &str>)] = &[
        ("right away", When::Now, Ok(Leaves::Now)),
        ("tomorrow", When::Tomorrow, Ok(Leaves::At(day(24, 8, 0)))),
        ("monday", When::Monday, Ok(Leaves::At(day(28, 9, 0)))),
        (
            "a typed time",
            When::At(day(25, 17, 0)),
            Ok(Leaves::At(day(25, 17, 0))),
        ),
        (
            "a typed time now gone",
            When::At(day(23, 9, 0)),
            Err("Today 09:00 has passed"),
        ),
        (
            "this very minute",
            When::At(now),
            Err("Today 10:00 has passed"),
        ),
    ];
    for (name, when, want) in cases {
        let got = leaves(
            *when,
            now,
            &jiff::tz::TimeZone::UTC,
            mail_logic::when::HourCycle::H23,
        );
        match (want, &got) {
            (Ok(want), Ok(got)) => assert_eq!(got, want, "{name}"),
            (Err(words), Err(said)) => assert!(said.starts_with(words), "{name}: {said}"),
            _ => panic!("{name}: wanted {want:?}, got {got:?}"),
        }
    }
}

#[test]
fn a_typed_phrase_is_read_the_way_snooze_reads_it_and_a_past_one_is_refused() {
    let now = wednesday(10, 0);
    // The phrases themselves are core's `snooze` tests; here is what the field adds to them.
    let cases: &[(&str, Result<jiff::Timestamp, &str>)] = &[
        ("tomorrow 9", Ok(day(24, 9, 0))),
        ("2026-09-01 10:00", Err("Tue 1 Sep 10:00 has passed")),
        ("today 8", Err("Today 08:00 has passed")),
        ("", Err("Type a time")),
    ];
    for (typed, want) in cases {
        let got = pick_time(
            typed,
            now,
            &jiff::tz::TimeZone::UTC,
            mail_logic::when::HourCycle::H23,
        );
        match (want, &got) {
            (Ok(want), Ok(got)) => assert_eq!(got, want, "{typed:?}"),
            (Err(words), Err(said)) => assert!(said.starts_with(words), "{typed:?}: {said}"),
            _ => panic!("{typed:?}: wanted {want:?}, got {got:?}"),
        }
    }
}

#[test]
fn pick_a_time_opens_a_field_and_enter_makes_the_typed_time_the_choice() {
    let now = wednesday(10, 0);
    let mut page = page_of("hello");
    page.float = Float::SendMenu;
    crate::compose::composer::foot::pick_send(&mut page, "later:at");
    assert_eq!(
        page.float,
        Float::PickTime(String::new()),
        "Send ▾ › Send Later › Pick a Time… did not open the field"
    );
    page.float = Float::Sends;
    pick_sends(&mut page, crate::compose::composer::later::PICK_KEY);
    assert_eq!(
        page.float,
        Float::PickTime(String::new()),
        "the field did not open"
    );
    assert_eq!(page.when, When::Now, "picking the row chose a time");

    // A time that has gone leaves the field open and the choice alone.
    page.float = Float::PickTime("today 8".to_owned());
    assert!(
        choose_time(
            &mut page,
            now,
            &jiff::tz::TimeZone::UTC,
            mail_logic::when::HourCycle::H23
        )
        .is_err()
    );
    assert_eq!(page.when, When::Now);
    assert_eq!(page.float, Float::PickTime("today 8".to_owned()));

    page.float = Float::PickTime("fri 17:00".to_owned());
    assert_eq!(
        choose_time(
            &mut page,
            now,
            &jiff::tz::TimeZone::UTC,
            mail_logic::when::HourCycle::H23
        ),
        Ok(day(25, 17, 0))
    );
    assert_eq!(page.when, When::At(day(25, 17, 0)));
    assert_eq!(page.float, Float::Closed);
    assert_eq!(
        leaves(
            page.when,
            now,
            &jiff::tz::TimeZone::UTC,
            mail_logic::when::HourCycle::H23
        ),
        Ok(Leaves::At(day(25, 17, 0)))
    );
}

/// A whole second a day from now: the store keeps what it is given, and the test compares it.
fn a_day_from_now() -> jiff::Timestamp {
    let later = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(24);
    jiff::Timestamp::from_second(later.as_second())
        .unwrap_or_else(|why| panic!("a real instant: {why}"))
}

/// `draft` held as `state`, as the outbox leaves it after its own moves.
pub(super) async fn held_as(store: &Store, draft: DraftId, state: SendState) {
    mail_core::client::testing::seed::set_draft_state(store, draft, &state, jiff::Timestamp::now())
        .await;
}

/// The state of the stored draft.
async fn state_of(client: &Client, draft: DraftId) -> SendState {
    client
        .stored()
        .draft(draft)
        .await
        .unwrap_or_else(|why| panic!("the draft: {why}"))
        .state
}

/// A page addressed and written, with the Sends row set to `at`, and its body as HTML.
fn scheduled_page(window: &mut Window, at: jiff::Timestamp) -> String {
    let mut page = window.page();
    window.dom.in_runtime(|| {
        let mut write = page.write();
        write.to = vec![dana()];
        write.subject = "Friday".to_owned();
        type_text(&mut write, "See you then.");
        write.when = When::At(at);
    });
    window.render();
    window.dom.in_runtime(|| to_html(&page.peek().session.doc))
}

#[tokio::test]
async fn scheduling_holds_the_draft_until_its_time_and_cancel_brings_back_the_page() {
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let at = a_day_from_now();
    let client = crate::ui::fixtures::client(&store);
    let (mut window, seen) = Window::open(client.clone(), draft.clone(), None).await;
    let before_body = scheduled_page(&mut window, at);
    let far = at + jiff::SignedDuration::from_hours(24);
    let (before_due, before_all) = (
        due_at(&store, at - jiff::SignedDuration::from_secs(1)).await,
        due_at(&store, far).await,
    );

    // The button still says Send: the Sends row says when. It is the same element it was.
    let mut painted = click(
        &mut window.dom,
        seen.one("aria-label", mail_ui_model::copy::controls::SEND),
    );
    // The send is queued through the client, a moment after the click.
    let markup = window
        .drawn_until(&mut painted, |markup| markup.contains("Scheduled for "))
        .await;
    assert_eq!(
        state_of(&client, draft.id).await,
        SendState::Scheduled { at },
        "the draft is not held for its time"
    );
    assert_eq!(
        due_at(&store, far).await,
        before_all + 1,
        "nothing was queued"
    );
    assert_eq!(
        due_at(&store, at - jiff::SignedDuration::from_secs(1)).await,
        before_due,
        "the send may leave before its time"
    );
    assert!(
        markup.contains("Scheduled for "),
        "no scheduled pill:\n{markup}"
    );
    assert!(!markup.contains("Waiting in the outbox"), "{markup}");
    assert!(
        !markup.contains("Sending in"),
        "a scheduled send counted down:\n{markup}"
    );
    assert!(
        markup.contains(r#"class="cpage sending""#),
        "the page did not fold:\n{markup}"
    );
    // And it is waiting in the store, and listed in the Scheduled place.
    assert_eq!(
        scheduled(&client, &Scope::All)
            .await
            .into_iter()
            .map(|one| (one.id, one.state))
            .collect::<Vec<_>>(),
        [(draft.id, SendState::Scheduled { at })]
    );
    let listed = window
        .drawn_until(&mut painted, |markup| {
            markup.contains("data-scheduled=\"Friday\"")
        })
        .await;
    assert!(
        listed.contains("data-scheduled=\"Friday\""),
        "not in Scheduled:\n{listed}"
    );

    click(
        &mut window.dom,
        painted.all("class", "ds-send-pill-undo")[0],
    );
    let mut cancelled = crate::ui::fixtures::Seen::default();
    let markup = window
        .drawn_until(&mut cancelled, |markup| {
            !markup.contains("Scheduled for") && markup.contains(r#"class="cpage""#)
        })
        .await;
    assert_eq!(
        state_of(&client, draft.id).await,
        SendState::Editing,
        "Cancel left it held"
    );
    assert_eq!(
        due_at(&store, far).await,
        before_all,
        "Cancel left the submission queued"
    );
    let page = window.page();
    let (html, phase, when) = window.dom.in_runtime(|| {
        let read = page.peek();
        (to_html(&read.session.doc), read.phase, read.when)
    });
    assert_eq!(
        html, before_body,
        "the page that came back is not the one scheduled"
    );
    assert_eq!(phase, Phase::Writing);
    assert_eq!(when, When::At(at), "the page forgot its time");
    assert!(
        !markup.contains("Scheduled for"),
        "the pill stayed:\n{markup}"
    );
    let listed = window
        .drawn_until(&mut cancelled, |markup| {
            !markup.contains("data-scheduled=\"Friday\"")
        })
        .await;
    assert!(
        !listed.contains("data-scheduled=\"Friday\""),
        "Scheduled still lists it:\n{listed}"
    );
}

/// Cancel Sending, in a scheduled message's right-click menu, makes it a draft again, and the
/// undo queues it again for its time.
#[tokio::test]
async fn cancel_sending_from_scheduled_is_undone_to_its_time() {
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let at = a_day_from_now();
    let client = crate::ui::fixtures::client(&store);
    let (mut window, seen) = Window::open(client.clone(), draft.clone(), None).await;
    scheduled_page(&mut window, at);
    // Pictures sent smaller are the page's choice, and the draft does not keep it.
    let mut page = window.page();
    window.dom.in_runtime(|| {
        page.write().pictures = mail_logic::picture::PictureSize::Small;
    });
    let sent = click(
        &mut window.dom,
        seen.one("aria-label", mail_ui_model::copy::controls::SEND),
    );
    // The send is queued through the client, a moment after the click.
    let sent = sent.merge(crate::ui::fixtures::settle_quiet_seen(&mut window.dom).await);
    let far = at + jiff::SignedDuration::from_hours(24);
    let queued = due_at(&store, far).await;
    let early = due_at(&store, at - jiff::SignedDuration::from_secs(1)).await;
    let desk = window.desk;
    window.dom.in_runtime(|| {
        let mut outbox = desk.outbox;
        outbox.set(None);
    });
    let drawn = sent.merge(crate::ui::fixtures::drain_seen(&mut window.dom));

    // A right click asks; it takes nothing back by itself.
    let asked = right_click(&mut window.dom, drawn.one("data-scheduled", "Friday"));
    assert_eq!(
        state_of(&client, draft.id).await,
        SendState::Scheduled { at },
        "a right click took the message back"
    );
    let opened = settle(&mut window.dom, asked);
    pick_named(
        &mut window.dom,
        &opened,
        mail_ui_model::copy::menus::CANCEL_SENDING,
    )
    .await;
    let markup = window.settled().await;
    assert_eq!(state_of(&client, draft.id).await, SendState::Editing);
    assert_eq!(
        due_at(&store, far).await,
        queued - 1,
        "the send is still queued"
    );
    assert!(scheduled(&client, &Scope::All).await.is_empty());
    assert!(
        !markup.contains("data-scheduled=\"Friday\""),
        "Scheduled still lists it:\n{markup}"
    );

    // The undo, as ⌘Z or the toast's Undo takes it: queued again for the same time.
    let shell = window.shell;
    let entry = window
        .dom
        .in_runtime(|| {
            let mut shell = shell;
            shell.write().undo.pop()
        })
        .unwrap_or_else(|| panic!("Cancel Sending left no undo"));
    // The undo reads the window's seams from a scope of the window's, as the toast's Undo does:
    // a task of the window's.
    let resends: Vec<_> = entry.iter().filter_map(|part| part.resend).collect();
    let answer = std::rc::Rc::new(std::cell::Cell::new(None::<bool>));
    window.dom.in_scope(dioxus::core::ScopeId::APP, || {
        let (client, answer) = (client.clone(), answer.clone());
        dioxus::prelude::spawn(async move {
            let mut resent = true;
            for resend in resends {
                resent = resent && crate::compose::composer::send_again(&client, resend).await;
            }
            answer.set(Some(resent));
        });
    });
    crate::ui::fixtures::settle_until(
        &mut window.dom,
        &mut crate::ui::fixtures::Seen::default(),
        std::time::Duration::from_millis(50),
        std::time::Duration::from_secs(10),
        |_| answer.get().is_some(),
    )
    .await;
    assert_eq!(answer.get(), Some(true), "the undo was refused");
    assert!(
        entry
            .iter()
            .filter_map(|part| part.resend)
            .all(|resend| resend.pictures == mail_logic::picture::PictureSize::Small),
        "the undo forgot the picture size the send was queued with"
    );
    assert_eq!(
        state_of(&client, draft.id).await,
        SendState::Scheduled { at },
        "the undo did not hold it for its time"
    );
    assert_eq!(due_at(&store, far).await, queued, "the undo queued nothing");
    assert_eq!(
        due_at(&store, at - jiff::SignedDuration::from_secs(1)).await,
        early,
        "the undone send may leave before its time"
    );
}

/// A click on a scheduled message opens it, held: what it says and when it leaves, and nothing to
/// write in. The bar's Cancel Sending makes it a draft again and opens it in the composer.
#[tokio::test]
async fn a_scheduled_message_opens_held_and_cancel_writes_it() {
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let at = a_day_from_now();
    let client = crate::ui::fixtures::client(&store);
    let (mut window, seen) = Window::open(client.clone(), draft.clone(), None).await;
    scheduled_page(&mut window, at);
    let mut sent = click(
        &mut window.dom,
        seen.one("aria-label", mail_ui_model::copy::controls::SEND),
    );
    // The send is queued through the client, a moment after the click.
    window
        .drawn_until(&mut sent, |markup| markup.contains("Scheduled for "))
        .await;
    // The fold, settled: the page is gone, as its timer takes it away.
    let shell = window.shell;
    window.dom.in_runtime(|| {
        let mut shell = shell;
        shell.write().close_composer();
    });
    // The list shows the scheduled message once it has read it back.
    let mut drawn = sent.merge(crate::ui::fixtures::drain_seen(&mut window.dom));
    window
        .drawn_until(&mut drawn, |markup| {
            markup.contains("data-scheduled=\"Friday\"")
        })
        .await;

    let opened = click(&mut window.dom, drawn.one("data-scheduled", "Friday"));
    let opened = settle(&mut window.dom, opened)
        .merge(crate::ui::fixtures::settle_quiet_seen(&mut window.dom).await);
    let markup = window.render();
    assert!(
        markup.contains("data-held=\"Friday\""),
        "not opened held:\n{markup}"
    );
    let leaves = mail_ui_model::copy::status::leaves(&mail_ui_kit::menus::when_words(
        at,
        jiff::Timestamp::now(),
        &jiff::tz::TimeZone::system(),
        mail_logic::when::HourCycle::H23,
    ));
    assert!(
        markup.contains(&leaves),
        "the bar does not say {leaves:?}:\n{markup}"
    );
    assert!(
        !markup.contains("aria-label=\"Send\""),
        "a held message offers Send:\n{markup}"
    );
    assert_eq!(
        state_of(&client, draft.id).await,
        SendState::Scheduled { at },
        "opening it took it back"
    );

    click(
        &mut window.dom,
        opened.one("aria-label", mail_ui_model::copy::menus::CANCEL_SENDING),
    );
    let mut back = crate::ui::fixtures::Seen::default();
    window
        .drawn_until(&mut back, |markup| markup.contains("aria-label=\"Send\""))
        .await;
    // A second press where Cancel Sending was, as a double click makes, may land on Send: the
    // page Cancel Sending opens takes none at first.
    click(
        &mut window.dom,
        back.one("aria-label", mail_ui_model::copy::controls::SEND),
    );
    let markup = window.settled().await;
    assert_eq!(state_of(&client, draft.id).await, SendState::Editing);
    assert!(scheduled(&client, &Scope::All).await.is_empty());
    assert!(!markup.contains("data-held"), "still held:\n{markup}");
    assert!(
        markup.contains("aria-label=\"Send\""),
        "the composer did not open on it:\n{markup}"
    );
}

/// The Scheduled place is the Space's: a message held on an account outside it is not listed.
#[tokio::test]
async fn scheduled_lists_only_the_spaces_accounts() {
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let at = a_day_from_now();
    let client = crate::ui::fixtures::client(&store);
    held_as(&store, draft.id, SendState::Scheduled { at }).await;
    let ids = async |scope: &Scope| -> Vec<DraftId> {
        scheduled(&client, scope)
            .await
            .into_iter()
            .map(|one| one.id)
            .collect()
    };
    assert_eq!(ids(&Scope::All).await, [draft.id]);
    assert_eq!(
        ids(&Scope::Accounts(vec![draft.account.clone()])).await,
        [draft.id]
    );
    assert!(
        ids(&Scope::Accounts(vec![mail_domain::id::new_account_id()]))
            .await
            .is_empty(),
        "another Space's message is listed"
    );
    assert!(ids(&Scope::Accounts(Vec::new())).await.is_empty());
}

#[tokio::test]
async fn cancel_of_a_send_already_on_the_wire_says_so_and_changes_nothing() {
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let at = a_day_from_now();
    let client = crate::ui::fixtures::client(&store);
    let (mut window, seen) = Window::open(client.clone(), draft.clone(), None).await;
    scheduled_page(&mut window, at);
    let mut painted = click(
        &mut window.dom,
        seen.one("aria-label", mail_ui_model::copy::controls::SEND),
    );
    window
        .drawn_until(&mut painted, |markup| markup.contains("Scheduled for "))
        .await;
    let far = at + jiff::SignedDuration::from_hours(24);
    let queued = due_at(&store, far).await;
    // The outbox took it between the pill being drawn and the press.
    held_as(&store, draft.id, SendState::Sending).await;

    click(
        &mut window.dom,
        painted.all("class", "ds-send-pill-undo")[0],
    );
    let markup = window.settled().await;
    assert!(
        markup.contains("Too late: that message is already being sent"),
        "the refusal was not said:\n{markup}"
    );
    assert_eq!(
        state_of(&client, draft.id).await,
        SendState::Sending,
        "the refused Cancel moved the draft"
    );
    assert_eq!(
        due_at(&store, far).await,
        queued,
        "the refused Cancel touched the outbox"
    );
    let still = window
        .dom
        .in_runtime(|| window.desk.outbox.peek().as_ref().map(|out| out.draft));
    assert_eq!(still, Some(draft.id), "the pill let go of the send");
}
