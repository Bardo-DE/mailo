use mail_core::client::testing::{SqliteStore, Store};
use mail_domain::AccountId;
use mail_domain::id::account_id_from_uuid;
use mail_domain::*;
use std::sync::Arc;

/// `account` sending as `email` under `identity`: the default identity a fixture's account is
/// stored without.
pub(in crate::ui) fn identify(
    store: &SqliteStore,
    identity: IdentityId,
    account: AccountId,
    email: &str,
) {
    mail_core::client::testing::seed::seed_identity_for(store, identity, account, email, None);
}

pub(in crate::ui) fn acct_account() -> AccountId {
    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000a1"))
}

/// A store with one account, one message and one draft, so the panes have something to draw.
/// What was actually observed against the user's Gmail account.
pub(in crate::ui) fn gmail_caps() -> AccountCaps {
    AccountCaps {
        labels: ServerLabels::Supported,
        threads: ServerThreads::Jwz,
        watch: WatchMode::Idle,
        archive: ArchiveMeans::DropInbox,
        folders: FolderRoles::default(),
        condstore: Condstore::Supported,
        move_ext: MoveExt::Supported,
        expunge: ExpungeMeans::Forbidden,
        top: Supported::Absent,
        pipelining: Supported::Yes,
        connections: ConnectionBudget::default(),
        observed_at: jiff::Timestamp::now(),
    }
}

pub(in crate::ui) fn seeded() -> (Arc<SqliteStore>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(SqliteStore::in_memory(dir.path()).unwrap());
    let identity = IdentityId::generate();
    {
        mail_core::client::testing::seed::seed_account(&store, acct_account(), "me@example.test");
        identify(&store, identity, acct_account(), "me@example.test");
        // Capabilities, because `account add` always writes them and a fixture without them is a
        // state the application cannot reach. Gmail's own: archiving means dropping the inbox
        // label, and labels are the server's. This is what decides whether an operation performed
        // in the window has a server half at all.
        mail_core::client::testing::seed::seed_caps(
            &store,
            acct_account(),
            &gmail_caps(),
            jiff::Timestamp::now(),
        )
        .unwrap();
    }

    let raw = store
        .blobs()
        .put(b"From: ada@example.test\r\nSubject: hi\r\n\r\nbody\r\n")
        .unwrap();
    let message = Message {
        id: MessageId::generate(),
        thread: ThreadId::generate(),
        account: acct_account(),
        key: MessageKey::Rfc(mail_domain::RfcMessageId::parse("m1@example.test").unwrap()),
        date: jiff::Timestamp::now(),
        from: Some(Address {
            name: Some("Ada".to_owned()),
            email: "ada@example.test".parse().unwrap(),
        }),
        reply_to: vec![],
        to: vec![],
        cc: vec![],
        bcc: vec![],
        subject: "hi".to_owned(),
        in_reply_to: None,
        references: vec![],
        rfc_message_id: mail_domain::RfcMessageId::parse("m1@example.test"),
        read: ReadState::Unread,
        star: Star::Unstarred,
        flag: mail_domain::Hue::Red,
        mailbox: MailboxRole::Inbox,
        labels: vec![],
        body: Body::Present {
            text: Some("body".to_owned()),
            raw,
        },
        attachments: vec![],
    };
    store
        .ingest(
            acct_account(),
            Ingest {
                mailbox: MailboxRef {
                    account: acct_account(),
                    path: "INBOX".to_owned(),
                },
                validity: UidValidity::Same,
                cursor: Some(SyncCursor::Pop),
                messages: vec![Fetched {
                    remote: RemoteRef::Pop {
                        uidl: "u1".to_owned(),
                    },
                    key: message.key.clone(),
                    raw,
                    message,
                }],
                flags: vec![],
                flag_colors: Vec::new(),
                labels: vec![],
                label_names: Vec::new(),
                provider_threads: Vec::new(),
                gone: vec![],
            },
            jiff::Timestamp::now(),
        )
        .unwrap();

    store
        .apply(
            acct_account(),
            &Patch {
                id: ChangeId::generate(),
                changes: vec![Change::DraftUpsert(Box::new(Draft {
                    id: DraftId::generate(),
                    account: acct_account(),
                    identity,
                    to: vec![Address {
                        name: None,
                        email: "ada@example.test".parse().unwrap(),
                    }],
                    cc: vec![],
                    bcc: vec![],
                    subject: "Re: hi".to_owned(),
                    in_reply_to: None,
                    forward_of: None,
                    text: "typing".to_owned(),
                    html: None,
                    attachments: vec![],
                    receipt: ReceiptRequest::Unrequested,
                    openpgp: None,
                    smime: None,
                    priority: mail_domain::Priority::Normal,
                    delivery: mail_domain::DeliveryReport::Unrequested,
                    automatic: false,
                    state: SendState::Editing,
                    updated: jiff::Timestamp::now(),
                }))],
            },
            jiff::Timestamp::now(),
        )
        .unwrap();
    (store, dir)
}

/// A mailbox shaped like a real one, for looking at the layout rather than exercising it.
///
/// The fixture above holds one message from "Ada" with the subject "hi", which is a size
/// nothing can be wrong at. Real mail has long subjects, long display names, CJK text that
/// has no spaces to break at, and enough rows to fill the pane.
pub(in crate::ui) fn realistic() -> (Arc<SqliteStore>, tempfile::TempDir) {
    let (store, dir) = seeded();
    // An account as a program could have written it, with a server to tell: what decides whether
    // an operation has a server half is the account's plan and its capabilities together.
    let plan = AccountPlan {
        address: "me@example.test".to_owned(),
        incoming: Incoming::Imap(Endpoint {
            host: "imap.example.test".to_owned(),
            port: 993,
            tls: Tls::Implicit,
        }),
        outgoing: Outgoing::Smtp(Endpoint {
            host: "smtp.example.test".to_owned(),
            port: 465,
            tls: Tls::Implicit,
        }),
        auth: AuthPlan::Password {
            username: Username::SameAsAddress,
            sasl: vec![SaslMech::Plain],
        },
        identities: Vec::new(),
    };
    mail_core::client::testing::seed::seed_account_plan(
        &store,
        acct_account(),
        "me@example.test",
        &plan,
        None,
    );
    let rows: [(&str, &str, &str, bool); 6] = [
        (
            "校園資訊網路中心",
            "noreply@example.edu",
            "【重要】校園郵件信箱系統維護通知：本週六 02:00 至 06:00 暫停服務",
            false,
        ),
        (
            "GitHub",
            "notifications@github.test",
            "[rust-lang/rust] Re: Tracking issue for `let`-chains stabilisation (#53667)",
            false,
        ),
        (
            "Dr. Wolfgang Amadeus Pemberton-Featherstonehaugh",
            "w.pemberton@example.test",
            "Re: Re: Re: Fwd: supervision meeting — moved to Thursday",
            true,
        ),
        ("Mum", "mum@example.test", "dinner?", false),
        (
            "Stripe",
            "receipts@stripe.test",
            "Your receipt from Anthropic, PBC #2847-1932",
            true,
        ),
        (
            "arXiv cs.PL",
            "no-reply@arxiv.test",
            "New submissions in cs.PL: 14 papers",
            true,
        ),
    ];
    for (n, (name, email, subject, read)) in rows.iter().enumerate() {
        // Real bytes for the first one, so the reader has an HTML part to sanitize and
        // draw rather than falling back to text for every message in the fixture.
        let bytes = if n == 1 {
            format!(
                "From: {name} <{email}>\r\nSubject: {subject}\r\nMIME-Version: 1.0\r\n\
                 Content-Type: text/html; charset=utf-8\r\n\r\n\
                 <h2>Tracking issue for <code>let</code>-chains</h2>\
                 <p>There are <b>3</b> new comments on this issue.</p>\
                 <blockquote>Stabilisation report is up; please review.</blockquote>\
                 <p><a href=\"https://example.test/issues/53667\">View it on GitHub</a></p>\r\n"
            )
            .into_bytes()
        } else if n == 4 {
            // A receipt with a tracking pixel, which is what a receipt actually is. This is
            // the one message in the fixture that has something to load.
            format!(
                "From: {name} <{email}>\r\nSubject: {subject}\r\nMIME-Version: 1.0\r\n\
                 Content-Type: text/html; charset=utf-8\r\n\r\n\
                 <p>Thanks for your payment.</p>\
                 <img src=\"https://track.stripe.test/open/2847-1932.gif\" width=\"1\" \
                 height=\"1\">\r\n"
            )
            .into_bytes()
        } else {
            subject.as_bytes().to_vec()
        };
        let raw = store.blobs().put(&bytes).unwrap();
        let message = Message {
            id: MessageId::generate(),
            thread: ThreadId::generate(),
            account: acct_account(),
            key: MessageKey::Rfc(
                mail_domain::RfcMessageId::parse(&format!("real{n}@example.test")).unwrap(),
            ),
            // Spread over days, so the date column has more than one shape in it.
            date: jiff::Timestamp::now() - jiff::SignedDuration::from_hours(n as i64 * 19),
            from: Some(Address {
                name: Some((*name).to_owned()),
                email: email.parse().unwrap(),
            }),
            reply_to: vec![],
            to: vec![],
            cc: vec![],
            bcc: vec![],
            subject: (*subject).to_owned(),
            in_reply_to: None,
            references: vec![],
            rfc_message_id: mail_domain::RfcMessageId::parse(&format!("real{n}@example.test")),
            read: if *read {
                ReadState::Read
            } else {
                ReadState::Unread
            },
            star: Star::Unstarred,
            flag: mail_domain::Hue::Red,
            mailbox: MailboxRole::Inbox,
            labels: vec![],
            body: Body::Present {
                text: Some((*subject).to_owned()),
                raw,
            },
            attachments: vec![],
        };
        store
            .ingest(
                acct_account(),
                Ingest {
                    mailbox: MailboxRef {
                        account: acct_account(),
                        path: "INBOX".to_owned(),
                    },
                    validity: UidValidity::Same,
                    cursor: Some(SyncCursor::Pop),
                    messages: vec![Fetched {
                        remote: RemoteRef::Pop {
                            uidl: format!("real{n}"),
                        },
                        key: message.key.clone(),
                        raw,
                        message,
                    }],
                    flags: vec![],
                    flag_colors: Vec::new(),
                    labels: vec![],
                    label_names: Vec::new(),
                    provider_threads: Vec::new(),
                    gone: vec![],
                },
                jiff::Timestamp::now(),
            )
            .unwrap();
    }
    (store, dir)
}

/// A database with nothing in it: no account, no mail, no drafts.
///
/// The first thing anyone sees, and the one state the fixtures never covered because every
/// one of them seeds an account before rendering.
pub(in crate::ui) fn empty() -> (Arc<SqliteStore>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(SqliteStore::in_memory(dir.path()).unwrap());
    (store, dir)
}

/// A message with one attachment already stored and one still on the server.
///
/// Save and Download are different actions, and a mailbox of held parts cannot show that.
pub(in crate::ui) fn held_and_remote() -> (Arc<SqliteStore>, tempfile::TempDir) {
    let (store, dir) = seeded();
    let notes = store.blobs().put(b"notes").unwrap();
    filed(
        &store,
        b"From: ada@example.test\r\nSubject: quarterly figures\r\n\r\nsee attached\r\n",
        "quarterly",
        vec![
            Attachment {
                name: "notes.txt".to_owned(),
                mime: mail_domain::media_type::parse("text/plain"),
                size: 1536,
                content: PartContent::Held(notes),
                inline: Inline::Attached,
            },
            Attachment {
                name: "report.pdf".to_owned(),
                mime: mail_domain::media_type::parse("application/pdf"),
                size: 5 * 1024 * 1024,
                content: PartContent::Remote {
                    section: "2".parse().unwrap(),
                },
                inline: Inline::Attached,
            },
        ],
    );
    (store, dir)
}

/// A store holding one message from Ada, `bytes`, whose subject and `Message-ID` are `name`'s.
pub(in crate::ui) fn holding(bytes: &[u8], name: &str) -> (Arc<SqliteStore>, tempfile::TempDir) {
    let (store, dir) = seeded();
    filed(&store, bytes, name, Vec::new());
    (store, dir)
}

/// `bytes` filed in the inbox as a message from Ada with `attachments`, its subject `name`'s
/// figures and its `Message-ID` `name@example.test`.
fn filed(store: &SqliteStore, bytes: &[u8], name: &str, attachments: Vec<Attachment>) {
    let raw = store.blobs().put(bytes).unwrap();
    let id = format!("{name}@example.test");
    let message = Message {
        id: MessageId::generate(),
        thread: ThreadId::generate(),
        account: acct_account(),
        key: MessageKey::Rfc(mail_domain::RfcMessageId::parse(&id).unwrap()),
        date: jiff::Timestamp::now(),
        from: Some(Address {
            name: Some("Ada".to_owned()),
            email: "ada@example.test".parse().unwrap(),
        }),
        reply_to: vec![],
        to: vec![],
        cc: vec![],
        bcc: vec![],
        subject: format!("{name} figures"),
        in_reply_to: None,
        references: vec![],
        rfc_message_id: mail_domain::RfcMessageId::parse(&id),
        read: ReadState::Unread,
        star: Star::Unstarred,
        flag: mail_domain::Hue::Red,
        mailbox: MailboxRole::Inbox,
        labels: vec![],
        body: Body::Present {
            text: Some("see attached".to_owned()),
            raw,
        },
        attachments,
    };
    store
        .ingest(
            acct_account(),
            Ingest {
                mailbox: MailboxRef {
                    account: acct_account(),
                    path: "INBOX".to_owned(),
                },
                validity: UidValidity::Same,
                cursor: Some(SyncCursor::Pop),
                messages: vec![Fetched {
                    remote: RemoteRef::Pop {
                        uidl: name.to_owned(),
                    },
                    key: message.key.clone(),
                    raw,
                    message,
                }],
                flags: vec![],
                flag_colors: Vec::new(),
                labels: vec![],
                label_names: Vec::new(),
                provider_threads: Vec::new(),
                gone: vec![],
            },
            jiff::Timestamp::now(),
        )
        .unwrap();
}

pub(in crate::ui) fn inbox_query() -> Query {
    Query {
        filter: Filter::InMailbox(MailboxRole::Inbox),
        sort: Sort {
            property: Property::Date,
            dir: SortDir::Desc,
        },
        page: PageReq {
            after: None,
            limit: 50,
        },
    }
}

/// A client over `store` that reads where it is asked, as a test's window reads.
pub(in crate::ui) fn client(store: &Arc<SqliteStore>) -> mail_core::client::Client {
    mail_core::client::Client::inline(
        store.clone(),
        mail_core::client::testing::core::mail::Clock::system(),
        mail_core::client::testing::shared_runtime(),
    )
}
