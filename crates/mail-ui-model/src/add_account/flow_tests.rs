//! What each event makes of each step, with nothing run.

use super::*;
use crate::add_account::choices;
use crate::add_account::form::{Protocol, Servers, Side};

const SECRET: &str = "s3cret-pass-4417";

fn password(text: &str) -> Event {
    Event::Password(Password::new(text.to_owned()))
}

fn address(text: &str) -> Event {
    Event::Address(text.to_owned())
}

fn pick(id: &str) -> Event {
    Event::Pick(mail_domain::providers::by_id(id).unwrap().id.clone())
}

/// A new sheet after `events`, and what the last one asked for.
fn after(prefill: Option<&str>, events: impl IntoIterator<Item = Event>) -> (Flow, Option<Do>) {
    events.into_iter().fold(
        (Flow::new(Arc::default(), prefill.map(str::to_owned)), None),
        |(flow, _), event| flow.update(event, jiff::Timestamp::now()),
    )
}

/// The events that send the first form of `id`.
fn send(id: &str, at: &str, secret: Option<&str>) -> Vec<Event> {
    [pick(id), address(at)]
        .into_iter()
        .chain(secret.map(password))
        .chain([Event::Submit])
        .collect()
}

/// A provider picked outside the sheet is its form, for a new account, with the list behind Back.
#[test]
fn a_provider_named_from_outside_opens_at_its_form() {
    let icloud = &mail_domain::providers::by_id("icloud").unwrap().id;
    let on = |flow: &Flow| match &flow.step {
        Step::SignIn {
            choice, address, ..
        } => (choice.id.as_str().to_owned(), address.clone()),
        Step::Providers { .. } => ("list".to_owned(), String::new()),
        other => panic!("{other:?}"),
    };
    let sheet = |prefill: Option<&str>| Flow::new(Arc::default(), prefill.map(str::to_owned));
    let form = ("icloud".to_owned(), String::new());
    assert_eq!(on(&sheet(None).at(None)).0, "list");
    // The address of an account being signed in again is not the new one's.
    for prefill in [None, Some("ada@gmail.com")] {
        let flow = sheet(prefill).at(Some(icloud));
        assert_eq!(on(&flow), form);
        let (flow, _) = flow.update(Event::Back, jiff::Timestamp::now());
        assert_eq!(on(&flow).0, "list");
    }
}

/// It takes the place of a sheet that holds nothing of the person's, and of no other.
#[test]
fn a_sheet_with_something_typed_or_under_way_is_not_free() {
    let again = Some("ada@fastmail.com");
    let failed = || {
        let refused = Event::Failed(Failure {
            fault: Fault::Refused,
            detail: None,
        });
        let mut events = send("fastmail", "ada@fastmail.com", Some("s"));
        events.push(refused);
        events
    };
    // (what was done in it, whose account is being signed in again, whether it is free)
    let cases: Vec<(Vec<Event>, Option<&str>, bool)> = vec![
        (vec![], None, true),
        (vec![pick("yahoo")], None, true),
        (vec![pick("fastmail")], again, true),
        (vec![pick("yahoo"), address("ada")], None, false),
        (vec![pick("fastmail"), password("s")], again, false),
        (send("fastmail", "ada@fastmail.com", Some("s")), None, false),
        (failed(), None, false),
        (failed(), again, true),
        (vec![Event::Cancel], None, false),
    ];
    for (events, prefill, free) in cases {
        let (flow, _) = after(prefill, events);
        assert_eq!(flow.is_free(), free, "{:?}", flow.step);
    }
}

#[test]
fn the_list_is_mails_own_with_other_last_and_each_form_asks_for_what_its_provider_takes() {
    let rows: Vec<(String, Takes)> = choices(&Providers::default())
        .iter()
        .map(|choice| (choice.id.as_str().to_owned(), choice.takes))
        .collect();
    let want = [
        ("google", Takes::Browser),
        ("microsoft", Takes::Browser),
        ("fastmail", Takes::AppPassword),
        ("icloud", Takes::AppPassword),
        ("yahoo", Takes::AppPassword),
        ("gmx", Takes::Password),
        ("generic-imap", Takes::Password),
    ];
    assert_eq!(rows, want.map(|(id, takes)| (id.to_owned(), takes)));
    assert_eq!(
        choices(&Providers::default())
            .iter()
            .filter(|choice| choice.is_other())
            .map(|choice| choice.id.as_str().to_owned())
            .collect::<Vec<_>>(),
        ["generic-imap"]
    );
    for (id, takes) in want {
        let (flow, todo) = after(Some("ada@example.test"), [pick(id)]);
        assert!(
            todo.is_none(),
            "{id}: something ran before the form was sent"
        );
        let Step::SignIn {
            address, password, ..
        } = flow.step
        else {
            panic!("{id}: {:?}", flow.step)
        };
        assert_eq!(address, "ada@example.test");
        assert_eq!(password.is_some(), takes != Takes::Browser, "{id}");
    }
}

#[test]
fn a_form_is_sent_once_full_and_takes_no_second_send() {
    let (flow, todo) = after(None, send("generic-imap", " ", Some(SECRET)));
    assert!(todo.is_none() && matches!(flow.step, Step::SignIn { .. }));
    let (flow, todo) = after(None, send("generic-imap", "ada@example.test", None));
    assert!(todo.is_none() && matches!(flow.step, Step::SignIn { .. }));

    let (flow, todo) = after(
        None,
        send("generic-imap", " Ada@Example.test ", Some(SECRET)),
    );
    let Some(Do::Start(Job::Look { address })) = todo else {
        panic!("{todo:?}")
    };
    assert_eq!(address, "ada@example.test");
    assert!(flow.waits());
    assert!(
        !format!("{flow:?}").contains(SECRET),
        "the password is printed"
    );
    let (flow, todo) = flow.update(Event::Submit, jiff::Timestamp::now());
    assert!(todo.is_none() && matches!(flow.step, Step::Looking { .. }));
}

/// iCloud picked with a Gmail address, as an Apple ID often is, says which address iCloud wants
/// and looks nothing up. An address at no provider's own domain may be iCloud's, and the row for any server
/// takes any.
#[test]
fn another_providers_address_is_said_and_followed_nowhere() {
    let (flow, todo) = after(None, send("icloud", "ada@gmail.com", Some(SECRET)));
    assert!(todo.is_none());
    let Step::Failed { failure, .. } = flow.step else {
        panic!("{:?}", flow.step)
    };
    assert_eq!(failure.fault, Fault::Elsewhere);
    assert_eq!(
        failure.detail.as_deref(),
        Some(
            "ada@gmail.com belongs to Google. iCloud needs your iCloud address, one ending in \
             @icloud.com, @me.com or @mac.com."
        )
    );
    for (id, at) in [
        ("icloud", "ada@example.test"),
        ("generic-imap", "ada@gmail.com"),
    ] {
        let (_, todo) = after(None, send(id, at, Some(SECRET)));
        assert!(
            matches!(todo, Some(Do::Start(Job::Look { .. }))),
            "{id} refused {at}"
        );
    }
}

#[test]
fn an_address_that_turns_out_to_want_a_password_is_asked_for_one() {
    let asked = send("google", "ada@example.test", None)
        .into_iter()
        .chain([Event::Looked(Looked::Ask)]);
    let (flow, todo) = after(None, asked);
    assert!(todo.is_none());
    assert!(
        matches!(&flow.step, Step::SignIn { address, password: Some(password), .. }
            if address == "ada@example.test" && password.is_empty()),
        "{:?}",
        flow.step
    );
}

#[test]
fn typed_servers_are_added_with_the_password_typed_first_once_nothing_is_wrong() {
    let typed = |edits: Vec<Edit>| {
        send("generic-imap", "ada@example.test", Some(SECRET))
            .into_iter()
            .chain([Event::Looked(Looked::Ask)])
            .chain(edits.into_iter().map(Event::Server))
            .chain([Event::Submit])
            .collect::<Vec<_>>()
    };
    let port = |text: &str| Edit::Port(Side::Incoming, text.to_owned());
    let (flow, todo) = after(None, typed(vec![port("pop3")]));
    assert!(todo.is_none() && matches!(flow.step, Step::Servers { .. }));

    let (flow, todo) = after(None, typed(vec![Edit::Protocol(Protocol::Pop3)]));
    assert!(matches!(flow.step, Step::Adding { .. }), "{:?}", flow.step);
    let Some(Do::Start(Job::Add(request))) = todo else {
        panic!("{todo:?}")
    };
    assert_eq!(request.address, "ada@example.test");
    assert_eq!(
        request.password.as_ref().map(Password::expose),
        Some(SECRET)
    );
    assert!(!format!("{request:?}").contains(SECRET));
}

#[test]
fn a_failure_goes_back_to_the_list_and_retries_only_when_that_can_help() {
    for (fault, retries) in [
        (Fault::Refused, true),
        (Fault::Unreachable, true),
        (Fault::Unreadable, true),
        (Fault::Unsaved, true),
        (Fault::Keyring, true),
        (Fault::Elsewhere, true),
        (Fault::NoClient, false),
        (Fault::Forbidden, false),
    ] {
        let failed = || {
            send("generic-imap", "ada@example.test", Some(SECRET))
                .into_iter()
                .chain([Event::Failed(fault.into())])
        };
        let (flow, _) = after(None, failed().chain([Event::Retry]));
        match flow.step {
            Step::SignIn {
                address,
                password: Some(password),
                ..
            } if retries => {
                assert_eq!(address, "ada@example.test", "the address is kept");
                assert!(password.is_empty(), "the password is not");
            }
            Step::Failed { .. } if !retries => {}
            step => panic!("{fault:?}: {step:?}"),
        }
        // Back is the form again where asking again can change it, and the list from there.
        let (flow, _) = after(None, failed().chain([Event::Back]));
        match flow.step {
            Step::SignIn { .. } if retries => {}
            Step::Providers { .. } if !retries => {}
            step => panic!("{fault:?}: {step:?}"),
        }
        let (flow, _) = after(None, failed().chain([Event::Back, Event::Back]));
        assert!(matches!(flow.step, Step::Providers { .. }));
    }
}

#[test]
fn typed_servers_come_back_after_a_failure_and_after_back() {
    let at = || {
        send("generic-imap", "ada@example.test", Some(SECRET))
            .into_iter()
            .chain([Event::Looked(Looked::Ask)])
            .chain(
                [
                    Edit::Host(Side::Incoming, "mail.custom.test".to_owned()),
                    Edit::Host(Side::Outgoing, "out.custom.test".to_owned()),
                    Edit::Login("ada.login".to_owned()),
                ]
                .map(Event::Server),
            )
    };
    let again = || [password(SECRET), Event::Submit, Event::Looked(Looked::Ask)];
    let refused = at().chain([Event::Submit, Event::Failed(Fault::Refused.into())]);
    let tried: Vec<Event> = refused.chain([Event::Retry]).chain(again()).collect();
    let back: Vec<Event> = at().chain([Event::Back]).chain(again()).collect();
    for events in [tried, back] {
        let (flow, _) = after(None, events);
        let Step::Servers { form, .. } = &flow.step else {
            panic!("{:?}", flow.step)
        };
        assert_eq!(form.login, "ada.login");
        let Servers::Mail {
            incoming, outgoing, ..
        } = &form.servers
        else {
            panic!("{form:?}")
        };
        assert_eq!(incoming.host, "mail.custom.test");
        assert_eq!(outgoing.host, "out.custom.test");
    }
}

#[test]
fn cancel_closes_every_step_with_no_account_and_what_comes_late_changes_nothing() {
    let steps = [
        vec![],
        vec![pick("google")],
        send("google", "ada@gmail.com", None),
        send("generic-imap", "ada@example.test", Some(SECRET))
            .into_iter()
            .chain([Event::Looked(Looked::Ask)])
            .collect(),
    ];
    for events in steps {
        let (flow, todo) = after(None, events.into_iter().chain([Event::Cancel]));
        assert!(matches!(todo, Some(Do::Close(None))), "{todo:?}");
        assert!(!flow.waits());
        for late in [Event::Added, Event::Page("x".into()), Event::Cancel] {
            let (flow, todo) = after(None, [Event::Cancel, late]);
            assert!(todo.is_none() && matches!(flow.step, Step::Closed));
        }
    }
}

#[test]
fn the_search_keeps_other_and_return_picks_the_cursor_or_the_first_row() {
    let query = |text: &str| Event::Query(text.to_owned());
    let (next, previous) = (Toward::Next, Toward::Previous);
    for (typed, moves, picks) in [
        ("fast", vec![], "fastmail"),
        (" MAIL ", vec![], "fastmail"),
        ("mail", vec![next, next], "yahoo"),
        ("zz", vec![], "generic-imap"),
        ("", vec![previous], "generic-imap"),
        ("", vec![previous, next], "generic-imap"),
        ("", vec![next, previous], "google"),
    ] {
        let moves = moves.into_iter().map(Event::Move);
        let events = [query(typed)]
            .into_iter()
            .chain(moves)
            .chain([Event::Submit]);
        let (flow, _) = after(None, events);
        assert!(
            matches!(&flow.step, Step::SignIn { choice, .. } if choice.id.as_str() == picks),
            "{typed}: {:?}",
            flow.step
        );
    }
    // A cursor on a row the search no longer keeps is no cursor.
    let hidden = Event::Cursor(mail_domain::providers::by_id("google").unwrap().id.clone());
    let (flow, _) = after(None, [hidden, query("fast"), Event::Submit]);
    assert!(matches!(&flow.step, Step::SignIn { choice, .. } if choice.id.as_str() == "fastmail"));
}

/// What a lookup answers when it found servers for a password at `host`.
fn looked(at: &str, host: &str, standing: Standing) -> Event {
    let endpoint = |port| mail_domain::Endpoint {
        host: host.to_owned(),
        port,
        tls: mail_domain::Tls::Implicit,
    };
    let manual = Manual {
        imap: endpoint(993),
        smtp: endpoint(2465),
        login: Some("ada.login".to_owned()),
    };
    let preset = presets::manual(at, &manual, jiff::Timestamp::now());
    Event::Looked(Looked::Found {
        setup: Box::new(Setup::Discovered(Box::new(preset))),
        auth: Auth::Password,
        standing,
    })
}

#[test]
fn servers_nobody_vouches_for_are_shown_and_added_only_on_continue() {
    let at = "ada@example.test";
    let shown = |then: Vec<Event>| {
        let events = send("generic-imap", at, Some(SECRET))
            .into_iter()
            .chain([looked(at, "mail.hosting.test", Standing::Unvouched)])
            .chain(then);
        after(None, events)
    };
    let (flow, todo) = shown(vec![]);
    assert!(todo.is_none(), "something was sent unasked: {todo:?}");
    let Step::Servers { form, why, .. } = &flow.step else {
        panic!("{:?}", flow.step)
    };
    assert_eq!(*why, Why::Unvouched);
    assert_eq!(form.login, "ada.login");
    assert_eq!(form.port(Side::Outgoing).as_deref(), Some("2465"));
    let Servers::Mail { incoming, .. } = &form.servers else {
        panic!("{form:?}")
    };
    assert_eq!(incoming.host, "mail.hosting.test");

    let (flow, todo) = shown(vec![Event::Submit]);
    assert!(matches!(flow.step, Step::Adding { .. }), "{:?}", flow.step);
    let Some(Do::Start(Job::Add(request))) = todo else {
        panic!("{todo:?}")
    };
    assert_eq!(
        request.password.as_ref().map(Password::expose),
        Some(SECRET)
    );

    let (flow, todo) = shown(vec![Event::Back]);
    assert!(todo.is_none() && matches!(flow.step, Step::SignIn { .. }));

    // Vouched for, they are used as they are.
    let events = send("generic-imap", at, Some(SECRET))
        .into_iter()
        .chain([looked(at, "mail.hosting.test", Standing::Vouched)]);
    let (_, todo) = after(None, events);
    assert!(matches!(todo, Some(Do::Start(Job::Add(_)))), "{todo:?}");
}

#[test]
fn with_no_client_the_guide_opens_and_an_app_password_goes_to_the_providers_own_servers() {
    let failed = |id: &str, at: &str, then: Vec<Event>| {
        let events = send(id, at, None)
            .into_iter()
            .chain([Event::Failed(Fault::NoClient.into())])
            .chain(then);
        after(None, events)
    };
    let (flow, todo) = failed("google", "ada@gmail.com", vec![Event::OpenGuide]);
    assert!(matches!(flow.step, Step::Failed { .. }), "{:?}", flow.step);
    assert!(
        matches!(&todo, Some(Do::OpenPage(page)) if page == mail_domain::app::SIGN_IN_GUIDE),
        "{todo:?}"
    );

    let app_password = vec![Event::UseAppPassword, password(SECRET), Event::Submit];
    let (flow, todo) = failed("google", "ada@gmail.com", app_password);
    assert!(matches!(flow.step, Step::Adding { .. }), "{:?}", flow.step);
    let Some(Do::Start(Job::Add(request))) = todo else {
        panic!("{todo:?}")
    };
    let Setup::Discovered(preset) = &request.setup else {
        panic!("{:?}", request.setup)
    };
    assert!(
        matches!(&preset.plan.incoming, mail_domain::Incoming::Imap(at) if at.host == "imap.gmail.com"),
        "{:?}",
        preset.plan.incoming
    );

    // Microsoft takes no password, so it is offered none.
    let (flow, _) = failed("microsoft", "ada@example.test", vec![Event::UseAppPassword]);
    assert!(matches!(flow.step, Step::Failed { .. }), "{:?}", flow.step);
}

/// An account that is here is signed in at the servers and under the user name it has: the form
/// opens at its address, and the password is all that is asked.
#[test]
fn an_account_here_signs_in_again_at_its_own_servers() {
    let at = "ada@example.test";
    let manual = Manual {
        imap: mail_domain::Endpoint {
            host: "mail.hosting.test".to_owned(),
            port: 1993,
            tls: mail_domain::Tls::Implicit,
        },
        smtp: mail_domain::Endpoint {
            host: "send.hosting.test".to_owned(),
            port: 2465,
            tls: mail_domain::Tls::Implicit,
        },
        login: Some("ada.login".to_owned()),
    };
    let here = presets::manual(at, &manual, jiff::Timestamp::now());
    let mut flow =
        Flow::new(Arc::default(), Some(at.to_owned())).signing_in_again(here.clone());
    assert!(flow.signs_in_again(at));
    assert!(
        matches!(&flow.step, Step::SignIn { address, password: Some(_), .. } if address == at),
        "{:?}",
        flow.step
    );
    let mut todo = None;
    for event in [password(SECRET), Event::Submit] {
        (flow, todo) = flow.update(event, jiff::Timestamp::now());
    }
    let Some(Do::Start(Job::Add(request))) = todo else {
        panic!("{todo:?}")
    };
    assert_eq!(request.setup, Setup::Discovered(Box::new(here)));
}

/// A provider that is known to turn passwords down says why, with its refusal and no other
/// failure.
#[test]
fn a_refused_password_says_why_where_the_provider_is_known_for_it() {
    for (fault, warned) in [(Fault::Refused, true), (Fault::Unreachable, false)] {
        let events = send("google", "ada@gmail.com", None)
            .into_iter()
            .chain([
                Event::Failed(Fault::NoClient.into()),
                Event::UseAppPassword,
                password(SECRET),
                Event::Submit,
                Event::Failed(fault.into()),
            ]);
        let (flow, _) = after(None, events);
        let Step::Failed { warning, .. } = flow.step else {
            panic!("{:?}", flow.step)
        };
        assert_eq!(
            warning,
            warned.then_some(PasswordWarning::Google),
            "{fault:?}"
        );
    }
}

/// An account that was kept and then refused mail access is not said to have worked: the window
/// stays on the failure, with why, and the account is taken in all the same.
#[test]
fn mail_refused_after_the_sign_in_is_a_failure_that_keeps_the_account() {
    let why = "Consent is required";
    let events = send("generic-imap", "ada@example.test", Some(SECRET))
        .into_iter()
        .chain([Event::Looked(Looked::Ask), Event::Submit])
        .chain([Event::MailRefused(why.to_owned())]);
    let (flow, todo) = after(None, events);
    assert!(
        matches!(&todo, Some(Do::Keep(address)) if address == "ada@example.test"),
        "{todo:?}"
    );
    let Step::Failed { failure, .. } = &flow.step else {
        panic!("{:?}", flow.step)
    };
    assert_eq!(
        (failure.fault, failure.detail.as_deref()),
        (Fault::MailRefused, Some(why))
    );
    assert!(failure.fault.retries());
}
