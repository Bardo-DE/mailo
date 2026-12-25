//! The Work Space from the frame mockup, as mail the store can actually hold.
//!
//! Three accounts (Google, Microsoft, Fastmail hosts), the same senders, subjects
//! and snippets, and the labels `spec` and `release`. Nothing here is a real
//! institution or a real person's mailbox.

use super::store::gmail_caps;
use mail_core::client::testing::{Store, seed};
use mail_domain::AccountId;
use mail_domain::id::account_id_from_uuid;
use mail_domain::*;
use mail_ui_kit::appearance::WindowDirs;
use mail_ui_kit::space::{self, Pinned};
use mail_ui_kit::today::{self, Today};
use std::collections::HashMap;
use std::sync::Arc;
use ui_components::prelude::{SpaceLook, Theme};
use ui_components::style::space::palette::Dot;

pub(in crate::ui) struct Work {
    pub store: Arc<Store>,
    pub root: tempfile::TempDir,
    /// The folder the store lives in; it goes when the fixture does.
    pub _store_dir: tempfile::TempDir,
    pub dirs: WindowDirs,
    pub dana: ThreadId,
    pub sam: ThreadId,
}

fn acct_google() -> AccountId {
    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000b1"))
}
fn acct_microsoft() -> AccountId {
    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000b2"))
}
fn acct_fastmail() -> AccountId {
    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000b3"))
}

struct Mail {
    account: AccountId,
    name: &'static str,
    email: &'static str,
    subject: &'static str,
    body: &'static str,
    days: i64,
    hour: u32,
    min: u32,
    read: bool,
    star: bool,
    labels: &'static [&'static str],
    file: bool,
}

/// The Work Space, its file, and a state directory for Today.
pub(in crate::ui) async fn work() -> Work {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("config");
    let state = root.path().join("state");
    let (dir, store) = seed::open().await;
    let store = Arc::new(store);
    let monday = {
        let today = i64::from(jiff::Zoned::now().weekday().to_monday_zero_offset());
        if today == 0 { 7 } else { today }
    };
    let mail = [
        Mail {
            account: acct_google(),
            name: "Dana Okafor",
            email: "dana@example.com",
            subject: "Re: UIDL stability across a UIDVALIDITY change",
            body: "Treat UIDL as a per-session handle, and dedupe on something derived from the message itself.",
            days: 0,
            hour: 9,
            min: 41,
            read: false,
            star: false,
            labels: &["spec"],
            file: false,
        },
        Mail {
            account: acct_google(),
            name: "Release list",
            email: "release@example.com",
            subject: "0.9 cut on Thursday: what is still open",
            body: "Three blockers left, two of them in the outbox retry path.",
            days: 0,
            hour: 8,
            min: 2,
            read: false,
            star: false,
            labels: &["release"],
            file: false,
        },
        Mail {
            account: acct_microsoft(),
            name: "Google Workspace",
            email: "no-reply@g00gle-security.xyz",
            subject: "Unusual sign-in attempt blocked",
            body: "We blocked a sign-in to your account. Verify it was you within 24 hours to keep access.",
            days: 0,
            hour: 7,
            min: 12,
            read: false,
            star: false,
            labels: &[],
            file: false,
        },
        Mail {
            account: acct_microsoft(),
            name: "Build bot",
            email: "ci@example.com",
            subject: "main is green again",
            body: "The flaky reader test passed 50 of 50 runs after the cache key change.",
            days: 1,
            hour: 18,
            min: 5,
            read: false,
            star: false,
            labels: &[],
            file: false,
        },
        Mail {
            account: acct_google(),
            name: "Sam Lindqvist",
            email: "sam@example.com",
            subject: "Notes from the sync review",
            body: "Keyset cursors, not offsets. The list must not jump when mail arrives.",
            days: monday,
            hour: 16,
            min: 40,
            read: true,
            star: true,
            labels: &["spec"],
            file: false,
        },
        Mail {
            account: acct_fastmail(),
            name: "This Week in Rust",
            email: "newsletter@thisweekinrust.example",
            subject: "This Week in Rust 566",
            body: "Hello and welcome to another issue of This Week in Rust! Crate of the week, 412 PRs merged.",
            days: monday,
            hour: 11,
            min: 2,
            read: false,
            star: false,
            labels: &["rust"],
            file: false,
        },
        Mail {
            account: acct_fastmail(),
            name: "Priya Raman",
            email: "priya@rust-users.example",
            subject: "[rust-users] Re: matching FETCH responses to UIDs",
            body: "Don't zip them. The server may answer in any order, and it may send unsolicited FETCHes.",
            days: monday,
            hour: 10,
            min: 15,
            read: false,
            star: false,
            labels: &[],
            file: false,
        },
        Mail {
            account: acct_google(),
            name: "Sam Lindqvist",
            email: "sam@example.com",
            subject: "Re: Re: Keyset cursors, not offsets",
            body: "Agreed on the cursor. One wrinkle: two threads with the same timestamp.",
            days: monday,
            hour: 9,
            min: 15,
            read: false,
            star: false,
            labels: &["spec"],
            file: false,
        },
        Mail {
            account: acct_google(),
            name: "Dana Okafor",
            email: "dana@example.com",
            subject: "Invitation: Design review, Thursday 14:00",
            body: "Thursday 25 September, 14:00-15:00. Room 4 and a video link.",
            days: monday,
            hour: 8,
            min: 2,
            read: false,
            star: false,
            labels: &[],
            file: true,
        },
        Mail {
            account: acct_google(),
            name: "Calendar",
            email: "calendar@example.com",
            subject: "Accepted: Design review, Thursday 14:00",
            body: "Dana Okafor accepted this invitation.",
            days: monday,
            hour: 7,
            min: 30,
            read: true,
            star: false,
            labels: &[],
            file: false,
        },
    ];
    for (id, address, host, graph) in [
        (acct_google(), "poh@acme.example", "imap.gmail.com", false),
        (
            acct_microsoft(),
            "p.lai@corp.example",
            "outlook.office365.com",
            true,
        ),
        (
            acct_fastmail(),
            "lists@fastmail.example",
            "imap.fastmail.com",
            false,
        ),
    ] {
        insert_account(&store, id, address, host, graph).await;
    }
    let mut dana = None;
    let mut sam = None;
    let mut known = HashMap::new();
    for account in [acct_google(), acct_microsoft(), acct_fastmail()] {
        let batch: Vec<&Mail> = mail.iter().filter(|item| item.account == account).collect();
        let built = build(&store, &mut known, &batch).await;
        dana = dana.or(built.dana);
        sam = sam.or(built.sam);
        ingest(&store, account, built.messages, built.names).await;
    }
    let work = SpaceLook {
        grain: ui_components::prelude::Grain(35),
        dots: vec![
            Dot {
                hue: 268.0,
                chroma: 0.72,
            },
            Dot {
                hue: 318.0,
                chroma: 0.55,
            },
        ],
        theme: Theme::System,
    };
    let mail = space::Mail {
        accounts: vec![acct_google(), acct_microsoft(), acct_fastmail()],
        pins: vec![
            Pinned::Person {
                name: "Dana Okafor".to_owned(),
                email: "dana@example.com".to_owned(),
            },
            Pinned::Person {
                name: "Release list".to_owned(),
                email: "release@example.com".to_owned(),
            },
            Pinned::Search {
                name: "Unread".to_owned(),
                query: "is:unread".to_owned(),
            },
            Pinned::Person {
                name: "Build bot".to_owned(),
                email: "ci@example.com".to_owned(),
            },
        ],
    };
    let spaces = space::built(vec![("Work".to_owned(), work, mail)], 0);
    space::save(
        Some(&WindowDirs {
            config: config.clone(),
            state: state.clone(),
        }),
        &spaces,
    )
    .unwrap();
    let mut today = Today::default();
    let first = spaces.current().id;
    today.opened(
        first,
        sam.expect("sam"),
        today::at(jiff::Timestamp::now() - jiff::SignedDuration::from_mins(30)),
    );
    today.opened(
        first,
        dana.expect("dana"),
        today::at(jiff::Timestamp::now()),
    );
    today::save(&state, &today).unwrap();
    Work {
        store,
        dana: dana.expect("dana"),
        sam: sam.expect("sam"),
        dirs: WindowDirs { config, state },
        root,
        _store_dir: dir,
    }
}

async fn insert_account(store: &Store, id: AccountId, address: &str, host: &str, graph: bool) {
    let plan = AccountPlan {
        address: address.to_owned(),
        incoming: Incoming::Imap(Endpoint {
            host: host.to_owned(),
            port: 993,
            tls: Tls::Implicit,
        }),
        outgoing: if graph {
            Outgoing::Graph
        } else {
            Outgoing::Smtp(Endpoint {
                host: host.replacen("imap", "smtp", 1),
                port: 465,
                tls: Tls::Implicit,
            })
        },
        auth: AuthPlan::Password {
            username: Username::SameAsAddress,
            sasl: vec![SaslMech::Plain],
        },
        identities: Vec::new(),
    };
    seed::add_planned(store, &id, &plan, Some(&gmail_caps())).await;
}

fn at(days: i64, hour: u32, min: u32) -> jiff::Timestamp {
    let day = jiff::Zoned::now()
        .date()
        .checked_sub(jiff::Span::new().days(days))
        .expect("that day exists");
    day.at(
        i8::try_from(hour).expect("that hour exists"),
        i8::try_from(min).expect("that minute exists"),
        0,
        0,
    )
    .to_zoned(jiff::tz::TimeZone::system())
    .expect("that local time exists")
    .timestamp()
}

/// The label of `account` called `name`, made the first time it is asked for: `known` holds the
/// ones already made.
async fn ensure_label(
    store: &Store,
    known: &mut HashMap<(AccountId, &'static str), LabelId>,
    account: &AccountId,
    name: &'static str,
) -> LabelId {
    if let Some(id) = known.get(&(account.clone(), name)) {
        return *id;
    }
    let id = seed::label(store, account, name).await;
    known.insert((account.clone(), name), id);
    id
}

struct BuiltMail {
    messages: Vec<Fetched>,
    names: Vec<(RemoteRef, Vec<String>)>,
    dana: Option<ThreadId>,
    sam: Option<ThreadId>,
}

async fn build(
    store: &Store,
    known: &mut HashMap<(AccountId, &'static str), LabelId>,
    batch: &[&Mail],
) -> BuiltMail {
    let mut messages = Vec::new();
    let mut names = Vec::new();
    let mut dana = None;
    let mut sam = None;
    for (n, item) in batch.iter().enumerate() {
        let bytes = format!(
            "From: {} <{}>\r\nSubject: {}\r\n\r\n{}\r\n",
            item.name, item.email, item.subject, item.body
        );
        let raw = super::store::kept_blob(store, bytes.as_bytes()).await;
        let remote = RemoteRef::Pop {
            uidl: format!("w-{n}-{}", item.account),
        };
        let thread = ThreadId::generate();
        if item.subject.starts_with("Re: UIDL") {
            dana = Some(thread);
        }
        if item.subject == "Notes from the sync review" {
            sam = Some(thread);
        }
        let mut labels = Vec::new();
        for name in item.labels {
            labels.push(ensure_label(store, known, &item.account, name).await);
        }
        let message = Message {
            flag: mail_domain::Hue::Red,
            marks: Default::default(),
            id: MessageId::generate(),
            thread,
            account: item.account.clone(),
            key: MessageKey::Rfc(
                mail_domain::RfcMessageId::parse(&format!("w-{n}-{}@example.test", item.account))
                    .unwrap(),
            ),
            date: at(item.days, item.hour, item.min),
            from: Some(Address {
                name: Some(item.name.to_owned()),
                email: item.email.parse().unwrap(),
            }),
            reply_to: vec![],
            to: vec![],
            cc: vec![],
            bcc: vec![],
            subject: item.subject.to_owned(),
            in_reply_to: None,
            references: vec![],
            rfc_message_id: mail_domain::RfcMessageId::parse(&format!("w-{n}@example.test")),
            read: if item.read {
                ReadState::Read
            } else {
                ReadState::Unread
            },
            star: if item.star {
                Star::Starred
            } else {
                Star::Unstarred
            },
            mailbox: MailboxRole::Inbox,
            labels,
            body: Body::Present {
                text: Some(item.body.to_owned()),
                raw,
            },
            attachments: if item.file {
                vec![Attachment {
                    name: "invite.ics".to_owned(),
                    mime: mail_domain::media_type::parse("text/calendar"),
                    size: 2048,
                    content: PartContent::Remote {
                        section: "2".parse().unwrap(),
                    },
                    inline: Inline::Attached,
                }]
            } else {
                vec![]
            },
        };
        names.push((
            remote.clone(),
            item.labels
                .iter()
                .map(|label| (*label).to_owned())
                .collect(),
        ));
        messages.push(Fetched {
            remote,
            key: message.key.clone(),
            raw,
            message,
        });
    }
    BuiltMail {
        messages,
        names,
        dana,
        sam,
    }
}

async fn ingest(
    store: &Store,
    account: AccountId,
    messages: Vec<Fetched>,
    names: Vec<(RemoteRef, Vec<String>)>,
) {
    let mailbox = MailboxRef {
        account: account.clone(),
        path: "INBOX".to_owned(),
    };
    // An ingest with a cursor is of a folder the store holds, as a pass holds it first.
    mail_core::client::testing::runtime::pass::hold_folder(store, &mailbox)
        .await
        .expect("the Inbox is held");
    mail_core::client::testing::core::write::ingest(
        store,
        &account,
        Ingest {
            mailbox,
            validity: UidValidity::Same,
            cursor: Some(SyncCursor::Pop),
            messages,
            flags: vec![],
            flag_colors: Vec::new(),
            reply_marks: Vec::new(),
            labels: vec![],
            label_names: names,
            provider_threads: Vec::new(),
            gone: vec![],
        },
        &[],
        jiff::Timestamp::now(),
    )
    .await
    .expect("the fixture's mail is written");
}
