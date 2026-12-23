//! The mail sign-in as the machine drives it, over fakes that count: look only when asked, add
//! only when told to, a password to the add and nowhere else, a browser sign-in cancelled by
//! dropping it.

use std::sync::{Arc, Mutex};

use account_core::{Credential, ProviderId, SecretText};
use account_provider::{Issuer, Provider, SignIn, SignInMode, SignInStart, SignInStep};
use account_sheet::{
    Entry, FieldAnswer, FieldKind, FieldSpec, FieldValue, Protocol, SignInFault, SignInInput,
    manual_form,
};
use mail_core::client::discover::{Failed, Found, Gap, Source};
use mail_domain::presets::{self, Manual};
use mail_domain::{Endpoint, HttpAuth, Incoming, LeaveOnServer, Outgoing, Tls};
use mail_logic::account::Setup;
use tokio::sync::Notify;

use super::provider::{AddError, AddFault, Added, MailProvider, Request, Seams, offered};

pub(super) const PASSWORD: &str = "s3cret-pass-4417";
pub(super) const AUTHORIZE: &str =
    "https://accounts.example.test/o/oauth2/auth?client_id=abc&state=xyz";

/// What the fakes were asked.
#[derive(Default)]
pub(super) struct Log {
    pub lookups: Mutex<Vec<String>>,
    pub jmaps: Mutex<Vec<String>>,
    pub adds: Mutex<Vec<(String, Option<String>, bool)>>,
}

/// How each seam answers.
#[derive(Clone)]
pub(super) struct Script {
    pub lookup: Result<(), Failed>,
    pub jmap: Result<String, String>,
    pub add: Result<String, AddError>,
    pub client: bool,
    /// A browser sign-in finishes when this is notified; `None` refuses it.
    pub release: Arc<Notify>,
    pub signed_in: Result<(), String>,
    /// A lookup waits while a test holds this, to look at the step that is working.
    pub hold: Arc<Mutex<()>>,
}

impl Default for Script {
    fn default() -> Self {
        Script {
            lookup: Ok(()),
            jmap: Err("no jmap".to_owned()),
            add: Ok("added".to_owned()),
            client: true,
            release: Arc::new(Notify::new()),
            signed_in: Ok(()),
            hold: Arc::default(),
        }
    }
}

pub(super) fn imap_found(address: &str) -> Found {
    let manual = Manual {
        imap: mail_domain::Endpoint {
            host: "imap.example.test".to_owned(),
            port: 993,
            tls: mail_domain::Tls::Implicit,
        },
        smtp: mail_domain::Endpoint {
            host: "smtp.example.test".to_owned(),
            port: 465,
            tls: mail_domain::Tls::Implicit,
        },
        login: None,
    };
    Found {
        source: Source::Autoconfig,
        preset: presets::manual(address, &manual, jiff::Timestamp::now()),
    }
}

/// Seams that reach nothing, answering as `script` says and counting in `log`.
pub(super) fn seams(script: &Script, log: &Arc<Log>) -> Seams {
    let (s, l) = (script.clone(), log.clone());
    let lookup = move |address: &str| {
        let _held = s.hold.lock().unwrap();
        l.lookups.lock().unwrap().push(address.to_owned());
        s.lookup.clone().map(|()| imap_found(address))
    };
    let (s, l) = (script.clone(), log.clone());
    let jmap = move |url: &str| {
        l.jmaps.lock().unwrap().push(url.to_owned());
        s.jmap.clone()
    };
    let client = script.client;
    let s = script.clone();
    let l = log.clone();
    let add = move |request: Request| {
        let Request {
            address,
            password,
            signed,
            ..
        } = request;
        l.adds.lock().unwrap().push((
            address,
            password.map(|password| password.expose().to_owned()),
            signed.is_some(),
        ));
        s.add.clone()
    };
    let s = script.clone();
    Seams {
        lookup: Arc::new(lookup),
        jmap: Arc::new(jmap),
        client: Arc::new(move |_| client),
        authorize: Arc::new(move |_, _, urls| {
            let s = s.clone();
            Box::pin(async move {
                urls(AUTHORIZE);
                s.release.notified().await;
                s.signed_in
                    .clone()
                    .map(|()| Credential::Password(SecretText::new("refresh-token")))
            })
        }),
        add: Arc::new(add),
    }
}

pub(super) fn provider(
    id: &str,
    seams: &Seams,
    added: &Added,
    prefill: Option<&str>,
) -> MailProvider {
    let id = ProviderId::parse(id).unwrap();
    offered(seams, added, prefill.map(str::to_owned))
        .into_iter()
        .find(|provider| provider.spec().id == id)
        .unwrap_or_else(|| panic!("{id} is not offered"))
}

fn start(provider: &MailProvider) -> super::provider::MailSignIn {
    provider.sign_in(SignInStart::new(SignInMode::Add)).unwrap()
}

fn answer(kind: FieldKind, value: FieldValue) -> FieldAnswer {
    FieldAnswer { kind, value }
}

fn address(text: &str) -> FieldAnswer {
    answer(FieldKind::Address, FieldValue::Plain(text.to_owned()))
}

fn password(text: &str) -> FieldAnswer {
    answer(
        FieldKind::Password,
        FieldValue::Secret(SecretText::new(text)),
    )
}

#[test]
fn the_providers_offered_are_mails_own_in_the_order_the_list_shows_them() {
    let log = Arc::new(Log::default());
    let all = offered(&seams(&Script::default(), &log), &Added::default(), None);
    let ids: Vec<&str> = all.iter().map(|p| p.spec().id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "google",
            "microsoft",
            "fastmail",
            "icloud",
            "yahoo",
            "gmx",
            "generic-imap"
        ]
    );
}

#[tokio::test]
async fn a_password_form_asks_for_an_address_and_a_password_and_an_oauth_one_for_the_address() {
    let log = Arc::new(Log::default());
    let fakes = seams(&Script::default(), &log);
    for (id, kinds) in [
        (
            "generic-imap",
            vec![FieldKind::Address, FieldKind::Password],
        ),
        // Providers that take only an app password ask for one by that name, never for the
        // account's own password.
        ("fastmail", vec![FieldKind::Address, FieldKind::AppPassword]),
        ("icloud", vec![FieldKind::Address, FieldKind::AppPassword]),
        ("yahoo", vec![FieldKind::Address, FieldKind::AppPassword]),
        ("gmx", vec![FieldKind::Address, FieldKind::Password]),
        ("google", vec![FieldKind::Address]),
        ("microsoft", vec![FieldKind::Address]),
    ] {
        let mut sign_in = start(&provider(
            id,
            &fakes,
            &Added::default(),
            Some("ada@example.test"),
        ));
        let SignInStep::AskFields(fields) = sign_in.next(SignInInput::Start).await else {
            panic!("{id} did not ask");
        };
        assert_eq!(
            fields.iter().map(|f| f.kind).collect::<Vec<_>>(),
            kinds,
            "{id}"
        );
        assert!(fields.iter().all(|f| f.required), "{id}");
        assert_eq!(
            fields[0].prefill.as_deref(),
            Some("ada@example.test"),
            "{id}"
        );
        assert_eq!(
            fields.last().map(|f| f.entry),
            Some(if kinds.len() == 2 {
                Entry::Secret
            } else {
                Entry::Plain
            })
        );
    }
    assert!(
        log.lookups.lock().unwrap().is_empty(),
        "nothing is looked up before it is asked"
    );
}

/// An iCloud account signs in with the app password typed in its App password field: it is
/// looked up and added with that password, as an account's own password would be.
#[tokio::test]
async fn an_app_password_typed_signs_the_account_in() {
    let log = Arc::new(Log::default());
    let added = Added::default();
    let fakes = seams(&Script::default(), &log);
    let mut sign_in = start(&provider("icloud", &fakes, &added, None));
    sign_in.next(SignInInput::Start).await;
    let review = sign_in
        .next(SignInInput::Fields(vec![
            address("ada@icloud.com"),
            answer(
                FieldKind::AppPassword,
                FieldValue::Secret(SecretText::new(PASSWORD)),
            ),
        ]))
        .await;
    assert!(matches!(review, SignInStep::Review { .. }), "{review:?}");
    let done = sign_in.next(SignInInput::Confirm(vec![])).await;
    assert!(matches!(done, SignInStep::Done(_)), "{done:?}");
    assert_eq!(
        log.adds.lock().unwrap().first().map(|add| add.1.clone()),
        Some(Some(PASSWORD.to_owned())),
        "added without the app password"
    );
}

/// iCloud picked with a Gmail address, as an Apple ID often is, says which address iCloud wants
/// and looks nothing up: it is not followed to Google's sign-in. An address at no provider's own
/// domain may be iCloud's (a custom domain), and Other Account takes any address.
#[tokio::test]
async fn a_provider_picked_with_another_providers_address_says_so_and_goes_nowhere() {
    let log = Arc::new(Log::default());
    let fakes = seams(&Script::default(), &log);
    let added = Added::default();
    let mut sign_in = start(&provider("icloud", &fakes, &added, None));
    sign_in.next(SignInInput::Start).await;
    let step = sign_in
        .next(SignInInput::Fields(vec![
            address("ada@gmail.com"),
            answer(
                FieldKind::AppPassword,
                FieldValue::Secret(SecretText::new(PASSWORD)),
            ),
        ]))
        .await;
    assert!(matches!(step, SignInStep::Failed(_)), "{step:?}");
    assert_eq!(
        added.said().as_deref(),
        Some(
            "ada@gmail.com belongs to Google. iCloud needs your iCloud address, one ending in \
             @icloud.com, @me.com or @mac.com."
        )
    );
    assert!(log.lookups.lock().unwrap().is_empty(), "it was looked up");
    assert!(log.adds.lock().unwrap().is_empty(), "it was added");

    for (id, typed) in [
        ("icloud", "ada@example.test"),
        ("generic-imap", "ada@gmail.com"),
    ] {
        let added = Added::default();
        let mut sign_in = start(&provider(id, &fakes, &added, None));
        sign_in.next(SignInInput::Start).await;
        sign_in
            .next(SignInInput::Fields(vec![
                address(typed),
                password(PASSWORD),
            ]))
            .await;
        assert_eq!(added.said(), None, "{id} refused {typed}");
    }
}

#[tokio::test]
async fn a_password_account_is_looked_up_once_reviewed_and_added_only_on_confirm() {
    let log = Arc::new(Log::default());
    let added = Added::default();
    let fakes = seams(&Script::default(), &log);
    let mut sign_in = start(&provider("generic-imap", &fakes, &added, None));
    sign_in.next(SignInInput::Start).await;
    let review = sign_in
        .next(SignInInput::Fields(vec![
            address("Ada@Example.test"),
            password(PASSWORD),
        ]))
        .await;
    let SignInStep::Review { label, claims, .. } = review else {
        panic!("{review:?}");
    };
    assert_eq!(label.0, "ada@example.test");
    assert_eq!(claims.len(), 1, "only Mail is offered to switch");
    assert_eq!(*log.lookups.lock().unwrap(), ["ada@example.test"]);
    assert!(
        log.adds.lock().unwrap().is_empty(),
        "nothing is added before Confirm"
    );

    let done = sign_in.next(SignInInput::Confirm(vec![])).await;
    assert!(matches!(done, SignInStep::Done(_)), "{done:?}");
    let adds = log.adds.lock().unwrap();
    assert_eq!(
        *adds,
        [(
            "ada@example.test".to_owned(),
            Some(PASSWORD.to_owned()),
            false
        )]
    );
    assert_eq!(added.take().as_deref(), Some("ada@example.test"));
    let SignInStep::Done(signed) = done else {
        unreachable!()
    };
    assert!(
        signed.credentials.is_empty(),
        "the accounts service's store is handed no secret"
    );
    assert!(!format!("{signed:?}{sign_in:?}").contains(PASSWORD));
}

#[tokio::test]
async fn an_oauth_provider_asks_for_a_password_only_when_the_address_turns_out_to_want_one() {
    let log = Arc::new(Log::default());
    let fakes = seams(&Script::default(), &log);
    let mut sign_in = start(&provider("google", &fakes, &Added::default(), None));
    sign_in.next(SignInInput::Start).await;
    let again = sign_in
        .next(SignInInput::Fields(vec![address("ada@example.test")]))
        .await;
    let SignInStep::AskFields(fields) = again else {
        panic!("{again:?}");
    };
    assert_eq!(
        fields.iter().map(|f| f.kind).collect::<Vec<_>>(),
        [FieldKind::Address, FieldKind::Password]
    );
    assert_eq!(fields[0].prefill.as_deref(), Some("ada@example.test"));
}

/// No server is found for `ada@example.test`.
fn nothing_found() -> Script {
    Script {
        lookup: Err(Failed::NoServers {
            address: "ada@example.test".to_owned(),
            gap: Gap::Nothing,
            tried: String::new(),
        }),
        ..Script::default()
    }
}

fn plain(kind: FieldKind, text: &str) -> FieldAnswer {
    answer(kind, FieldValue::Plain(text.to_owned()))
}

/// A sign-in that asked for the servers (the lookup found none), over seams whose add records
/// the request it is handed.
async fn asked_servers(
    script: &Script,
) -> (
    super::provider::MailSignIn,
    Vec<FieldSpec>,
    Arc<Mutex<Option<(Setup, Option<String>)>>>,
) {
    let log = Arc::new(Log::default());
    let seen = Arc::new(Mutex::new(None));
    let record = seen.clone();
    let mut fakes = seams(script, &log);
    fakes.add = Arc::new(move |request| {
        *record.lock().unwrap() = Some((
            request.setup,
            request
                .password
                .map(|password| password.expose().to_owned()),
        ));
        Ok(String::new())
    });
    let mut sign_in = start(&provider("generic-imap", &fakes, &Added::default(), None));
    sign_in.next(SignInInput::Start).await;
    let ask = sign_in
        .next(SignInInput::Fields(vec![
            address("ada@example.test"),
            password(PASSWORD),
        ]))
        .await;
    let SignInStep::AskFields(fields) = ask else {
        panic!("{ask:?}");
    };
    (sign_in, fields, seen)
}

#[tokio::test]
async fn no_servers_found_asks_for_the_typed_server_form_and_adds_imap_and_smtp_there() {
    let (mut sign_in, fields, seen) = asked_servers(&nothing_found()).await;
    // The accounts service's form, guessed from the address's domain, with no password asked twice.
    assert_eq!(
        fields,
        manual_form(Protocol::Imap, Some("example.test")),
        "the form is the accounts service's"
    );
    assert!(fields.iter().all(|f| f.kind != FieldKind::Password));
    let review = sign_in
        .next(SignInInput::Fields(vec![
            plain(FieldKind::Protocol, "imap"),
            plain(FieldKind::Server, "mail.example.test"),
            plain(FieldKind::Security, "tls"),
            plain(FieldKind::Port, ""),
            plain(FieldKind::OutgoingServer, "smtp.example.test"),
            plain(FieldKind::OutgoingSecurity, "tls"),
            plain(FieldKind::OutgoingPort, ""),
            plain(FieldKind::Username, ""),
        ]))
        .await;
    assert!(matches!(review, SignInStep::Review { .. }), "{review:?}");
    sign_in.next(SignInInput::Confirm(vec![])).await;
    let (setup, secret) = seen.lock().unwrap().clone().expect("added");
    let manual = Manual {
        imap: mail_domain::Endpoint {
            host: "mail.example.test".to_owned(),
            port: 993,
            tls: mail_domain::Tls::Implicit,
        },
        smtp: mail_domain::Endpoint {
            host: "smtp.example.test".to_owned(),
            port: 465,
            tls: mail_domain::Tls::Implicit,
        },
        login: None,
    };
    let want = Setup::Discovered(Box::new(presets::manual(
        "ada@example.test",
        &manual,
        jiff::Timestamp::now(),
    )));
    // `expected_caps.observed_at` is the moment it was made: compare the plan.
    match (&setup, &want) {
        (Setup::Discovered(got), Setup::Discovered(want)) => assert_eq!(got.plan, want.plan),
        _ => panic!("{setup:?}"),
    }
    assert_eq!(secret.as_deref(), Some(PASSWORD));
}

#[tokio::test]
async fn a_typed_pop3_server_with_starttls_and_a_login_is_added_as_pop3_with_each_security() {
    let (mut sign_in, _, seen) = asked_servers(&nothing_found()).await;
    let review = sign_in
        .next(SignInInput::Fields(vec![
            plain(FieldKind::Protocol, "pop3"),
            plain(FieldKind::Server, "pop.example.test"),
            plain(FieldKind::Security, "starttls"),
            plain(FieldKind::Port, "2110"),
            plain(FieldKind::OutgoingServer, "smtp.example.test"),
            plain(FieldKind::OutgoingSecurity, "tls"),
            plain(FieldKind::OutgoingPort, ""),
            plain(FieldKind::Username, "ada"),
        ]))
        .await;
    assert!(matches!(review, SignInStep::Review { .. }), "{review:?}");
    sign_in.next(SignInInput::Confirm(vec![])).await;
    let (setup, secret) = seen.lock().unwrap().clone().expect("added");
    let Setup::Discovered(preset) = setup else {
        panic!("{setup:?}");
    };
    assert_eq!(
        preset.plan.incoming,
        Incoming::Pop3 {
            endpoint: Endpoint {
                host: "pop.example.test".to_owned(),
                port: 2110,
                tls: Tls::StartTlsRequired,
            },
            leave: LeaveOnServer::Keep,
        }
    );
    assert_eq!(
        preset.plan.outgoing,
        Outgoing::Smtp(Endpoint {
            host: "smtp.example.test".to_owned(),
            port: 465,
            tls: Tls::Implicit,
        })
    );
    assert_eq!(preset.plan.username(), "ada");
    assert_eq!(secret.as_deref(), Some(PASSWORD));
}

#[tokio::test]
async fn a_typed_jmap_server_with_a_token_signs_in_with_the_token_as_a_bearer() {
    let (mut sign_in, _, seen) = asked_servers(&nothing_found()).await;
    let review = sign_in
        .next(SignInInput::Fields(vec![
            plain(FieldKind::Protocol, "jmap"),
            plain(FieldKind::SessionUrl, "https://jmap.example.test/session"),
            answer(
                FieldKind::Token,
                FieldValue::Secret(SecretText::new("api-token-77")),
            ),
            plain(FieldKind::Username, ""),
        ]))
        .await;
    assert!(matches!(review, SignInStep::Review { .. }), "{review:?}");
    sign_in.next(SignInInput::Confirm(vec![])).await;
    let (setup, secret) = seen.lock().unwrap().clone().expect("added");
    assert_eq!(
        setup,
        Setup::Jmap {
            session: Some("https://jmap.example.test/session".to_owned()),
            login: None,
            auth: HttpAuth::Bearer,
        }
    );
    assert_eq!(
        secret.as_deref(),
        Some("api-token-77"),
        "the token, not the password"
    );

    // Without a token, the password typed first is the credential, sent as Basic.
    let (mut sign_in, _, seen) = asked_servers(&nothing_found()).await;
    sign_in
        .next(SignInInput::Fields(vec![
            plain(FieldKind::Protocol, "jmap"),
            plain(FieldKind::SessionUrl, "https://jmap.example.test/session"),
            plain(FieldKind::Username, "ada"),
        ]))
        .await;
    sign_in.next(SignInInput::Confirm(vec![])).await;
    let (setup, secret) = seen.lock().unwrap().clone().expect("added");
    assert_eq!(
        setup,
        Setup::Jmap {
            session: Some("https://jmap.example.test/session".to_owned()),
            login: Some("ada".to_owned()),
            auth: HttpAuth::Basic,
        }
    );
    assert_eq!(secret.as_deref(), Some(PASSWORD));
}

#[tokio::test]
async fn each_way_a_lookup_fails_is_its_own_fault() {
    for (failed, fault) in [
        (
            Failed::NoServers {
                address: "a@b.test".to_owned(),
                gap: Gap::PersonalMicrosoft,
                tried: String::new(),
            },
            SignInFault::Forbidden,
        ),
        (
            Failed::Unreachable {
                address: "a@b.test".to_owned(),
                retry: mail_domain::Retry::Now,
                why: "offline".to_owned(),
            },
            SignInFault::Unreachable,
        ),
        (
            Failed::Broken("no runtime".to_owned()),
            SignInFault::Unreachable,
        ),
    ] {
        let log = Arc::new(Log::default());
        let script = Script {
            lookup: Err(failed),
            ..Script::default()
        };
        let fakes = seams(&script, &log);
        let mut sign_in = start(&provider("generic-imap", &fakes, &Added::default(), None));
        sign_in.next(SignInInput::Start).await;
        let step = sign_in
            .next(SignInInput::Fields(vec![
                address("ada@example.test"),
                password("x"),
            ]))
            .await;
        assert_eq!(step, SignInStep::Failed(fault));
    }
}

#[tokio::test]
async fn what_is_not_an_address_is_never_looked_up() {
    let log = Arc::new(Log::default());
    let fakes = seams(&Script::default(), &log);
    let mut sign_in = start(&provider("generic-imap", &fakes, &Added::default(), None));
    sign_in.next(SignInInput::Start).await;
    let step = sign_in
        .next(SignInInput::Fields(vec![
            address("not an address"),
            password("x"),
        ]))
        .await;
    assert_eq!(step, SignInStep::Failed(SignInFault::Refused));
    assert!(log.lookups.lock().unwrap().is_empty());
}

/// What the sheet says when the add fails for `fault`, and what the window is told to say under it.
async fn failed_add(fault: AddFault, detail: &str) -> (SignInStep, Added) {
    let log = Arc::new(Log::default());
    let added = Added::default();
    let script = Script {
        add: Err(AddError {
            fault,
            detail: detail.to_owned(),
        }),
        ..Script::default()
    };
    let fakes = seams(&script, &log);
    let mut sign_in = start(&provider("generic-imap", &fakes, &added, None));
    sign_in.next(SignInInput::Start).await;
    sign_in
        .next(SignInInput::Fields(vec![
            address("ada@example.test"),
            password(PASSWORD),
        ]))
        .await;
    let ended = sign_in.next(SignInInput::Confirm(vec![])).await;
    (ended, added)
}

/// Each way the add fails is its own fault, with the server's words said beside it; nothing is
/// added.
#[tokio::test]
async fn a_failed_add_is_its_faults_sentence_with_the_servers_words_beside_it() {
    const CASES: &[(AddFault, &str, SignInFault)] = &[
        (
            AddFault::Refused,
            "mail.example.test did not accept the sign-in as ada: -ERR [AUTH] no",
            SignInFault::Refused,
        ),
        (
            AddFault::Unreachable,
            "mail.example.test could not be reached: connection refused",
            SignInFault::Unreachable,
        ),
        (AddFault::Unsaved, "disk full", SignInFault::StoreFailed),
    ];
    for (fault, detail, said) in CASES {
        let (ended, added) = failed_add(*fault, detail).await;
        assert_eq!(ended, SignInStep::Failed(*said), "{fault:?}");
        if *fault != AddFault::Unsaved {
            assert_eq!(added.said().as_deref(), Some(*detail), "{fault:?}");
        }
        assert_eq!(added.take(), None, "{fault:?}: something was added");
    }
}

#[tokio::test]
async fn asking_the_form_again_forgets_what_the_last_failure_said() {
    let (_, added) = failed_add(AddFault::Refused, "no").await;
    assert!(added.said().is_some());
    let fakes = seams(&Script::default(), &Arc::new(Log::default()));
    let mut again = start(&provider("generic-imap", &fakes, &added, None));
    again.next(SignInInput::Start).await;
    assert_eq!(added.said(), None, "the old words stayed under a new form");
}

#[tokio::test]
async fn jmap_found_alone_is_added_with_its_session_and_the_autoconfig_wins_when_both_answer() {
    let log = Arc::new(Log::default());
    let alone = Script {
        lookup: Err(Failed::Broken("x".to_owned())),
        jmap: Ok("https://jmap.example.test/session".to_owned()),
        ..Script::default()
    };
    let seen = Arc::new(Mutex::new(None));
    let mut fakes = seams(&alone, &log);
    let record = seen.clone();
    fakes.add = Arc::new(move |request| {
        *record.lock().unwrap() = Some(request.setup);
        Ok(String::new())
    });
    let mut sign_in = start(&provider("generic-imap", &fakes, &Added::default(), None));
    sign_in.next(SignInInput::Start).await;
    sign_in
        .next(SignInInput::Fields(vec![
            address("ada@example.test"),
            password("pw"),
        ]))
        .await;
    sign_in.next(SignInInput::Confirm(vec![])).await;
    assert!(matches!(
        seen.lock().unwrap().clone(),
        Some(Setup::Jmap { session: Some(session), .. }) if session == "https://jmap.example.test/session"
    ));

    let both = Script {
        jmap: Ok("https://jmap.example.test/session".to_owned()),
        ..Script::default()
    };
    let mut fakes = seams(&both, &log);
    let record = seen.clone();
    fakes.add = Arc::new(move |request| {
        *record.lock().unwrap() = Some(request.setup);
        Ok(String::new())
    });
    let mut sign_in = start(&provider("generic-imap", &fakes, &Added::default(), None));
    sign_in.next(SignInInput::Start).await;
    sign_in
        .next(SignInInput::Fields(vec![
            address("ada@example.test"),
            password("pw"),
        ]))
        .await;
    sign_in.next(SignInInput::Confirm(vec![])).await;
    assert!(matches!(
        seen.lock().unwrap().clone(),
        Some(Setup::Discovered(_))
    ));
}

#[tokio::test]
async fn a_browser_account_opens_the_browser_then_reviews_and_adds_with_the_credential() {
    let log = Arc::new(Log::default());
    let script = Script::default();
    let added = Added::default();
    let fakes = seams(&script, &log);
    let mut sign_in = start(&provider("google", &fakes, &added, None));
    sign_in.next(SignInInput::Start).await;
    let step = sign_in
        .next(SignInInput::Fields(vec![address("ada@gmail.com")]))
        .await;
    let SignInStep::OpenBrowser { url } = step else {
        panic!("{step:?}");
    };
    assert_eq!(url.as_str(), AUTHORIZE);
    assert!(
        log.lookups.lock().unwrap().is_empty(),
        "the built-in table needs no lookup"
    );
    script.release.notify_one();
    let review = sign_in.next(SignInInput::Poll).await;
    assert!(matches!(review, SignInStep::Review { .. }), "{review:?}");
    sign_in.next(SignInInput::Confirm(vec![])).await;
    assert_eq!(
        *log.adds.lock().unwrap(),
        [("ada@gmail.com".to_owned(), None, true)]
    );
}

#[tokio::test]
async fn with_no_client_at_hand_a_browser_account_says_so_and_opens_nothing() {
    // No client at hand, on purpose: a registry without one for the issuer.
    let log = Arc::new(Log::default());
    let script = Script {
        client: false,
        ..Script::default()
    };
    let fakes = seams(&script, &log);
    let mut sign_in = start(&provider("google", &fakes, &Added::default(), None));
    sign_in.next(SignInInput::Start).await;
    let step = sign_in
        .next(SignInInput::Fields(vec![address("ada@gmail.com")]))
        .await;
    assert_eq!(step, SignInStep::Failed(SignInFault::NeedsClientId));
}

#[tokio::test]
async fn a_refused_browser_sign_in_fails_and_cancel_stops_one_in_flight() {
    let log = Arc::new(Log::default());
    let script = Script {
        signed_in: Err("declined".to_owned()),
        ..Script::default()
    };
    let fakes = seams(&script, &log);
    let mut sign_in = start(&provider("google", &fakes, &Added::default(), None));
    sign_in.next(SignInInput::Start).await;
    sign_in
        .next(SignInInput::Fields(vec![address("ada@gmail.com")]))
        .await;
    script.release.notify_one();
    assert_eq!(
        sign_in.next(SignInInput::Poll).await,
        SignInStep::Failed(SignInFault::Refused)
    );

    let script = Script::default();
    let fakes = seams(&script, &log);
    let mut sign_in = start(&provider("google", &fakes, &Added::default(), None));
    sign_in.next(SignInInput::Start).await;
    sign_in
        .next(SignInInput::Fields(vec![address("ada@gmail.com")]))
        .await;
    assert_eq!(
        sign_in.next(SignInInput::Cancel).await,
        SignInStep::Failed(SignInFault::Cancelled)
    );
    // Nothing is waiting any more: a late answer finds no one.
    script.release.notify_one();
    assert_eq!(log.adds.lock().unwrap().len(), 0);
}

#[tokio::test]
async fn the_issuers_the_providers_sign_in_with_are_google_and_microsoft() {
    let log = Arc::new(Log::default());
    let fakes = seams(&Script::default(), &log);
    let google = provider("google", &fakes, &Added::default(), None);
    let microsoft = provider("microsoft", &fakes, &Added::default(), None);
    assert_eq!(google.spec().auth.issuer, Some(Issuer::Google));
    assert_eq!(microsoft.spec().auth.issuer, Some(Issuer::Microsoft));
}

/// The real add, against a server nobody listens on: the check after it fails, and an account
/// that was new is not kept, nor its password. One that was already here stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_account_whose_first_sign_in_fails_is_not_kept_and_an_old_one_is() {
    use mail_core::client::testing::{Store, core::mail::Mail};
    use mail_core::client::{Client, ClientConfig, Reach, Vault};
    use mail_logic::password::Password;

    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("mail.db")).await.unwrap();
    let runtime = tokio::runtime::Handle::current();
    let client = Client::open(Arc::new(store), ClientConfig::new(runtime.clone()));
    let vault = Vault::in_memory();
    client.reach(Reach::new(move |store| {
        Mail::new(store, runtime.clone()).with_vault(vault.clone())
    }));
    // A port that was just given back: nothing answers on it.
    let port = {
        let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        held.local_addr().unwrap().port()
    };
    let server = Endpoint {
        host: "127.0.0.1".to_owned(),
        port,
        tls: Tls::Implicit,
    };
    let setup = Setup::Imap(Manual {
        imap: server.clone(),
        smtp: server,
        login: None,
    });
    let address = "ada@example.test";
    let add = {
        let (client, setup) = (client.clone(), setup.clone());
        move || {
            (Seams::real(client.clone()).add)(Request {
                address: address.to_owned(),
                setup: setup.clone(),
                password: Some(Password::new(PASSWORD.to_owned())),
                signed: None,
            })
        }
    };

    let refused = tokio::task::spawn_blocking(add.clone()).await.unwrap();
    assert_eq!(refused.unwrap_err().fault, AddFault::Unreachable);
    assert!(
        client.query().known_accounts().await.is_empty(),
        "it was kept"
    );

    let first = client.clone();
    tokio::task::spawn_blocking(move || {
        let password = Password::new(PASSWORD.to_owned());
        first
            .net()
            .add_with_password(
                address,
                Some(&setup),
                false,
                false,
                jiff::Timestamp::now(),
                mail_core::client::Proof {
                    password: Some(&password),
                    on_url: &|_| {},
                    signed: None,
                },
            )
            .unwrap();
    })
    .await
    .unwrap();
    let before = client.query().known_accounts().await;
    assert_eq!(before.len(), 1);
    let again = tokio::task::spawn_blocking(add).await.unwrap();
    assert_eq!(again.unwrap_err().fault, AddFault::Unreachable);
    assert_eq!(
        client.query().known_accounts().await,
        before,
        "it was removed"
    );
}
