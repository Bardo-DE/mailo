use crate::reader::reading::fetch::*;
use crate::ui::fixtures::{Seen, settle_quiet_seen, settle_until};
use crate::ui::fixtures::{
    acct_account, click, dispatching, held_and_remote, rebuild_into, seeded,
};
use dioxus::prelude::*;
use dioxus_core::VirtualDom;
use mail_core::client::fetch::Body as BodyState;
use mail_core::client::testing::Store;
use mail_domain::*;
use mail_ui_kit::need::Need;
use mail_ui_kit::view::Shell;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use ui_components::prelude::*;

fn failed(retry: Retry, why: &str) -> BodyState {
    BodyState::Failed {
        retry,
        why: why.to_owned(),
    }
}

fn running() -> Operation {
    Operation::Running(PendingToken::start())
}

#[test]
fn each_body_state_has_its_face_and_a_failure_says_what_to_do_about_it() {
    let op = running();
    let failure = |said: &str, again| {
        BodyFace::Pane(
            Phase::Failed {
                title: "Couldn't download this message".to_owned(),
                description: Some(TextLine::from(said)),
            },
            again,
        )
    };
    let cases = [
        (BodyState::Missing, Operation::Idle, BodyFace::Prompt),
        (
            BodyState::Fetching,
            op,
            BodyFace::Pane(Phase::Loading(op), Again::Withhold),
        ),
        (
            failed(Retry::Now, "connection reset"),
            Operation::Idle,
            failure(
                "Check your connection and try again. (connection reset)",
                Again::Offer,
            ),
        ),
        (
            failed(Retry::After(Duration::from_secs(5)), ""),
            Operation::Idle,
            failure("Check your connection and try again.", Again::Offer),
        ),
        (
            failed(Retry::NeedsReauth, "401"),
            Operation::Idle,
            failure(
                "Sign in to ada@example.test again to download.",
                Again::SignIn(Need::SignIn),
            ),
        ),
        (
            failed(Retry::NeedsGrant, "revoked"),
            Operation::Idle,
            failure(
                "Allow Mail to use ada@example.test again to download.",
                Again::SignIn(Need::Allow),
            ),
        ),
        (
            failed(Retry::Fatal, "POP3 cannot fetch one message"),
            Operation::Idle,
            failure(
                "This account's messages download on the next sync.",
                Again::Withhold,
            ),
        ),
    ];
    for (state, op, face) in cases {
        assert_eq!(body_face(&state, op, "ada@example.test"), face, "{state:?}");
    }
}

#[test]
fn the_raw_reason_is_one_short_line() {
    assert_eq!(one_line("first\nsecond"), "first");
    assert_eq!(one_line("\n  \n  spaced  \nnext"), "spaced");
    let long = "x".repeat(300);
    let line = one_line(&long);
    assert_eq!(line.chars().count(), 121, "{line}");
    assert!(line.ends_with('…'));
}

#[test]
fn a_failed_download_names_the_file_and_keeps_the_raw_error_secondary() {
    let said = download_failure(
        "report.pdf",
        &Retry::Now,
        "tcp: broken pipe\nat x",
        "a@x.test",
    );
    assert_eq!(
        said,
        Failure {
            text: "Couldn't download report.pdf.".to_owned(),
            detail: "tcp: broken pipe".to_owned(),
            again: Again::Offer,
        }
    );
    let said = download_failure("a.pdf", &Retry::NeedsReauth, "401", "a@x.test");
    assert_eq!(said.detail, "Sign in to a@x.test again.");
    assert_eq!(said.again, Again::SignIn(Need::SignIn));
}

#[test]
fn a_saved_toast_names_the_folder() {
    assert_eq!(
        saved_toast(Path::new("/home/ada/Downloads/report.pdf")),
        "Saved to Downloads"
    );
    assert_eq!(saved_toast(Path::new("report.pdf")), "Saved");
}

// --- The reader -------------------------------------------------------------------------------

/// A thread whose only message has headers and no body, on the fixture's account (whose plan is
/// not one that fetches on open, so the prompt is what is drawn).
async fn headers_only() -> (Arc<Store>, ThreadId, tempfile::TempDir) {
    let (store, dir) = seeded().await;
    // POP3 has no fetch of one message: its bodies come with a sync.
    let plan = AccountPlan {
        incoming: Incoming::Pop3 {
            endpoint: Endpoint {
                host: "pop.example.test".to_owned(),
                port: 995,
                tls: Tls::Implicit,
            },
            leave: LeaveOnServer::Keep,
        },
        ..mail_core::client::testing::seed::plan("me@example.test")
    };
    mail_core::client::testing::seed::add_planned(&store, &acct_account(), &plan, None).await;
    let thread = ThreadId::generate();
    let message = Message {
        id: MessageId::generate(),
        thread,
        account: acct_account(),
        key: MessageKey::Rfc(mail_domain::RfcMessageId::parse("headers@example.test").unwrap()),
        date: jiff::Timestamp::now(),
        from: Some(Address {
            name: Some("Ada".to_owned()),
            email: "ada@example.test".parse().unwrap(),
        }),
        reply_to: vec![],
        to: vec![],
        cc: vec![],
        bcc: vec![],
        subject: "only headers".to_owned(),
        in_reply_to: None,
        references: vec![],
        rfc_message_id: mail_domain::RfcMessageId::parse("headers@example.test"),
        read: ReadState::Unread,
        star: Star::Unstarred,
        flag: mail_domain::Hue::Red,
        mailbox: MailboxRole::Inbox,
        labels: vec![],
        body: Body::Absent,
        attachments: vec![],
    };
    mail_core::client::testing::core::write::ingest(
        &store,
        &acct_account(),
        Ingest {
            mailbox: MailboxRef {
                account: acct_account(),
                path: "INBOX".to_owned(),
            },
            validity: UidValidity::Same,
            cursor: Some(SyncCursor::Pop),
            messages: vec![Fetched {
                remote: RemoteRef::Pop {
                    uidl: "headers".to_owned(),
                },
                key: message.key.clone(),
                raw: BlobHash::of(b"raw message"),
                message,
            }],
            flags: vec![],
            flag_colors: Vec::new(),
            labels: vec![],
            label_names: Vec::new(),
            provider_threads: Vec::new(),
            gone: vec![],
        },
        &[],
        jiff::Timestamp::now(),
    )
    .await
    .expect("the message is written");
    (store, thread, dir)
}

#[component]
fn Open(thread: ThreadId) -> Element {
    let shell = use_signal(Shell::default);
    rsx! { Ds { appearance: Appearance::default(), material: Material::Window, crate::reader::reading::Reader { thread, shell } } }
}

fn failing() -> Fetchers {
    Fetchers {
        body: Arc::new(|_, _| Err((Retry::Now, "the server hung up".to_owned()))),
        part: Arc::new(|_, _, _| Err("the part is gone".to_owned())),
    }
}

async fn settle(dom: &mut VirtualDom, done: impl Fn(&str) -> bool) -> String {
    let quiet = Duration::from_millis(50);
    let bound = Duration::from_secs(4);
    let page = |dom: &VirtualDom| done(&dioxus_ssr::render(dom));
    settle_until(dom, &mut Seen::default(), quiet, bound, page).await;
    dioxus_ssr::render(dom)
}

fn unescaped(markup: &str) -> String {
    markup.replace("&#39;", "'")
}

#[tokio::test]
async fn a_message_without_a_body_shows_the_download_button() {
    let (store, thread, _dir) = headers_only().await;
    let markup = unescaped(&crate::ui::fixtures::reader_markup(store, thread).await);
    assert!(
        markup.contains("This message isn't downloaded yet."),
        "{markup}"
    );
    assert!(
        markup.contains(">Download Message</span></button>"),
        "{markup}"
    );
    assert!(!markup.contains("Not downloaded"), "{markup}");
}

#[tokio::test]
async fn a_failed_fetch_shows_the_failure_with_retry() {
    dispatching();
    let (store, thread, _dir) = headers_only().await;
    let mut dom = VirtualDom::new_with_props(Open, OpenProps { thread })
        .with_root_context(crate::ui::fixtures::client(&store))
        .with_root_context(failing());
    let seen = rebuild_into(&mut dom).merge(settle_quiet_seen(&mut dom).await);
    let button = seen.one("aria-label", "Download Message");
    click(&mut dom, button);
    let markup = unescaped(
        &settle(&mut dom, |m| {
            m.contains("Couldn&#39;t download this message")
        })
        .await,
    );
    assert!(
        markup.contains("Couldn't download this message"),
        "{markup}"
    );
    assert!(
        markup.contains("Check your connection and try again. (the server hung up)"),
        "{markup}"
    );
    assert!(markup.contains(">Retry</span></button>"), "{markup}");
    assert!(!markup.contains(">Download Message</span>"), "{markup}");
}

#[tokio::test]
async fn an_attachment_that_will_not_download_says_so_in_a_danger_banner() {
    dispatching();
    let (store, _dir) = held_and_remote().await;
    let thread = crate::ui::fixtures::thread_like(&store, "quarterly").await;
    let mut dom = VirtualDom::new_with_props(Open, OpenProps { thread })
        .with_root_context(crate::ui::fixtures::client(&store))
        .with_root_context(failing());
    let seen = rebuild_into(&mut dom).merge(settle_quiet_seen(&mut dom).await);
    let button = seen.one("aria-label", "Download report.pdf");
    click(&mut dom, button);
    let markup = unescaped(
        &settle(&mut dom, |m| {
            m.contains("Couldn&#39;t download report.pdf.")
        })
        .await,
    );
    assert!(markup.contains("Couldn't download report.pdf."), "{markup}");
    assert!(markup.contains("the part is gone"), "{markup}");
    assert!(markup.contains("Try Again"), "{markup}");
    assert!(
        !markup.contains(r#"data-severity="ok""#),
        "a failure drew an Ok banner:\n{markup}"
    );
    assert!(markup.contains(r#"data-severity="danger""#), "{markup}");
}

#[tokio::test]
async fn a_body_that_is_downloading_shows_outline_rows_not_the_large_spinner() {
    dispatching();
    let (store, thread, _dir) = headers_only().await;
    // A fetch that waits until the test lets it go, so the pane is drawn mid-download.
    let (release, held) = std::sync::mpsc::channel::<()>();
    let held = std::sync::Mutex::new(held);
    let waiting = Fetchers {
        body: Arc::new(move |_, _| {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "the other end of the gate may be gone already"
            )]
            let _ = held.lock().unwrap().recv_timeout(Duration::from_secs(10));
            Err((Retry::Now, "released".to_owned()))
        }),
        part: Arc::new(|_, _, _| Err("the part is gone".to_owned())),
    };
    let mut dom = VirtualDom::new_with_props(Open, OpenProps { thread })
        .with_root_context(crate::ui::fixtures::client(&store))
        .with_root_context(waiting);
    let seen = rebuild_into(&mut dom).merge(settle_quiet_seen(&mut dom).await);
    let button = seen.one("aria-label", "Download Message");
    click(&mut dom, button);
    let markup = settle(&mut dom, |m| m.contains(r#"class="ds-skeleton-row"#)).await;
    #[expect(
        clippy::let_underscore_must_use,
        reason = "the fake server's client may have hung up first"
    )]
    let _ = release.send(());
    assert!(markup.contains("data-body=\"missing\""), "{markup}");
    // Each outline the pane draws is the reader's three rows.
    let outlines = markup.matches(r#"class="reader-loading""#).count();
    assert!(outlines >= 1, "no reader outline");
    assert_eq!(
        markup.matches(r#"class="ds-skeleton-row""#).count(),
        3 * outlines
    );
    assert!(
        !markup.contains(r#"data-style="spinner""#),
        "the default spinner is drawn:\n{markup}"
    );
}
