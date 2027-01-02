use mail_core::client::testing::{Store, seed};
use mail_domain::AccountId;
use mail_domain::id::account_id_from_uuid;
use mail_domain::*;
use std::sync::Arc;

/// `account` sending as `email`: the default identity a fixture's account is stored without. The
/// store picks the identity's id, which is returned.
pub(in crate::ui) async fn identify(store: &Store, account: AccountId, email: &str) -> IdentityId {
    seed::add_identity(store, &account, email, IsDefault::Default).await
}

/// `bytes` kept as a blob of `store`, and the hash that names them.
pub(in crate::ui) async fn kept_blob(store: &Store, bytes: &[u8]) -> BlobHash {
    seed::put_blob(store, bytes).await
}

/// `folders` stored as `account`'s, as a pass that listed them leaves them.
pub(in crate::ui) async fn put_folders(store: &Store, account: &AccountId, folders: Vec<Folder>) {
    mail_core::client::testing::in_write!(store, |write| {
        mail_core::client::testing::core::write::apply(
            &mut write,
            account,
            &Patch {
                id: ChangeId::generate(),
                changes: folders.into_iter().map(Change::FolderUpsert).collect(),
            },
            jiff::Timestamp::now(),
        )
        .await
        .unwrap()
    });
}

/// `account`'s folder `path` marked as fetched, as a pass that read it leaves it: the list is not
/// waiting for a first mail.
///
/// The folder must be held already ([`put_folders`]), as a listing leaves it; [`fetched_inbox`] is
/// for an account no listing has reached.
pub(in crate::ui) async fn fetched(store: &Store, account: &AccountId, path: &str) {
    mail_core::client::testing::core::write::ingest(
        store,
        account,
        Ingest {
            mailbox: MailboxRef {
                account: account.clone(),
                path: path.to_owned(),
            },
            validity: UidValidity::Same,
            cursor: Some(SyncCursor::Pop),
            messages: vec![],
            flags: vec![],
            flag_colors: Vec::new(),
            reply_marks: Vec::new(),
            labels: vec![],
            label_names: Vec::new(),
            provider_threads: Vec::new(),
            gone: vec![],
        },
        &[],
        jiff::Timestamp::now(),
    )
    .await
    .expect("the folder is marked fetched");
}

/// `account`'s Inbox listed and marked fetched, as the first pass over a server leaves it.
pub(in crate::ui) async fn fetched_inbox(store: &Store, account: &AccountId) {
    put_folders(
        store,
        account,
        vec![Folder {
            account: account.clone(),
            path: "INBOX".to_owned(),
            delimiter: Some('/'),
            special: Some(SpecialUse::Inbox),
            subscription: Subscription::Subscribed,
            holds: Holds::Mail,
        }],
    )
    .await;
    fetched(store, account, "INBOX").await;
}

/// A label of `account` called `name` that the server named, as a sync leaves it.
pub(in crate::ui) async fn provider_label(
    store: &Store,
    account: &AccountId,
    name: &str,
) -> LabelId {
    let label = Label {
        id: LabelId::generate(),
        account: account.clone(),
        name: name.to_owned(),
        color: None,
        origin: LabelOrigin::Provider,
    };
    mail_core::client::testing::in_write!(store, |write| {
        mail_core::client::testing::core::write::apply(
            &mut write,
            account,
            &Patch {
                id: ChangeId::generate(),
                changes: vec![Change::LabelUpsert(label.clone())],
            },
            jiff::Timestamp::now(),
        )
        .await
        .unwrap()
    });
    label.id
}

/// One message of the inbox written the way a sync writes it: from `from` (name, address), with
/// `subject`, `text` and the bytes `raw` keeping, `attachments`, and the POP address `uidl`.
struct Filing<'a> {
    id: &'a str,
    from: (&'a str, &'a str),
    subject: &'a str,
    text: &'a str,
    raw: BlobHash,
    date: jiff::Timestamp,
    read: ReadState,
    attachments: Vec<Attachment>,
    uidl: &'a str,
}

impl Filing<'_> {
    async fn file(self, store: &Store) {
        let message = Message {
            id: MessageId::generate(),
            thread: ThreadId::generate(),
            account: acct_account(),
            key: MessageKey::Rfc(mail_domain::RfcMessageId::parse(self.id).unwrap()),
            date: self.date,
            from: Some(Address {
                name: Some(self.from.0.to_owned()),
                email: self.from.1.parse().unwrap(),
            }),
            reply_to: vec![],
            to: vec![],
            cc: vec![],
            bcc: vec![],
            subject: self.subject.to_owned(),
            in_reply_to: None,
            references: vec![],
            rfc_message_id: mail_domain::RfcMessageId::parse(self.id),
            read: self.read,
            star: Star::Unstarred,
            flag: mail_domain::Hue::Red,
            marks: Default::default(),
            mailbox: MailboxRole::Inbox,
            labels: vec![],
            body: Body::Present {
                text: Some(self.text.to_owned()),
                raw: self.raw,
            },
            attachments: self.attachments,
        };
        let mailbox = MailboxRef {
            account: acct_account(),
            path: "INBOX".to_owned(),
        };
        // An ingest with a cursor is of a folder the store holds, as a pass holds it first.
        mail_core::client::testing::runtime::pass::hold_folder(store, &mailbox)
            .await
            .expect("the Inbox is held");
        mail_core::client::testing::core::write::ingest(
            store,
            &acct_account(),
            Ingest {
                mailbox,
                validity: UidValidity::Same,
                cursor: Some(SyncCursor::Pop),
                messages: vec![Fetched {
                    remote: RemoteRef::Pop {
                        uidl: self.uidl.to_owned(),
                    },
                    key: message.key.clone(),
                    raw: self.raw,
                    message,
                }],
                flags: vec![],
                flag_colors: Vec::new(),
                reply_marks: Vec::new(),
                labels: vec![],
                label_names: Vec::new(),
                provider_threads: Vec::new(),
                gone: vec![],
            },
            &[],
            jiff::Timestamp::now(),
        )
        .await
        .expect("the fixture's message is written");
    }
}

pub(in crate::ui) fn acct_account() -> AccountId {
    account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000a1"))
}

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

/// A store with one account, one message and one draft, so the panes have something to draw.
pub(in crate::ui) async fn seeded() -> (Arc<Store>, tempfile::TempDir) {
    let (dir, store) = seed::open().await;
    let store = Arc::new(store);
    seed::add(&store, &acct_account(), "me@example.test").await;
    // Capabilities, because `account add` always writes them and a fixture without them is a
    // state the application cannot reach. Gmail's own: archiving means dropping the inbox
    // label, and labels are the server's. This is what decides whether an operation performed
    // in the window has a server half at all.
    seed::set_caps(&store, &acct_account(), &gmail_caps()).await;
    let identity = identify(&store, acct_account(), "me@example.test").await;

    let raw = kept_blob(
        &store,
        b"From: ada@example.test\r\nSubject: hi\r\n\r\nbody\r\n",
    )
    .await;
    Filing {
        id: "m1@example.test",
        from: ("Ada", "ada@example.test"),
        subject: "hi",
        text: "body",
        raw,
        date: jiff::Timestamp::now(),
        read: ReadState::Unread,
        attachments: vec![],
        uidl: "u1",
    }
    .file(&store)
    .await;

    let draft = Draft {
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
        original: None,
        automatic: false,
        state: SendState::Editing,
        updated: jiff::Timestamp::now(),
    };
    mail_core::client::testing::in_write!(store, |write| {
        mail_core::client::testing::core::write::apply(
            &mut write,
            &acct_account(),
            &Patch {
                id: ChangeId::generate(),
                changes: vec![Change::DraftUpsert(Box::new(draft))],
            },
            jiff::Timestamp::now(),
        )
        .await
        .unwrap()
    });
    (store, dir)
}

/// A mailbox shaped like a real one, for looking at the layout rather than exercising it.
///
/// The fixture above holds one message from "Ada" with the subject "hi", which is a size
/// nothing can be wrong at. Real mail has long subjects, long display names, CJK text that
/// has no spaces to break at, and enough rows to fill the pane.
pub(in crate::ui) async fn realistic() -> (Arc<Store>, tempfile::TempDir) {
    let (store, dir) = seeded().await;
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
    seed::add_planned(&store, &acct_account(), &plan, None).await;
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
        let raw = kept_blob(&store, &bytes).await;
        Filing {
            id: &format!("real{n}@example.test"),
            from: (*name, *email),
            subject,
            text: subject,
            raw,
            // Spread over days, so the date column has more than one shape in it.
            date: jiff::Timestamp::now() - jiff::SignedDuration::from_hours(n as i64 * 19),
            read: if *read {
                ReadState::Read
            } else {
                ReadState::Unread
            },
            attachments: vec![],
            uidl: &format!("real{n}"),
        }
        .file(&store)
        .await;
    }
    (store, dir)
}

/// A database with nothing in it: no account, no mail, no drafts.
///
/// The first thing anyone sees, and the one state the fixtures never covered because every
/// one of them seeds an account before rendering.
pub(in crate::ui) async fn empty() -> (Arc<Store>, tempfile::TempDir) {
    let (dir, store) = seed::open().await;
    (Arc::new(store), dir)
}

/// A message with one attachment already stored and one still on the server.
///
/// Save and Download are different actions, and a mailbox of held parts cannot show that.
pub(in crate::ui) async fn held_and_remote() -> (Arc<Store>, tempfile::TempDir) {
    let (store, dir) = seeded().await;
    let notes = kept_blob(&store, b"notes").await;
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
    )
    .await;
    (store, dir)
}

/// A store holding one message from Ada, `bytes`, whose subject and `Message-ID` are `name`'s.
pub(in crate::ui) async fn holding(bytes: &[u8], name: &str) -> (Arc<Store>, tempfile::TempDir) {
    let (store, dir) = seeded().await;
    filed(&store, bytes, name, Vec::new()).await;
    (store, dir)
}

/// `bytes` filed in the inbox as a message from Ada with `attachments`, its subject `name`'s
/// figures and its `Message-ID` `name@example.test`.
async fn filed(store: &Store, bytes: &[u8], name: &str, attachments: Vec<Attachment>) {
    let raw = kept_blob(store, bytes).await;
    Filing {
        id: &format!("{name}@example.test"),
        from: ("Ada", "ada@example.test"),
        subject: &format!("{name} figures"),
        text: "see attached",
        raw,
        date: jiff::Timestamp::now(),
        read: ReadState::Unread,
        attachments,
        uidl: name,
    }
    .file(store)
    .await;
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

thread_local! {
    /// The clients a test has opened, by the store each reads.
    static CLIENTS: std::cell::RefCell<Vec<(Arc<Store>, mail_core::client::Client)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// The client over `store` that reads where it is asked, as a test's window reads. Called inside
/// the test's runtime. A test asks for it where it needs it, and every ask of one store is the
/// same client: a client stops its tasks when the last of it is dropped, which waits for the
/// runtime its caller is blocking.
pub(in crate::ui) fn client(store: &Arc<Store>) -> mail_core::client::Client {
    CLIENTS
        .with_borrow(|held| {
            held.iter()
                .find(|(kept, _)| Arc::ptr_eq(kept, store))
                .map(|(_, client)| client.clone())
        })
        .unwrap_or_else(|| another_client(store))
}

/// A client over `store` of its own, which [`client`] does not hand out: for a test of what two
/// windows on one store each keep to themselves. Kept to the end of the test's thread, as
/// [`client`]'s are.
pub(in crate::ui) fn another_client(store: &Arc<Store>) -> mail_core::client::Client {
    let client = mail_core::client::Client::open(
        store.clone(),
        mail_core::client::ClientConfig::new(tokio::runtime::Handle::current()),
    );
    CLIENTS.with_borrow_mut(|held| held.push((store.clone(), client.clone())));
    client
}
