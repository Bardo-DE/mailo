use crate::reader::print::tool::{PrintChoice, ROWS, job_of};
use crate::reader::print::{Job, PrintMenu, SAVED_AS, Sources, build, save_into, started};
use crate::ui::app::App;
use crate::ui::fixtures::{
    INSIDE_THE_SHELL, Scripts, acct_account, chord, click, dispatching, seeded, work,
};
use dioxus::prelude::*;
use dioxus_core::{ElementId, VirtualDom};
use mail_core::client::testing::Store;
use mail_domain::*;
use mail_logic::reader::Pages;
use std::sync::Arc;

const SUBJECT: &str = "Quarterly figures, and what they mean";

/// The line every printout carries, which no edit on the way may drop.
const CSP: &str = "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; \
                   img-src data:; style-src 'unsafe-inline'\">";

/// A conversation of two messages, the second with a script in it that must not survive.
async fn conversation() -> (Arc<Store>, ThreadId, tempfile::TempDir) {
    let (store, dir) = seeded().await;
    let thread = ThreadId::generate();
    let bodies = [
        "Content-Type: text/plain; charset=utf-8\r\n\r\nThe figures are attached.\r\n",
        "Content-Type: text/html; charset=utf-8\r\n\r\n<p>Thanks.</p><script>alert(1)</script>\r\n",
    ];
    let mut fetched = Vec::new();
    for (index, body) in bodies.iter().enumerate() {
        {
            let raw = format!(
                "From: Ada <ada@example.test>\r\nSubject: {SUBJECT}\r\nMIME-Version: 1.0\r\n{body}"
            );
            let raw = mail_core::client::testing::seed::put_blob(&store, raw.as_bytes()).await;
            let message = Message {
                id: MessageId::generate(),
                thread,
                account: acct_account(),
                key: MessageKey::Rfc(
                    mail_domain::RfcMessageId::parse(&format!("print{index}@example.test"))
                        .unwrap(),
                ),
                date: jiff::civil::date(
                    2026,
                    9,
                    1 + i8::try_from(index).expect("a day of September"),
                )
                .at(9, 0, 0, 0)
                .to_zoned(jiff::tz::TimeZone::UTC)
                .unwrap()
                .timestamp(),
                from: Some(Address {
                    name: Some("Ada".to_owned()),
                    email: "ada@example.test".parse().unwrap(),
                }),
                reply_to: vec![],
                to: vec![],
                cc: vec![],
                bcc: vec![],
                subject: SUBJECT.to_owned(),
                in_reply_to: None,
                references: vec![],
                rfc_message_id: mail_domain::RfcMessageId::parse(&format!(
                    "print{index}@example.test"
                )),
                read: ReadState::Read,
                star: Star::Unstarred,
                flag: mail_domain::Hue::Red,
                mailbox: MailboxRole::Inbox,
                labels: vec![],
                body: Body::Present { text: None, raw },
                attachments: vec![],
            };
            fetched.push(Fetched {
                remote: RemoteRef::Pop {
                    uidl: format!("p{index}"),
                },
                key: message.key.clone(),
                raw,
                message,
            });
        }
    }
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
            messages: fetched,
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
    .expect("the conversation is written");
    (store, thread, dir)
}

fn now() -> jiff::Timestamp {
    jiff::civil::date(2026, 9, 24)
        .at(12, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp()
}

#[tokio::test]
async fn the_two_page_choices_print_differently_and_both_are_safe() {
    let (store, thread, _dir) = conversation().await;
    let flow = build(
        &crate::ui::fixtures::client(&store),
        Job {
            thread,
            pages: Pages::Flow,
        },
        &jiff::tz::TimeZone::UTC,
        now(),
        mail_logic::when::HourCycle::H23,
    )
    .await
    .unwrap();
    let apart = build(
        &crate::ui::fixtures::client(&store),
        Job {
            thread,
            pages: Pages::PerMessage,
        },
        &jiff::tz::TimeZone::UTC,
        now(),
        mail_logic::when::HourCycle::H23,
    )
    .await
    .unwrap();
    assert_ne!(flow.html, apart.html, "the page choice changed nothing");
    for (name, printed) in [("flow", &flow), ("per message", &apart)] {
        assert_eq!(printed.subject, SUBJECT, "{name}");
        assert!(printed.html.contains(SUBJECT), "{name}: no subject");
        assert!(printed.html.contains("The figures are attached."), "{name}");
        assert!(printed.html.contains("Thanks."), "{name}");
        assert!(
            !printed.html.to_ascii_lowercase().contains("<script"),
            "{name}: a script reached the printout:\n{}",
            printed.html
        );
        assert!(printed.html.contains(CSP), "{name}: the CSP is gone");
    }
}

#[tokio::test]
async fn save_for_printing_writes_beside_what_is_there_and_says_where() {
    let (store, thread, _dir) = conversation().await;
    let into = tempfile::tempdir().unwrap();
    let job = Job {
        thread,
        pages: Pages::Flow,
    };
    let first = save_into(
        &crate::ui::fixtures::client(&store),
        job,
        &Sources::none(),
        into.path(),
        &jiff::tz::TimeZone::UTC,
        now(),
        mail_logic::when::HourCycle::H23,
    )
    .await;
    let second = save_into(
        &crate::ui::fixtures::client(&store),
        job,
        &Sources::none(),
        into.path(),
        &jiff::tz::TimeZone::UTC,
        now(),
        mail_logic::when::HourCycle::H23,
    )
    .await;
    let one = into.path().join(format!("{SUBJECT}.{SAVED_AS}"));
    let two = into.path().join(format!("{SUBJECT} (2).{SAVED_AS}"));
    assert_eq!(first, Ok(one.clone()));
    assert_eq!(second, Ok(two.clone()));
    // The PDF's own text is `pdf_tests.rs`'s; here, only that both are one. Two PDFs of the same
    // document are not byte for byte the same (each file's `/ID` is its own), so no more.
    for path in [&one, &two] {
        let bytes = std::fs::read(path).unwrap();
        assert!(
            bytes.starts_with(b"%PDF-"),
            "{} is not a PDF",
            path.display()
        );
    }
}

#[tokio::test]
async fn a_thread_that_is_gone_says_so_rather_than_saving_nothing() {
    let (store, _dir) = seeded().await;
    let into = tempfile::tempdir().unwrap();
    let job = Job {
        thread: ThreadId::generate(),
        pages: Pages::Flow,
    };
    let said = save_into(
        &crate::ui::fixtures::client(&store),
        job,
        &Sources::none(),
        into.path(),
        &jiff::tz::TimeZone::UTC,
        now(),
        mail_logic::when::HourCycle::H23,
    )
    .await
    .unwrap_err();
    assert!(said.starts_with("Couldn’t save for printing:"), "{said}");
    assert_eq!(std::fs::read_dir(into.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn ctrl_p_with_nothing_open_does_nothing_and_with_a_thread_starts_printing() {
    dispatching();
    let built = work().await;
    let dana = built.dana;
    let scripts = Scripts::default();
    let mut dom = VirtualDom::new(App)
        .with_root_context(crate::ui::fixtures::client(&built.store))
        .with_root_context(built.dirs)
        .with_root_context(scripts.document());
    let seen = crate::ui::fixtures::rebuild_settled(&mut dom).await;
    let shell = ElementId::from_raw(INSIDE_THE_SHELL as usize);

    let before = dioxus_ssr::render(&dom);
    chord(&mut dom, "p", crate::ui::fixtures::PRIMARY, shell);
    assert!(started().is_empty(), "printed with nothing open");
    assert_eq!(
        dioxus_ssr::render(&dom),
        before,
        "⌘P with nothing open changed the window"
    );

    let row = seen.one(
        "aria-label",
        "Open Re: UIDL stability across a UIDVALIDITY change",
    );
    click(&mut dom, row);
    chord(&mut dom, "p", crate::ui::fixtures::PRIMARY, shell);
    assert_eq!(
        started(),
        vec![Job {
            thread: dana,
            pages: Pages::Flow
        }]
    );
}

/// A button standing for the reader's ⋯ row, and the menu it opens.
#[component]
fn Head(thread: ThreadId) -> Element {
    let mut open = use_signal(|| false);
    rsx! {
        ui_components::prelude::Ds { appearance: ui_components::prelude::Appearance::default(), material: ui_components::prelude::Material::Window,
            div { class: "bar-tools",
                ui_components::prelude::Button {
                    label: "Print this conversation",
                    common: ui_components::root::common::Common {
                        aria_label: Some("Print this conversation".to_owned()),
                        ..Default::default()
                    },
                    onclick: move |_| open.set(true),
                }
                if open() {
                    PrintMenu { thread, anchor: None, on_close: move |()| open.set(false) }
                }
            }
        }
    }
}

#[test]
fn each_row_of_the_menu_starts_its_own_job() {
    let thread = ThreadId::generate();
    let cases: &[(&str, PrintChoice, Pages)] = &[
        (
            "Print Conversation…",
            PrintChoice::Print(Pages::Flow),
            Pages::Flow,
        ),
        (
            "Print Each Message Separately…",
            PrintChoice::Print(Pages::PerMessage),
            Pages::PerMessage,
        ),
        ("Save Conversation as PDF…", PrintChoice::Save, Pages::Flow),
    ];
    let rows: Vec<(PrintChoice, &str)> = ROWS.into_iter().flatten().collect();
    assert_eq!(rows.len(), cases.len());
    for ((choice, title), (want_title, want_choice, pages)) in rows.into_iter().zip(cases) {
        assert_eq!(title, *want_title);
        assert_eq!(choice, *want_choice, "{title}");
        assert_eq!(
            job_of(thread, choice),
            Job {
                thread,
                pages: *pages
            },
            "{title}"
        );
    }
    // The rule sits between printing and saving.
    assert_eq!(ROWS[2], None);
}
