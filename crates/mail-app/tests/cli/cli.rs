//! The CLI against a real store: listing and opening.
//!
//! Driven through `cli::run` rather than by spawning the binary, so the assertions are about what
//! the user sees rather than about process plumbing. The handle has no OAuth client at hand, on
//! purpose (`cli_mail`): an OAuth account stops at the advice on getting one, where a client would
//! open a sign-in and wait.

use crate::store::acct_account;
use jiff::Timestamp;
use mail_app::cli;
use mail_core::Store;
use mail_domain::*;
use std::sync::Arc;

/// `cli::run`, at `now`, with no OAuth client at hand.
async fn exercise(
    store: &Arc<Store>,
    command: &cli::Command,
    now: Timestamp,
) -> Result<String, String> {
    cli::run(&crate::cli_mail::mail_at(store, now), command).await
}

async fn seeded() -> (Arc<Store>, tempfile::TempDir, ThreadId) {
    let (dir, store) = mail_core::fixtures::seed::open().await;
    mail_core::fixtures::seed::add(&store, &acct_account(), "me@example.test").await;

    let mut first = None;
    for (i, subject) in ["lunch on friday", "invoice 2024", "server outage"]
        .iter()
        .enumerate()
    {
        let thread = ThreadId::from_uuid(uuid::Uuid::from_u128(0x7000 + i as u128));
        if first.is_none() {
            first = Some(thread);
        }
        let raw = mail_core::fixtures::seed::put_blob(&store, format!("raw {i}").as_bytes()).await;
        let message = Message {
            id: MessageId::from_uuid(uuid::Uuid::from_u128(0x9000 + i as u128)),
            thread,
            account: acct_account(),
            key: MessageKey::Rfc(
                mail_domain::RfcMessageId::parse(&format!("m{i}@example.test")).unwrap(),
            ),
            date: Timestamp::from_second(1_700_000_000 + i as i64 * 3600).unwrap(),
            from: Some(Address {
                name: Some(format!("Sender {i}")),
                email: format!("s{i}@example.test").parse().unwrap(),
            }),
            reply_to: vec![],
            to: vec![],
            cc: vec![],
            bcc: vec![],
            subject: (*subject).to_owned(),
            in_reply_to: None,
            references: vec![],
            rfc_message_id: mail_domain::RfcMessageId::parse(&format!("m{i}@example.test")),
            read: if i == 0 {
                ReadState::Unread
            } else {
                ReadState::Read
            },
            star: Star::Unstarred,
            flag: mail_domain::Hue::Red,
            mailbox: MailboxRole::Inbox,
            labels: vec![],
            // The second message has headers only, which is the normal mid-sync state and the
            // one a UI most easily gets wrong by showing an empty body as if it were empty.
            body: if i == 1 {
                Body::Absent
            } else {
                Body::Present {
                    text: Some(format!("the body of {subject}")),
                    raw,
                }
            },
            attachments: vec![],
        };
        mail_core::fixtures::in_write!(store, |write| mail_core::write::apply(
            &mut write,
            &acct_account(),
            &Patch {
                id: ChangeId::generate(),
                changes: vec![Change::MessageUpsert(Box::new(message))],
            },
            jiff::Timestamp::now(),
        )
        .await
        .unwrap());
    }
    (Arc::new(store), dir, first.unwrap())
}

fn now() -> jiff::Timestamp {
    Timestamp::from_second(1_800_000_000).unwrap()
}

#[tokio::test]
async fn list_shows_threads_newest_first_and_marks_unread() {
    let (store, _dir, _) = seeded().await;
    let out = exercise(
        &store,
        &cli::Command::List {
            mailbox: MailboxRole::Inbox,
            limit: 20,
        },
        now(),
    )
    .await
    .unwrap();
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 3);
    assert!(lines[0].contains("server outage"), "newest first: {out}");
    assert!(
        lines[2].starts_with('*'),
        "the unread one should be marked: {out}"
    );
}

#[tokio::test]
async fn an_empty_mailbox_says_so_instead_of_printing_nothing() {
    let (store, _dir, _) = seeded().await;
    let out = exercise(
        &store,
        &cli::Command::List {
            mailbox: MailboxRole::Trash,
            limit: 20,
        },
        now(),
    )
    .await
    .unwrap();
    assert!(out.contains("no threads in trash"), "{out}");
}

#[tokio::test]
async fn show_prints_the_body_and_says_what_it_cannot_show() {
    let (store, _dir, first) = seeded().await;
    let out = exercise(&store, &cli::Command::Show { thread: first }, now())
        .await
        .unwrap();
    assert!(out.contains("lunch on friday"));
    assert!(out.contains("the body of lunch on friday"), "{out}");

    // The headers-only thread must say so rather than render as an empty message, which is how
    // a mid-sync state gets mistaken for a blank email.
    let headers_only = ThreadId::from_uuid(uuid::Uuid::from_u128(0x7001));
    let out = exercise(
        &store,
        &cli::Command::Show {
            thread: headers_only,
        },
        now(),
    )
    .await
    .unwrap();
    assert!(out.contains("not fetched yet"), "{out}");

    // A thread that is not there is an error that says so, not a panic.
    let err = exercise(
        &store,
        &cli::Command::Show {
            thread: ThreadId::generate(),
        },
        now(),
    )
    .await
    .expect_err("no such thread");
    assert!(err.starts_with("no such thread"), "{err}");
}

#[tokio::test]
async fn search_goes_through_full_text_and_reports_a_miss() {
    let (store, _dir, _) = seeded().await;
    let hit = exercise(
        &store,
        &cli::Command::Search {
            needle: "outage".to_owned(),
            limit: 20,
        },
        now(),
    )
    .await
    .unwrap();
    assert!(hit.contains("server outage"), "{hit}");

    let miss = exercise(
        &store,
        &cli::Command::Search {
            needle: "nothingmatchesthis".to_owned(),
            limit: 20,
        },
        now(),
    )
    .await
    .unwrap();
    assert!(miss.contains("nothing matches"), "{miss}");
}

#[tokio::test]
async fn status_counts_unread_separately_from_total() {
    let (store, _dir, _) = seeded().await;
    let out = exercise(&store, &cli::Command::Status, now())
        .await
        .unwrap();
    assert!(out.contains("inbox"), "{out}");
    assert!(out.contains("3 total"), "{out}");
    assert!(out.contains("1 unread"), "{out}");
    // Mailboxes with nothing in them are omitted rather than printed as zeroes.
    assert!(!out.contains("spam"), "{out}");
}

#[test]
fn the_parser_understands_the_composing_verbs() {
    let args = |s: &str| -> Vec<String> { s.split(' ').map(str::to_owned).collect() };
    let id = MessageId::generate().to_string();

    assert!(matches!(
        cli::parse(&args(&format!("reply {id}"))).unwrap(),
        cli::Command::Reply {
            scope: ReplyScope::Sender,
            ..
        }
    ));
    // `--all` rather than a second verb: one operation, a wider audience.
    assert!(matches!(
        cli::parse(&args(&format!("reply {id} --all"))).unwrap(),
        cli::Command::Reply {
            scope: ReplyScope::All,
            ..
        }
    ));
    assert!(matches!(
        cli::parse(&args("drafts")).unwrap(),
        cli::Command::Drafts
    ));
    // Mistyped input is explained, never panicked on.
    assert!(cli::parse(&args("send not-a-uuid")).is_err());
    assert!(cli::parse(&args("reply")).is_err());
    assert!(cli::parse(&args(&format!("reply {id} --everyone"))).is_err());
}

/// Manual server configuration: the only way to reach a host the preset table never heard of.
mod manual_setup {
    use super::*;
    use mail_core::account::Receive;
    use mail_domain::presets::{Manual, ManualPop3};
    use mail_logic::account::Setup;

    fn args(s: &str) -> Vec<String> {
        s.split(' ').map(str::to_owned).collect()
    }

    /// What `account add` builds from the servers it is given. The ports default to implicit
    /// TLS, because those are the ones that cannot be downgraded.
    #[test]
    fn account_add_parses_the_servers_it_names() {
        struct Row {
            name: &'static str,
            line: &'static str,
            pop3: bool,
            incoming: (&'static str, u16),
            smtp: (&'static str, u16),
            login: Option<&'static str>,
            yes: bool,
        }
        const CASES: &[Row] = &[
            Row {
                name: "both servers, default ports",
                line: "account add me@example.test --imap imap.example.test --smtp smtp.example.test",
                pop3: false,
                incoming: ("imap.example.test", 993),
                smtp: ("smtp.example.test", 465),
                login: None,
                yes: false,
            },
            Row {
                name: "a port given with each host",
                line: "account add me@example.test --imap imap.example.test:1993 --smtp smtp.example.test:1465",
                pop3: false,
                incoming: ("imap.example.test", 1993),
                smtp: ("smtp.example.test", 1465),
                login: None,
                yes: false,
            },
            Row {
                name: "a login name that is not the address",
                line: "account add me@example.test --imap i.example.test --smtp s.example.test --login mylogin",
                pop3: false,
                incoming: ("i.example.test", 993),
                smtp: ("s.example.test", 465),
                login: Some("mylogin"),
                yes: false,
            },
            Row {
                name: "a server that offers only POP3",
                line: "account add s1234567@example.edu --pop3 pop.example.edu --smtp smtp.example.edu --login s1234567",
                pop3: true,
                incoming: ("pop.example.edu", 995),
                smtp: ("smtp.example.edu", 465),
                login: Some("s1234567"),
                yes: false,
            },
            Row {
                name: "--yes beside the servers",
                line: "account add me@example.test --imap i.example.test --smtp s.example.test --yes",
                pop3: false,
                incoming: ("i.example.test", 993),
                smtp: ("s.example.test", 465),
                login: None,
                yes: true,
            },
        ];
        for row in CASES {
            let (smtp_host, smtp_port) = (row.smtp.0.to_owned(), row.smtp.1);
            let login = row.login.map(str::to_owned);
            let manual = if row.pop3 {
                Setup::Pop3(ManualPop3 {
                    pop3: mail_domain::Endpoint {
                        host: row.incoming.0.to_owned(),
                        port: row.incoming.1,
                        tls: mail_domain::Tls::Implicit,
                    },
                    smtp: mail_domain::Endpoint {
                        host: smtp_host,
                        port: smtp_port,
                        tls: mail_domain::Tls::Implicit,
                    },
                    login,
                })
            } else {
                Setup::Imap(Manual {
                    imap: mail_domain::Endpoint {
                        host: row.incoming.0.to_owned(),
                        port: row.incoming.1,
                        tls: mail_domain::Tls::Implicit,
                    },
                    smtp: mail_domain::Endpoint {
                        host: smtp_host,
                        port: smtp_port,
                        tls: mail_domain::Tls::Implicit,
                    },
                    login,
                })
            };
            let want = cli::Command::AccountAdd {
                address: row.line.split(' ').nth(2).unwrap().to_owned(),
                manual: Some(manual),
                microsoft: false,
                graph: false,
                receive: Receive::Imap,
                consent: if row.yes {
                    cli::Consent::Given
                } else {
                    cli::Consent::Ask
                },
            };
            assert_eq!(cli::parse(&args(row.line)), Ok(want), "{}", row.name);
        }
    }

    /// A configuration that is half there, contradicts itself, or carries a flag nobody knows is
    /// refused with the sentence that says why. Every parse error ends with the whole usage text,
    /// so checking for a flag name alone would pass whatever the sentence said.
    #[test]
    fn account_add_refuses_and_says_why() {
        const CASES: &[(&str, &str, &str)] = &[
            // Defaulting the missing half to a hostname derived from the domain is how mail goes
            // to a server the user never named.
            (
                "half a configuration",
                "account add me@example.test --imap imap.example.test",
                "manual setup needs --smtp and one of --imap or --pop3",
            ),
            (
                "a port that is not a number",
                "account add me@example.test --imap imap.example.test:notaport --smtp s.example.test",
                "\"notaport\" is not a port number",
            ),
            (
                "an unknown option",
                "account add me@example.test --imap i.example.test --smtp s.example.test --tls no",
                "unknown option \"--tls\"",
            ),
            // Two incoming servers is two sources of truth for one mailbox.
            (
                "IMAP and POP3 together",
                "account add me@example.test --imap i.example.test --pop3 p.example.test --smtp s.example.test",
                "an account reads mail over IMAP or over POP3, not both; pick one",
            ),
            // Graph is Microsoft's.
            (
                "--send graph without --microsoft",
                "account add me@gmail.com --send graph",
                "--send is for a Microsoft 365 account; add --microsoft",
            ),
            (
                "a third way to send",
                "account add me@x.example --microsoft --send carrier-pigeon",
                "--send takes smtp or graph, not Some(\"carrier-pigeon\")",
            ),
            (
                "--receive graph without --microsoft",
                "account add me@gmail.com --receive graph",
                "--receive is for a Microsoft 365 account; add --microsoft",
            ),
            // The one token is Graph's; SMTP would have nothing to sign in with.
            (
                "--receive graph with --send smtp",
                "account add me@yourcompany.example --microsoft --receive graph --send smtp",
                "--receive graph sends through Graph too; drop --send smtp",
            ),
            // Both name the servers. Silently letting one win is how an account ends up pointed
            // somewhere the user did not intend.
            (
                "--microsoft beside manual servers",
                "account add me@x.example --microsoft --imap i.example --smtp s.example",
                "--microsoft already knows the servers; drop the other options",
            ),
            // One JMAP server does both jobs; naming another is a mistake, not a preference.
            (
                "--jmap beside --smtp",
                "account add me@example.test --jmap https://j.example.test/ --smtp s.example.test",
                "--jmap names the one server that both receives and sends; \"--smtp\" does",
            ),
            (
                "--jmap with a host instead of a URL",
                "account add me@example.test --jmap jmap.example.test",
                "--jmap takes the session URL, e.g. https://jmap.example.com/.well-known/jmap,",
            ),
        ];
        for (name, line, said) in CASES {
            let err = cli::parse(&args(line)).expect_err(name);
            assert!(err.starts_with(said), "{name}: {err}");
        }
    }

    #[tokio::test]
    async fn a_domain_with_no_preset_says_how_to_configure_it() {
        // Parsing succeeds; the explanation comes from `account::add`, which needs a store.
        let (store, _dir, _thread) = seeded().await;
        let command = cli::parse(&args("account add me@nowhere.example")).unwrap();
        let err = exercise(&store, &command, now())
            .await
            .expect_err("no preset");
        assert!(
            err.contains("--imap"),
            "the error must show the way out: {err}"
        );
        assert!(err.contains("--smtp"), "{err}");
    }

    #[tokio::test]
    async fn a_pop3_account_is_stored_keeping_mail_on_the_server() {
        let (store, _dir, _thread) = seeded().await;
        let command = cli::parse(&args(
            "account add someone@example.edu --pop3 pop.example.edu:1995 --smtp smtp.example.edu",
        ))
        .unwrap();
        #[expect(
            clippy::let_underscore_must_use,
            reason = "what the command says is not read here; the assertions look at the store"
        )]
        let _ = exercise(&store, &command, now()).await;

        let plan: AccountPlan = crate::cli_mail::plan_of(&store, "someone@example.edu")
            .await
            .expect("the account was stored");
        match plan.incoming {
            Incoming::Pop3 {
                endpoint: Endpoint { host, port, tls },
                leave,
            } => {
                assert_eq!((host.as_str(), port), ("pop.example.edu", 1995));
                assert_eq!(tls, Tls::Implicit);
                // Delete-after-fetch would make this client the only copy of the mail.
                assert_eq!(leave, LeaveOnServer::Keep);
            }
            other => panic!("expected POP3, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_manual_account_is_stored_as_imap_with_implicit_tls() {
        let (store, _dir, _thread) = seeded().await;
        let command = cli::parse(&args(
            "account add someone@nowhere.example --imap imap.nowhere.example --smtp smtp.nowhere.example",
        ))
        .unwrap();
        // No MAILO_PASSWORD in the environment, so this reports what is still needed rather
        // than failing — what matters here is the plan it wrote.
        #[expect(
            clippy::let_underscore_must_use,
            reason = "what the command says is not read here; the assertions look at the store"
        )]
        let _ = exercise(&store, &command, now()).await;

        let plan: AccountPlan = crate::cli_mail::plan_of(&store, "someone@nowhere.example")
            .await
            .expect("the account was stored");
        match plan.incoming {
            Incoming::Imap(Endpoint { host, port, tls }) => {
                assert_eq!(host, "imap.nowhere.example");
                assert_eq!(port, 993);
                // Never StartTls and never Plaintext: an opportunistic upgrade is strippable.
                assert_eq!(tls, Tls::Implicit);
            }
            other => panic!("expected IMAP, got {other:?}"),
        }
        assert!(
            matches!(plan.auth, AuthPlan::Password { .. }),
            "a manually configured account is a password account: {:?}",
            plan.auth
        );
    }
}

/// Microsoft 365, which the address alone usually cannot reveal.
mod microsoft {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn a_custom_tenant_domain_needs_to_be_told() {
        // The common case, and the one nothing can infer: a work mailbox on the company's own
        // domain. Guessing would mean autodiscover, and guessing wrong points the client at a
        // host the user never named.
        assert!(mail_accounts::discover::known("me@yourcompany.example", now()).is_none());

        let parsed = cli::parse(&args("account add me@yourcompany.example --microsoft")).unwrap();
        match parsed {
            cli::Command::AccountAdd {
                microsoft, manual, ..
            } => {
                assert!(microsoft);
                assert!(manual.is_none(), "--microsoft supplies the servers itself");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_tenant_without_smtp_sends_through_graph() {
        let parsed = cli::parse(&args(
            "account add me@yourcompany.example --microsoft --send graph",
        ))
        .unwrap();
        match parsed {
            cli::Command::AccountAdd {
                microsoft, graph, ..
            } => assert!(microsoft && graph),
            other => panic!("{other:?}"),
        }
        // Named, the way it sends keeps IMAP for reading.
        assert!(matches!(
            cli::parse(&args(
                "account add me@yourcompany.example --microsoft --send graph",
            ))
            .unwrap(),
            cli::Command::AccountAdd {
                receive: mail_core::account::Receive::Imap,
                ..
            }
        ));
        let smtp = cli::parse(&args(
            "account add me@yourcompany.example --microsoft --send smtp",
        ))
        .unwrap();
        assert!(matches!(
            smtp,
            cli::Command::AccountAdd {
                graph: false,
                receive: mail_core::account::Receive::Imap,
                ..
            }
        ));
    }

    #[test]
    fn a_tenant_without_imap_reads_and_sends_through_graph() {
        let parsed = cli::parse(&args(
            "account add me@yourcompany.example --microsoft --receive graph",
        ))
        .unwrap();
        assert!(matches!(
            parsed,
            cli::Command::AccountAdd {
                microsoft: true,
                graph: true,
                receive: mail_core::account::Receive::Graph,
                ..
            }
        ));
        // Graph is the default for a work or school account, as Thunderbird and Evolution set
        // Microsoft 365 up; IMAP is asked for by name.
        let plain = cli::parse(&args("account add me@yourcompany.example --microsoft")).unwrap();
        assert!(matches!(
            plain,
            cli::Command::AccountAdd {
                microsoft: true,
                graph: false,
                receive: mail_core::account::Receive::Usual,
                ..
            }
        ));
        let imap = cli::parse(&args(
            "account add me@yourcompany.example --microsoft --receive imap",
        ))
        .unwrap();
        assert!(matches!(
            imap,
            cli::Command::AccountAdd {
                graph: false,
                receive: mail_core::account::Receive::Imap,
                ..
            }
        ));
    }

    #[tokio::test]
    async fn a_graph_account_is_stored_sending_through_graph() {
        let (store, _dir, _thread) = seeded().await;
        let command = cli::parse(&args(
            "account add me@yourcompany.example --microsoft --send graph",
        ))
        .unwrap();
        // No client at hand (the handle's registry is empty on purpose) and none in the
        // environment, so this stops at "needs a client id", after the plan is written; the
        // advice it prints must reproduce the flag.
        let out = exercise(&store, &command, now()).await.unwrap();
        assert!(out.contains("--microsoft --send graph"), "{out}");
        let plan: AccountPlan = crate::cli_mail::plan_of(&store, "me@yourcompany.example")
            .await
            .expect("the account was stored");
        assert_eq!(plan.outgoing, Outgoing::Graph);
    }

    #[test]
    fn the_preset_asks_for_both_protocols_and_a_refresh_token() {
        // One scope per protocol: Microsoft grants IMAP and SMTP separately, and asking only for
        // the first produces an account that syncs and cannot send. Without offline_access the
        // account stops working an hour after it is added.
        let preset = mail_domain::presets::microsoft_preset("me@yourcompany.example", now());
        let AuthPlan::OAuth { scopes, .. } = &preset.plan.auth else {
            panic!("microsoft is an OAuth account");
        };
        assert!(
            scopes.iter().any(|s| s.contains("IMAP.AccessAsUser.All")),
            "{scopes:?}"
        );
        assert!(scopes.iter().any(|s| s.contains("SMTP.Send")), "{scopes:?}");
        assert!(scopes.iter().any(|s| s == "offline_access"), "{scopes:?}");
    }

    #[test]
    fn submission_uses_starttls_on_587_not_implicit_tls_on_465() {
        // The one place Microsoft's shape differs from Gmail's. Exchange Online does not offer
        // implicit TLS on 465 for SMTP AUTH, and the upgrade is required rather than
        // opportunistic — a failure to upgrade aborts instead of sending a bearer token in
        // cleartext.
        let preset = mail_domain::presets::microsoft_preset("me@yourcompany.example", now());
        match preset.plan.outgoing {
            Outgoing::Smtp(Endpoint { host, port, tls }) => {
                assert_eq!(host, "smtp.office365.com");
                assert_eq!(port, 587);
                assert_eq!(tls, Tls::StartTlsRequired);
            }
            Outgoing::Graph | Outgoing::Jmap | Outgoing::Nowhere => {
                panic!("SMTP unless --send graph says otherwise")
            }
        }
    }

    #[test]
    fn the_folder_roles_are_left_for_the_server_to_say() {
        // Exchange Online localises folder names per mailbox. Guessing "Sent Items" files mail
        // into a folder that may not exist; `refresh_caps` fills these in from LIST (SPECIAL-USE).
        let preset = mail_domain::presets::microsoft_preset("me@yourcompany.example", now());
        assert!(
            preset.expected_caps.folders.0.is_empty(),
            "a folder name was guessed: {:?}",
            preset.expected_caps.folders
        );
    }
}

#[tokio::test]
async fn the_suggested_rerun_reproduces_the_account_it_describes() {
    // Advice that does not work when followed is worse than none. The address alone does not
    // identify a Microsoft tenant on a custom domain — `--microsoft` is exactly the information
    // the preset table lacks — so a re-run without it finds no preset at all.
    let (store, _dir, _thread) = seeded().await;
    let command = cli::parse(
        &"account add me@yourcompany.example --microsoft"
            .split(' ')
            .map(str::to_owned)
            .collect::<Vec<_>>(),
    )
    .unwrap();
    let out = exercise(&store, &command, now())
        .await
        .expect("an OAuth account is added");

    let line = out
        .lines()
        .find(|l| l.contains("MAILO_OAUTH_CLIENT_ID"))
        .expect("the re-run is suggested");
    assert!(
        line.contains("--microsoft"),
        "following this would fail to find a preset: {line}"
    );

    // And what it suggests actually parses back to the same account.
    let suggested: Vec<String> = line
        .split_whitespace()
        .skip_while(|w| !w.starts_with("mailo"))
        .skip(1)
        .map(str::to_owned)
        .collect();
    match cli::parse(&suggested).expect("the suggestion parses") {
        cli::Command::AccountAdd {
            address, microsoft, ..
        } => {
            assert_eq!(address, "me@yourcompany.example");
            assert!(microsoft);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn discard_is_parsed_and_needs_an_id() {
    let parse =
        |args: &[&str]| cli::parse(&args.iter().map(|s| (*s).to_string()).collect::<Vec<_>>());
    let id = uuid::Uuid::new_v4();
    assert_eq!(
        parse(&["discard", &id.to_string()]).unwrap(),
        cli::Command::Discard {
            draft: DraftId::from_uuid(id)
        }
    );
    assert!(parse(&["discard"]).is_err(), "no id is not a discard");
    assert!(parse(&["discard", "not-a-uuid"]).is_err());
}

/// `mailo forward`, and the recipients it insists on.
mod forwarding {
    use super::*;

    fn parse(args: &[&str]) -> Result<cli::Command, String> {
        cli::parse(&args.iter().map(|s| (*s).to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn a_forward_needs_somewhere_to_go() {
        // A forward has no recipients of its own, and the CLI has no command that adds one to an
        // existing draft — so a forward without `--to` would leave a draft that cannot be sent
        // and cannot be repaired.
        let id = uuid::Uuid::new_v4().to_string();
        // The message it names is the one asked for.
        let err = parse(&["forward", &id]).unwrap_err();
        assert!(
            err.starts_with(&format!(
                "forward needs recipients: mailo forward {id} --to someone@example.com"
            )),
            "{err}"
        );
        assert!(
            parse(&["forward", &id, "--to"]).is_err(),
            "no address after --to"
        );
        assert!(
            parse(&["forward", &id, "--to", ""]).is_err(),
            "an empty list"
        );
        assert!(parse(&["forward"]).is_err(), "no message id at all");
    }

    #[test]
    fn recipients_are_parsed_the_way_the_composer_parses_them() {
        let id = uuid::Uuid::new_v4();
        let cmd = parse(&[
            "forward",
            &id.to_string(),
            "--to",
            "Bea <bea@example.test>, cara@example.test",
        ])
        .unwrap();
        match cmd {
            cli::Command::Forward {
                message,
                to,
                body,
                carry,
            } => {
                assert_eq!(message, MessageId::from_uuid(id));
                assert_eq!(
                    carry,
                    mail_core::compose::Carry::Inline,
                    "inline unless asked"
                );
                assert_eq!(
                    to.iter().map(|a| a.email.as_str()).collect::<Vec<_>>(),
                    vec!["bea@example.test", "cara@example.test"]
                );
                assert_eq!(to[0].name.as_deref(), Some("Bea"), "display names survive");
                assert!(body.is_empty(), "the body comes from stdin, not the parser");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn attached_asks_for_the_message_itself() {
        let id = uuid::Uuid::new_v4().to_string();
        match parse(&["forward", &id, "--to", "bea@example.test", "--attached"]).unwrap() {
            cli::Command::Forward { carry, .. } => {
                assert_eq!(carry, mail_core::compose::Carry::Attached);
            }
            other => panic!("{other:?}"),
        }
        assert!(
            parse(&["forward", &id, "--to", "bea@example.test", "--attach"]).is_err(),
            "a misspelling is not quietly an inline forward"
        );
        assert!(
            parse(&[
                "forward",
                &id,
                "--to",
                "bea@example.test",
                "--attached",
                "extra"
            ])
            .is_err()
        );
    }

    #[test]
    fn a_mistyped_recipient_is_refused_rather_than_carried_into_a_draft() {
        let id = uuid::Uuid::new_v4().to_string();
        assert!(parse(&["forward", &id, "--to", "not-an-address"]).is_err());
    }
}

/// `compose`: a new message from the command line.
mod composing {
    use super::*;

    fn parse(args: &[&str]) -> Result<cli::Command, String> {
        cli::parse(&args.iter().map(|s| (*s).to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn a_new_message_needs_somewhere_to_go() {
        // The same dead end `forward` has: no command adds a recipient to an existing draft,
        // so a `compose` without `--to` would leave one that can never be sent.
        let err = parse(&["compose"]).unwrap_err();
        assert!(
            err.starts_with("compose needs recipients: mailo compose --to someone@example.com"),
            "{err}"
        );
        assert!(
            parse(&["compose", "--to"]).is_err(),
            "no address after --to"
        );
        assert!(parse(&["compose", "--to", ""]).is_err(), "an empty list");
    }

    #[test]
    fn the_options_may_come_in_any_order() {
        // A flag loop rather than fixed positions, so this is the property worth pinning: three
        // options, two optional, and no opinion about the order someone types them in.
        let one = parse(&[
            "compose",
            "--to",
            "kim@elsewhere.test",
            "--subject",
            "dinner",
            "--from",
            "me@example.test",
        ])
        .expect("all three, one order");
        let other = parse(&[
            "compose",
            "--from",
            "me@example.test",
            "--subject",
            "dinner",
            "--to",
            "kim@elsewhere.test",
        ])
        .expect("all three, another order");
        assert_eq!(one, other);

        match one {
            cli::Command::Compose {
                from,
                to,
                subject,
                body,
                ..
            } => {
                assert_eq!(from.as_deref(), Some("me@example.test"));
                assert_eq!(to.len(), 1);
                assert_eq!(to[0].email, "kim@elsewhere.test");
                assert_eq!(subject, "dinner");
                // Read by the caller, which owns stdin; parsing stays pure.
                assert!(body.is_empty());
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_sender_and_the_subject_are_both_optional() {
        let parsed = parse(&["compose", "--to", "kim@elsewhere.test"]).expect("just recipients");
        match parsed {
            cli::Command::Compose { from, subject, .. } => {
                // `None`, not a guess: with one account `compose` picks it, and with several it
                // asks rather than sending from the wrong address.
                assert_eq!(from, None);
                assert!(subject.is_empty());
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_option_nobody_recognises_is_refused_rather_than_ignored() {
        let err = parse(&[
            "compose",
            "--to",
            "kim@elsewhere.test",
            "--priority",
            "high",
        ])
        .unwrap_err();
        assert!(err.starts_with("unknown option \"--priority\""), "{err}");
    }

    /// The flags that ask for a receipt, OpenPGP or S/MIME. A receipt can be asked for in either
    /// word order, since a flag refused for its word order is a flag nobody finds.
    #[test]
    fn compose_flags_set_what_they_say() {
        use ReceiptRequest::{Requested, Unrequested};
        type Case = (
            &'static str,
            &'static [&'static str],
            ReceiptRequest,
            Option<Mode>,
            Option<Mode>,
        );
        const CASES: &[Case] = &[
            ("nothing asked", &[], Unrequested, None, None),
            (
                "--request-receipt",
                &["--request-receipt"],
                Requested,
                None,
                None,
            ),
            (
                "--receipt-request",
                &["--receipt-request"],
                Requested,
                None,
                None,
            ),
            ("--sign", &["--sign"], Unrequested, Some(Mode::Sign), None),
            (
                "--encrypt",
                &["--encrypt"],
                Unrequested,
                Some(Mode::Encrypt),
                None,
            ),
            (
                "--encrypt --sign",
                &["--encrypt", "--sign"],
                Unrequested,
                Some(Mode::SignAndEncrypt),
                None,
            ),
            (
                "--sign --smime",
                &["--sign", "--smime"],
                Unrequested,
                None,
                Some(Mode::Sign),
            ),
            (
                "--encrypt --smime",
                &["--encrypt", "--smime"],
                Unrequested,
                None,
                Some(Mode::Encrypt),
            ),
            (
                "--smime --sign --encrypt",
                &["--smime", "--sign", "--encrypt"],
                Unrequested,
                None,
                Some(Mode::SignAndEncrypt),
            ),
        ];
        for (name, flags, want_receipt, want_openpgp, want_smime) in CASES {
            let mut words = vec!["compose", "--to", "bea@example.test"];
            words.extend_from_slice(flags);
            match parse(&words).unwrap() {
                cli::Command::Compose {
                    receipt,
                    openpgp,
                    smime,
                    ..
                } => assert_eq!(
                    (receipt, openpgp, smime),
                    (*want_receipt, *want_openpgp, *want_smime),
                    "{name}"
                ),
                other => panic!("{name}: {other:?}"),
            }
        }
        // S/MIME says how to sign or encrypt; on its own it asks for nothing.
        let alone = parse(&["compose", "--to", "bea@example.test", "--smime"]).unwrap_err();
        assert!(
            alone.starts_with("--smime says how to --sign or --encrypt; give one of them too"),
            "{alone}"
        );
    }
}

/// `account add <address> --jmap [URL]`.
mod jmap_setup {
    use super::*;

    fn args(s: &str) -> Vec<String> {
        s.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn a_session_url_names_a_jmap_server_and_none_asks_for_discovery() {
        let named = cli::parse(&args(
            "account add me@example.test --jmap https://jmap.example.test/.well-known/jmap --login me",
        ))
        .unwrap();
        assert!(matches!(
            named,
            cli::Command::AccountAdd {
                manual: Some(mail_logic::account::Setup::Jmap { session: Some(ref s), login: Some(ref l), auth: HttpAuth::Basic }),
                ..
            } if s == "https://jmap.example.test/.well-known/jmap" && l == "me"
        ));
        let bare = cli::parse(&args("account add me@example.test --jmap --yes")).unwrap();
        assert!(matches!(
            bare,
            cli::Command::AccountAdd {
                manual: Some(mail_logic::account::Setup::Jmap { session: None, .. }),
                ..
            }
        ));
    }

    #[tokio::test]
    async fn a_jmap_account_is_stored_reading_and_sending_through_its_session() {
        let (store, _dir, _thread) = seeded().await;
        let command = cli::parse(&args(
            "account add someone@example.test --jmap https://jmap.example.test/.well-known/jmap",
        ))
        .unwrap();
        let said = exercise(&store, &command, now()).await.unwrap();
        assert!(said.contains("someone@example.test"), "{said}");
        let plan: AccountPlan = crate::cli_mail::plan_of(&store, "someone@example.test")
            .await
            .expect("the account was stored");
        assert!(matches!(
            plan.incoming,
            Incoming::Jmap { ref session, .. } if session.as_str() == "https://jmap.example.test/.well-known/jmap"
        ));
        assert_eq!(plan.outgoing, Outgoing::Jmap);
    }
}
