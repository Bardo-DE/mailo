//! The form of typed servers: its guesses, how a change reshapes it, what is wrong with it and
//! what it comes to.

use super::*;
use mail_domain::{Incoming, LeaveOnServer, Outgoing};

const ADDRESS: &str = "ada@example.test";

fn form(edits: impl IntoIterator<Item = Edit>) -> ServerForm {
    edits.into_iter().fold(
        ServerForm::guessed(Some("example.test".to_owned())),
        ServerForm::edited,
    )
}

fn hosts(form: &ServerForm) -> (String, String) {
    match &form.servers {
        Servers::Mail {
            incoming, outgoing, ..
        } => (incoming.host.clone(), outgoing.host.clone()),
        Servers::Jmap { session, .. } => (session.clone(), String::new()),
    }
}

fn ports(form: &ServerForm) -> (Option<String>, Option<String>) {
    (form.port(Side::Incoming), form.port(Side::Outgoing))
}

fn some(incoming: &str, outgoing: &str) -> (Option<String>, Option<String>) {
    (Some(incoming.to_owned()), Some(outgoing.to_owned()))
}

fn setup(form: ServerForm) -> (Setup, String) {
    let (setup, secret) = form
        .setup(
            ADDRESS,
            Password::new("pw".to_owned()),
            jiff::Timestamp::now(),
        )
        .unwrap_or_else(|back| panic!("{:?} in {:?}", back.0.problem(), back.0));
    (setup, secret.expose().to_owned())
}

#[test]
fn each_protocol_starts_from_guesses_at_the_domain() {
    let imap = form([]);
    assert_eq!(imap.protocol(), Protocol::Imap);
    assert_eq!(
        hosts(&imap),
        ("imap.example.test".into(), "smtp.example.test".into())
    );
    assert_eq!(ports(&imap), some("993", "465"));
    let pop = form([Edit::Protocol(Protocol::Pop3)]);
    assert_eq!(
        hosts(&pop),
        ("pop.example.test".into(), "smtp.example.test".into())
    );
    assert_eq!(ports(&pop), some("995", "465"));
    let jmap = form([Edit::Protocol(Protocol::Jmap)]);
    assert_eq!(hosts(&jmap).0, "https://example.test/.well-known/jmap");
    assert_eq!(ports(&jmap), (None, None));
    for form in [imap, pop, jmap] {
        assert_eq!(form.problem(), None);
    }
}

#[test]
fn a_port_follows_protocol_and_security_until_one_of_the_persons_own_is_typed() {
    let port = |text: &str| Edit::Port(Side::Incoming, text.to_owned());
    let starttls = || Edit::Security(Side::Incoming, Security::StartTls);
    let pop = || Edit::Protocol(Protocol::Pop3);
    for (edits, want) in [
        (vec![starttls()], "143"),
        (vec![starttls(), pop()], "110"),
        (vec![port("993"), starttls()], "143"),
        (vec![port(""), pop()], "995"),
        (vec![port("2143"), starttls(), pop()], "2143"),
        // Shown as typed until something it follows changes.
        (vec![port("")], ""),
    ] {
        let said = format!("{edits:?}");
        assert_eq!(
            form(edits).port(Side::Incoming).as_deref(),
            Some(want),
            "{said}"
        );
    }
}

#[test]
fn another_protocol_keeps_what_was_typed_where_it_has_a_place() {
    let typed = form([
        Edit::Host(Side::Incoming, "mail.other.test".into()),
        Edit::Host(Side::Outgoing, "out.other.test".into()),
        Edit::Login("ada".into()),
        Edit::Protocol(Protocol::Pop3),
    ]);
    assert_eq!(
        hosts(&typed),
        ("mail.other.test".into(), "out.other.test".into())
    );
    let jmap = typed.edited(Edit::Protocol(Protocol::Jmap));
    assert_eq!(jmap.login, "ada");
    // An edit of a field JMAP does not have changes nothing.
    let same = hosts(&jmap);
    let jmap = jmap.edited(Edit::Host(Side::Outgoing, "x".into()));
    assert_eq!(hosts(&jmap), same);
    let back = jmap.edited(Edit::Protocol(Protocol::Imap));
    assert_eq!(hosts(&back).0, "imap.example.test");
}

#[test]
fn the_first_problem_is_what_is_missing_then_what_cannot_be_right() {
    let host = |side, text: &str| Edit::Host(side, text.to_owned());
    let port = |side, text: &str| Edit::Port(side, text.to_owned());
    let (incoming, outgoing) = (Side::Incoming, Side::Outgoing);
    let wrong = |field, wrong| Some(Problem { field, wrong });
    for (edits, want) in [
        (
            vec![host(incoming, "a b"), host(outgoing, " ")],
            wrong(Field::Host(outgoing), Wrong::Missing),
        ),
        (
            vec![host(incoming, "")],
            wrong(Field::Host(incoming), Wrong::Missing),
        ),
        (
            vec![host(incoming, "https://mail.test")],
            wrong(Field::Host(incoming), Wrong::Invalid),
        ),
        (
            vec![host(outgoing, "mail.test:25")],
            wrong(Field::Host(outgoing), Wrong::Invalid),
        ),
        (
            vec![host(incoming, "-mail.test")],
            wrong(Field::Host(incoming), Wrong::Invalid),
        ),
        (
            vec![port(incoming, "0")],
            wrong(Field::Port(incoming), Wrong::Invalid),
        ),
        (
            vec![port(incoming, "+993")],
            wrong(Field::Port(incoming), Wrong::Invalid),
        ),
        (
            vec![port(outgoing, "70000")],
            wrong(Field::Port(outgoing), Wrong::Invalid),
        ),
        (
            vec![Edit::Login("a\u{0}b".into())],
            wrong(Field::Login, Wrong::Invalid),
        ),
        (vec![port(incoming, "")], None),
        (vec![host(incoming, " 192.0.2.7 ")], None),
    ] {
        let said = format!("{edits:?}");
        assert_eq!(form(edits).problem(), want, "{said}");
    }
}

#[test]
fn a_session_is_https_or_on_this_computer() {
    for (session, fine) in [
        ("https://jmap.example.test/session", true),
        ("http://127.0.0.1:8080/session", true),
        ("http://[::1]/session", true),
        ("http://localhost/session", true),
        ("http://jmap.example.test/session", false),
        ("http://localhost.example.test/", false),
        ("https://ada:pw@jmap.example.test/", false),
        ("jmap.example.test", false),
        ("file:///session", false),
    ] {
        let form = form([
            Edit::Protocol(Protocol::Jmap),
            Edit::Session(session.to_owned()),
        ]);
        assert_eq!(form.problem().is_none(), fine, "{session}");
    }
}

#[test]
fn imap_and_pop3_are_set_up_with_each_servers_own_security_and_the_login() {
    let (imap, secret) = setup(form([Edit::Host(
        Side::Incoming,
        "mail.example.test".into(),
    )]));
    let Setup::Discovered(preset) = imap else {
        panic!("{imap:?}")
    };
    let at = |host: &str, port, tls| Endpoint {
        host: host.to_owned(),
        port,
        tls,
    };
    assert_eq!(
        preset.plan.incoming,
        Incoming::Imap(at("mail.example.test", 993, Tls::Implicit))
    );
    assert_eq!(
        preset.plan.outgoing,
        Outgoing::Smtp(at("smtp.example.test", 465, Tls::Implicit))
    );
    assert_eq!(preset.plan.username(), ADDRESS);
    assert_eq!(secret, "pw");

    let (pop, _) = setup(form([
        Edit::Protocol(Protocol::Pop3),
        Edit::Security(Side::Incoming, Security::StartTls),
        Edit::Port(Side::Incoming, "2110".into()),
        Edit::Security(Side::Outgoing, Security::StartTls),
        Edit::Login(" ada ".into()),
    ]));
    let Setup::Discovered(preset) = pop else {
        panic!("{pop:?}")
    };
    assert_eq!(
        preset.plan.incoming,
        Incoming::Pop3 {
            endpoint: at("pop.example.test", 2110, Tls::StartTlsRequired),
            leave: LeaveOnServer::Keep,
        }
    );
    assert_eq!(
        preset.plan.outgoing,
        Outgoing::Smtp(at("smtp.example.test", 587, Tls::StartTlsRequired))
    );
    assert_eq!(preset.plan.username(), "ada");
}

#[test]
fn a_jmap_token_is_the_bearer_and_without_one_the_password_is_used() {
    let session = "https://jmap.example.test/session";
    let jmap = |token: &str| {
        setup(form([
            Edit::Protocol(Protocol::Jmap),
            Edit::Session(session.to_owned()),
            Edit::Token(Password::new(token.to_owned())),
        ]))
    };
    for (token, auth, secret) in [
        ("api-token-77", HttpAuth::Bearer, "api-token-77"),
        ("", HttpAuth::Basic, "pw"),
    ] {
        let want = Setup::Jmap {
            session: Some(session.to_owned()),
            login: None,
            auth,
        };
        assert_eq!(jmap(token), (want, secret.to_owned()));
    }
}

#[test]
fn a_form_with_a_problem_comes_back_with_the_password() {
    let form = form([Edit::Port(Side::Incoming, "x".into())]);
    let (form, password) = *form
        .setup(
            ADDRESS,
            Password::new("pw".to_owned()),
            jiff::Timestamp::now(),
        )
        .expect_err("a wrong port");
    assert_eq!(form.port(Side::Incoming).as_deref(), Some("x"));
    assert_eq!(password.expose(), "pw");
}
