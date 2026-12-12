//! The schema safety net.
//!
//! The serde form of a domain type is a **persisted schema**: `AccountPlan`, `RemoteRef`,
//! `ProtoOp`, `SyncCursor`, `Patch`, `View` and the rest round-trip through SQLite. Changing
//! a representation is a migration, not a refactor, and the failure mode of getting it wrong
//! is silent — rows written by yesterday's build stop loading, or load as something else.
//!
//! Three groups of tests, and they do different jobs:
//!
//! 1. **Round trips.** `value -> JSON -> value` for every persisted type. Catches a
//!    representation that cannot read its own output (an internally-tagged newtype variant
//!    over a non-map, a `skip_serializing` on a field that has no default).
//! 2. **Shape assertions.** A round trip is happy with *any* stable encoding, including a
//!    bitmask. `MailboxSet` must persist as an array of role names, and `Credential`'s
//!    `Debug` must not print secrets; both are asserted directly.
//! 3. **Frozen fixtures.** JSON written by an earlier build, in `tests/fixtures/`, that must
//!    still deserialize.
//!
//! ## The fixtures are APPEND-ONLY
//!
//! **Never edit a fixture to make a test pass.** A fixture that no longer deserializes *is*
//! the finding: it means a change to a persisted type just broke every row already on a
//! user's disk. That is precisely the silent break these files exist to catch, and editing
//! the file deletes the evidence and ships the bug. Add a new fixture beside the old one
//! when a representation gains a variant or a field; leave what is there alone.
//!
//! Every time is a fixed instant. Nothing here calls `Timestamp::now()` — a test that moves with
//! the clock cannot be re-run against a failure.

use email_crypto::Coverage;
use email_crypto::openpgp::autocrypt::PreferEncrypt;
use email_crypto::openpgp::{Fingerprint, KeyId};
use jiff::Timestamp;
use mail_domain::id::account_id_from_uuid;
use mail_domain::*;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fmt::Debug;
use std::time::Duration;
use uuid::Uuid;

// ---------------------------------------------------------------------------------------
// Fixed, reproducible building blocks.
// ---------------------------------------------------------------------------------------

/// A deterministic UUID. Fixtures must be byte-stable between runs, so no `generate()`.
fn uuid(n: u8) -> Uuid {
    Uuid::from_bytes([n; 16])
}

fn at(day: u32) -> Timestamp {
    format!("2026-01-{day:02}T04:05:06Z")
        .parse::<Timestamp>()
        .expect("literal is valid RFC 3339")
}

fn account() -> AccountId {
    account_id_from_uuid(uuid(1))
}

fn address(email: &str) -> Address {
    Address {
        name: Some("A Name".to_owned()),
        email: email.parse().unwrap(),
    }
}

fn identity() -> Identity {
    Identity {
        id: IdentityId::from_uuid(uuid(2)),
        account: account(),
        from: address("me@example.test"),
        reply_to: Some(address("alias@example.test")),
        signature: Some("-- me".to_owned()),
        default: IsDefault::Default,
    }
}

fn caps() -> AccountCaps {
    AccountCaps {
        labels: ServerLabels::Supported,
        threads: ServerThreads::ProviderId,
        watch: WatchMode::Idle,
        archive: ArchiveMeans::DropInbox,
        folders: FolderRoles(vec![
            ("INBOX".to_owned(), MailboxRole::Inbox),
            ("[Gmail]/All Mail".to_owned(), MailboxRole::Archive),
        ]),
        condstore: Condstore::Supported,
        move_ext: MoveExt::Supported,
        expunge: ExpungeMeans::Forbidden,
        top: Supported::Absent,
        pipelining: Supported::Absent,
        connections: ConnectionBudget::default(),
        observed_at: at(3),
    }
}

fn label() -> Label {
    Label {
        id: LabelId::from_uuid(uuid(3)),
        account: account(),
        name: "Receipts".to_owned(),
        color: Some(Hue::Orange),
        origin: LabelOrigin::User,
    }
}

fn attachment() -> Attachment {
    Attachment {
        name: "invoice.pdf".to_owned(),
        mime: ::mime::APPLICATION_PDF,
        size: 12_345,
        content: PartContent::Held(BlobHash::from_bytes([4; 32])),
        inline: Inline::Embedded {
            cid: mail_domain::ContentId::parse("part1@example.test").unwrap(),
        },
    }
}

fn rfc(raw: &str) -> RfcMessageId {
    RfcMessageId::parse(raw).unwrap()
}

fn message() -> Message {
    Message {
        id: MessageId::from_uuid(uuid(5)),
        thread: ThreadId::from_uuid(uuid(6)),
        account: account(),
        key: MessageKey::Rfc(rfc("abc@example.test")),
        date: at(4),
        from: Some(address("sender@example.test")),
        reply_to: Vec::new(),
        to: vec![address("me@example.test")],
        cc: vec![address("cc@example.test")],
        bcc: vec![],
        subject: "Lunch".to_owned(),
        in_reply_to: Some(rfc("older@example.test")),
        references: vec![rfc("oldest@example.test")],
        rfc_message_id: Some(rfc("abc@example.test")),
        read: ReadState::Read,
        star: Star::Starred,
        flag: mail_domain::Hue::Red,
        mailbox: MailboxRole::Inbox,
        labels: vec![LabelId::from_uuid(uuid(3))],
        body: Body::Present {
            text: Some("hello".to_owned()),
            raw: BlobHash::from_bytes([7; 32]),
        },
        attachments: vec![attachment()],
    }
}

/// Built literally, not via `ThreadSummary::derive`: a schema test must not depend on the
/// derivation's body.
fn summary() -> ThreadSummary {
    ThreadSummary {
        id: ThreadId::from_uuid(uuid(6)),
        account: account(),
        subject: "Lunch".to_owned(),
        snippet: "hello".to_owned(),
        from: Some(address("sender@example.test")),
        participants: vec![address("sender@example.test"), address("me@example.test")],
        last_date: at(4),
        message_count: 2,
        star: Star::Starred,
        mailboxes: MailboxSet::only(MailboxRole::Inbox).with(MailboxRole::Sent),
        labels: vec![LabelId::from_uuid(uuid(3))],
        attachments: Attachments::Present { count: 1 },
        snooze: Snooze::Until(at(9)),
        pin: Pin::Rank(1_000),
        ..mail_domain::testing::summary()
    }
}

fn muted_thread() -> Thread {
    Thread {
        summary: ThreadSummary {
            mute: Mute::Muted,
            ..summary()
        },
        ..thread()
    }
}

fn mute_actions() -> Vec<Action> {
    [Mute::Muted, Mute::Unmuted]
        .into_iter()
        .map(|mute| Action {
            target: Target::Threads(vec![ThreadId::from_uuid(uuid(6))]),
            op: Op::SetMute(mute),
        })
        .collect()
}

fn mute_patch() -> Patch {
    Patch {
        id: ChangeId::from_uuid(uuid(12)),
        changes: vec![
            Change::ThreadMute(ThreadId::from_uuid(uuid(6)), Mute::Muted),
            Change::ThreadMute(ThreadId::from_uuid(uuid(6)), Mute::Unmuted),
        ],
    }
}

/// The three states of a follow-up reminder, set on the day-2 instant and due on day 9.
fn follow_ups() -> Vec<FollowUp> {
    vec![
        FollowUp::Inactive,
        FollowUp::Until {
            at: at(9),
            set: at(2),
        },
        FollowUp::Returned {
            at: at(9),
            set: at(2),
        },
    ]
}

fn waiting_thread() -> Thread {
    Thread {
        summary: ThreadSummary {
            follow_up: FollowUp::Until {
                at: at(9),
                set: at(2),
            },
            ..summary()
        },
        ..thread()
    }
}

fn follow_up_actions() -> Vec<Action> {
    follow_ups()
        .into_iter()
        .map(|follow_up| Action {
            target: Target::Threads(vec![ThreadId::from_uuid(uuid(6))]),
            op: Op::SetFollowUp(follow_up),
        })
        .collect()
}

fn follow_up_patch() -> Patch {
    Patch {
        id: ChangeId::from_uuid(uuid(12)),
        changes: follow_ups()
            .into_iter()
            .map(|follow_up| Change::ThreadFollowUp(ThreadId::from_uuid(uuid(6)), follow_up))
            .collect(),
    }
}

fn thread() -> Thread {
    Thread {
        summary: summary(),
        messages: vec![MessageId::from_uuid(uuid(5)), MessageId::from_uuid(uuid(8))],
    }
}

fn draft() -> Draft {
    Draft {
        id: DraftId::from_uuid(uuid(9)),
        account: account(),
        identity: IdentityId::from_uuid(uuid(2)),
        to: vec![address("you@example.test")],
        cc: vec![],
        bcc: vec![address("secret@example.test")],
        subject: "Re: Lunch".to_owned(),
        in_reply_to: Some(MessageId::from_uuid(uuid(5))),
        forward_of: None,
        text: "yes".to_owned(),
        html: Some("<p>yes</p>".to_owned()),
        attachments: vec![PendingAttachment {
            name: "map.png".to_owned(),
            mime: ::mime::IMAGE_PNG,
            blob: BlobHash::from_bytes([10; 32]),
            cid: None,
        }],
        receipt: ReceiptRequest::Unrequested,
        openpgp: None,
        smime: None,
        priority: mail_domain::Priority::Normal,
        delivery: mail_domain::DeliveryReport::Unrequested,
        automatic: false,
        state: SendState::Failed {
            reason: "550 rejected".to_owned(),
            retry: Retry::After(Duration::from_secs(90)),
        },
        updated: at(5),
    }
}

fn template() -> Template {
    Template {
        id: TemplateId::from_uuid(uuid(13)),
        account: account(),
        identity: IdentityId::from_uuid(uuid(2)),
        name: "weekly".to_owned(),
        to: vec![address("team@example.test")],
        cc: vec![],
        bcc: vec![address("archive@example.test")],
        subject: "Weekly report".to_owned(),
        text: "This week:".to_owned(),
        html: None,
        attachments: vec![PendingAttachment {
            name: "plan.pdf".to_owned(),
            mime: ::mime::APPLICATION_PDF,
            blob: BlobHash::from_bytes([10; 32]),
            cid: None,
        }],
        receipt: ReceiptRequest::Requested,
        openpgp: None,
        smime: None,
        updated: at(5),
    }
}

fn imap_ref() -> RemoteRef {
    RemoteRef::Imap {
        mailbox: "[Gmail]/All Mail".to_owned(),
        uidvalidity: 12,
        uid: 4_294_967_295,
    }
}

fn mailbox_ref() -> MailboxRef {
    MailboxRef {
        account: account(),
        path: "[Gmail]/All Mail".to_owned(),
    }
}

fn graph_ref() -> RemoteRef {
    RemoteRef::Graph {
        mailbox: "INBOX".to_owned(),
        id: "AAMkAGI2TAAA=".to_owned(),
    }
}

fn graph_cursor() -> SyncCursor {
    SyncCursor::Graph {
        delta_link:
            "https://graph.microsoft.com/v1.0/me/mailFolders/inbox/messages/delta?$deltatoken=abc"
                .to_owned(),
    }
}

fn imap_cursor() -> SyncCursor {
    SyncCursor::Imap {
        uidvalidity: 12,
        uidnext: 900,
        modseq: Some(4_294_967_296),
    }
}

fn proto_ops() -> Vec<ProtoOp> {
    vec![
        ProtoOp::FetchCaps,
        ProtoOp::ListFolders,
        ProtoOp::FetchEnvelopes {
            mailbox: mailbox_ref(),
            since: FetchSince::Beginning,
        },
        ProtoOp::FetchEnvelopes {
            mailbox: mailbox_ref(),
            since: FetchSince::After {
                cursor: imap_cursor(),
            },
        },
        ProtoOp::FetchBody {
            remotes: vec![imap_ref()],
        },
        ProtoOp::SetFlags {
            remotes: vec![imap_ref()],
            read: Some(ReadState::Read),
            star: None,
        },
        ProtoOp::SetMailbox {
            remotes: vec![imap_ref()],
            role: MailboxRole::Trash,
        },
        ProtoOp::SetLabels {
            remotes: vec![imap_ref()],
            add: vec!["Receipts".to_owned()],
            remove: vec!["\\Inbox".to_owned()],
        },
        ProtoOp::Append {
            mailbox: mailbox_ref(),
            flags: vec![SystemFlag::Draft, SystemFlag::Seen],
            date: None,
            raw: BlobHash::from_bytes([7; 32]),
        },
        ProtoOp::Submit {
            draft: DraftId::from_uuid(uuid(9)),
            raw: BlobHash::from_bytes([7; 32]),
            mail_from: "me@example.test".to_owned(),
            rcpt_to: vec![
                "to@example.test".to_owned(),
                "blind@example.test".to_owned(),
            ],
            delivery: DeliveryReport::Unrequested,
        },
        ProtoOp::Expunge {
            remotes: vec![RemoteRef::Pop {
                uidl: "UID-1".to_owned(),
            }],
        },
        ProtoOp::Watch {
            mailbox: mailbox_ref(),
            uidnext: None,
            also: Vec::new(),
        },
        ProtoOp::AddKeyword {
            remotes: vec![imap_ref()],
            keyword: Keyword::MdnSent,
        },
    ]
}

/// Every [`Filter`] variant, once.
fn folders() -> Vec<Folder> {
    vec![
        Folder {
            account: account(),
            path: "[Gmail]/Sent Mail".to_owned(),
            delimiter: Some('/'),
            special: Some(SpecialUse::Sent),
            subscription: Subscription::Subscribed,
            holds: Holds::Mail,
        },
        Folder {
            account: account(),
            path: "[Gmail]".to_owned(),
            delimiter: Some('/'),
            special: None,
            subscription: Subscription::Unsubscribed,
            holds: Holds::FoldersOnly,
        },
        Folder {
            account: account(),
            path: "日本語".to_owned(),
            delimiter: None,
            special: None,
            subscription: Subscription::Subscribed,
            holds: Holds::Mail,
        },
    ]
}

/// Every shape of folder work, as the outbox stores it.
fn folder_ops() -> Vec<ProtoOp> {
    vec![
        ProtoOp::Folder(FolderWork::Create {
            path: "Receipts".to_owned(),
        }),
        ProtoOp::Folder(FolderWork::Rename {
            from: "Work".to_owned(),
            to: "Work/2026".to_owned(),
        }),
        ProtoOp::Folder(FolderWork::Delete {
            path: "Old".to_owned(),
            non_empty: NonEmpty::Refuse,
        }),
        ProtoOp::Folder(FolderWork::Delete {
            path: "Old".to_owned(),
            non_empty: NonEmpty::Allow,
        }),
        ProtoOp::Folder(FolderWork::Subscribe {
            path: "Lists".to_owned(),
            subscription: Subscription::Unsubscribed,
        }),
    ]
}

/// The undo of folder work, as the outbox stores it.
fn folder_patch() -> Patch {
    Patch {
        id: ChangeId::from_uuid(uuid(8)),
        changes: vec![
            Change::FolderUpsert(folders().remove(0)),
            Change::FolderRemove(mailbox_ref()),
            Change::FolderRename {
                from: mailbox_ref(),
                to: "Archive/Old".to_owned(),
                delimiter: Some('/'),
            },
            Change::LabelRemove(LabelId::from_uuid(uuid(4))),
        ],
    }
}

fn filters() -> Vec<Filter> {
    vec![
        Filter::All,
        Filter::Nothing,
        Filter::And(vec![Filter::All, Filter::Pinned]),
        Filter::Or(vec![Filter::Nothing]),
        Filter::Not(Box::new(Filter::All)),
        Filter::Account(account()),
        Filter::InMailbox(MailboxRole::Spam),
        Filter::Read(ReadState::Unread),
        Filter::Starred(Star::Starred),
        Filter::HasLabel(LabelId::from_uuid(uuid(3))),
        Filter::From(TextMatch::Contains("sender".to_owned())),
        Filter::To(TextMatch::Exact("me@example.test".to_owned())),
        Filter::Subject(TextMatch::Contains("lunch".to_owned())),
        Filter::Text(TextMatch::Contains("hello".to_owned())),
        Filter::Date(DateRange {
            from: Some(at(1)),
            to: None,
        }),
        Filter::HasAttachment,
        Filter::Snoozed,
        Filter::SnoozeDue,
        Filter::Pinned,
        Filter::Larger(5_000_000),
        Filter::Smaller(1_000),
        Filter::NewerThan(7),
        Filter::OlderThan(365),
        Filter::FromAddress("ada@example.test".parse().unwrap()),
        Filter::Vip,
        Filter::Cc(TextMatch::Exact("carol@example.test".to_owned())),
    ]
}

fn rules() -> Vec<Rule> {
    vec![
        Rule {
            made: Default::default(),
            reply_days: 4,
            id: RuleId::from_uuid(uuid(20)),
            account: account(),
            name: "Bills".to_owned(),
            position: 1,
            state: RuleState::Enabled,
            filter: Filter::And(vec![
                Filter::From(TextMatch::Contains("bank.example".to_owned())),
                Filter::Not(Box::new(Filter::Read(ReadState::Read))),
            ]),
            actions: vec![
                RuleAction::Label("Money".to_owned()),
                RuleAction::File("Money/Bills".to_owned()),
                RuleAction::MarkRead,
                RuleAction::Star,
            ],
            after: AfterMatch::Stop,
        },
        Rule {
            made: Default::default(),
            reply_days: 4,
            id: RuleId::from_uuid(uuid(21)),
            account: account(),
            name: "Tidy".to_owned(),
            position: 2,
            state: RuleState::Disabled,
            filter: Filter::All,
            actions: vec![RuleAction::Archive, RuleAction::Trash, RuleAction::Spam],
            after: AfterMatch::Continue,
        },
    ]
}

fn vacation() -> Vacation {
    Vacation {
        account: account(),
        subject: "Away".to_owned(),
        body: "Back on the 8th.".to_owned(),
        days: Vacation::DEFAULT_DAYS,
        addresses: vec!["me@example.test".to_owned()],
        from: Some("me@example.test".to_owned()),
        during: DateRange {
            from: Some(at(1)),
            to: Some(at(8)),
        },
    }
}

#[test]
fn rule_types_round_trip() {
    round_trip_each("Rule", rules());
    round_trip("Vacation", vacation());
    round_trip("Op::File", Op::File(LabelId::from_uuid(uuid(3))));
    round_trip("Op::Copy", Op::Copy(LabelId::from_uuid(uuid(3))));
}

fn view() -> View {
    View {
        id: ViewId::from_uuid(uuid(11)),
        name: "Unread receipts".to_owned(),
        kind: ViewKind::PlaceLabel {
            label: LabelId::from_uuid(uuid(3)),
        },
        filter: Filter::And(filters()),
        sort: Sort {
            property: Property::Date,
            dir: SortDir::Desc,
        },
        group_by: Some(GroupKey::Property(Property::From)),
        threading: Threading::Threaded,
        hover: vec![OpKind::Archive, OpKind::Reply, OpKind::Forward],
    }
}

fn query() -> Query {
    Query {
        filter: Filter::All,
        sort: Sort {
            property: Property::Subject,
            dir: SortDir::Asc,
        },
        page: PageReq {
            after: Some(Cursor("eyJkIjoxfQ".to_owned())),
            limit: 50,
        },
    }
}

/// Every [`Change`] variant, once.
fn patch() -> Patch {
    Patch {
        id: ChangeId::from_uuid(uuid(12)),
        changes: vec![
            Change::MessageRead(MessageId::from_uuid(uuid(5)), ReadState::Read),
            Change::MessageStar(MessageId::from_uuid(uuid(5)), Star::Unstarred),
            Change::MessageMailbox(MessageId::from_uuid(uuid(5)), MailboxRole::Archive),
            Change::MessageLabel(
                MessageId::from_uuid(uuid(5)),
                LabelId::from_uuid(uuid(3)),
                Membership::In,
            ),
            Change::ThreadSnooze(ThreadId::from_uuid(uuid(6)), Snooze::Inactive),
            Change::ThreadPin(ThreadId::from_uuid(uuid(6)), Pin::Unpinned),
            Change::MessageUpsert(Box::new(message())),
            Change::MessageDelete(MessageId::from_uuid(uuid(8))),
            Change::LabelUpsert(label()),
            Change::DraftUpsert(Box::new(draft())),
            Change::DraftDelete(DraftId::from_uuid(uuid(9))),
        ],
    }
}

fn ingest() -> Ingest {
    Ingest {
        mailbox: mailbox_ref(),
        validity: UidValidity::Reset,
        cursor: Some(imap_cursor()),
        messages: vec![Fetched {
            remote: imap_ref(),
            key: MessageKey::Gmail(18_446_744_073_709_551_615),
            raw: BlobHash::from_bytes([7; 32]),
            message: message(),
        }],
        flags: vec![(imap_ref(), ReadState::Unread, Star::Starred)],
        flag_colors: Vec::new(),
        labels: vec![label()],
        // Non-empty, so the round trip covers a shape a Gmail survey actually produces.
        label_names: vec![(imap_ref(), vec!["travel".to_owned(), "家人".to_owned()])],
        provider_threads: Vec::new(),
        gone: vec![RemoteRef::Pop {
            uidl: "UID-2".to_owned(),
        }],
    }
}

fn actions() -> Vec<Action> {
    let ops = [
        Op::Archive,
        Op::Trash,
        Op::Restore,
        Op::Spam,
        Op::SetRead(ReadState::Read),
        Op::SetStar(Star::Starred),
        Op::Label(LabelId::from_uuid(uuid(3)), Membership::Out),
        Op::SetSnooze(Snooze::Until(at(9))),
        Op::SetPin(Pin::Rank(-3)),
    ];
    ops.into_iter()
        .map(|op| Action {
            target: Target::Threads(vec![ThreadId::from_uuid(uuid(6))]),
            op,
        })
        .collect()
}

// ---------------------------------------------------------------------------------------
// Group 1 — round trips.
// ---------------------------------------------------------------------------------------

#[track_caller]
fn round_trip<T: Serialize + DeserializeOwned + PartialEq + Debug>(label: &str, value: T) {
    let json = serde_json::to_string(&value).unwrap_or_else(|e| panic!("{label}: serialize: {e}"));
    let back: T = serde_json::from_str(&json)
        .unwrap_or_else(|e| panic!("{label}: deserialize failed on its own output {json}: {e}"));
    assert_eq!(
        value, back,
        "{label}: round trip changed the value ({json})"
    );
}

/// Round-trip each element of a list of variants, naming the index that failed.
#[track_caller]
fn round_trip_each<T: Serialize + DeserializeOwned + PartialEq + Debug>(
    label: &str,
    values: Vec<T>,
) {
    for (i, value) in values.into_iter().enumerate() {
        round_trip(&format!("{label}[{i}]"), value);
    }
}

/// An attachment still on the server round-trips, and so does one stored.
#[test]
fn attachment_content_round_trips() {
    round_trip("held", attachment());
    round_trip(
        "remote",
        Attachment {
            content: PartContent::Remote {
                section: "1.3".parse().unwrap(),
            },
            ..attachment()
        },
    );
}

/// Rows written before parts could be remote carry a bare `blob`, and are every attachment
/// already on disk. They must read as held, unchanged.
#[test]
fn an_attachment_row_from_before_remote_parts_still_reads() {
    let old = r#"{"name":"invoice.pdf","mime":"application/pdf","size":12345,
        "blob":"0404040404040404040404040404040404040404040404040404040404040404",
        "inline":{"kind":"attached"}}"#;
    let read: Attachment = serde_json::from_str(old).expect("an old row must still parse");
    assert_eq!(
        read.content,
        PartContent::Held(BlobHash::from_bytes([4; 32]))
    );
    assert_eq!(
        serde_json::to_value(&read).unwrap()["blob"],
        "0404040404040404040404040404040404040404040404040404040404040404",
        "and a held part is still written the old way"
    );
}

/// A part kept only inside its message's bytes is written as its place there, with no blob, and
/// reads back the same.
#[test]
fn an_attachment_kept_inside_its_message_round_trips_without_a_blob() {
    let inside = Attachment {
        content: PartContent::Inside { index: 2 },
        ..attachment()
    };
    let json = serde_json::to_value(&inside).unwrap();
    assert_eq!(json["in_raw"], 2);
    assert!(json.get("blob").is_none() && json.get("remote_section").is_none());
    let read: Attachment = serde_json::from_value(json).unwrap();
    assert_eq!(read, inside);
    assert!(read.is_here() && read.blob().is_none());
}

#[test]
fn account_types_round_trip() {
    round_trip_each(
        "Tls",
        vec![Tls::Implicit, Tls::StartTlsRequired, Tls::Plaintext],
    );
    round_trip_each(
        "LeaveOnServer",
        vec![LeaveOnServer::Keep, LeaveOnServer::DeleteAfterFetch],
    );
    round_trip_each(
        "Incoming",
        vec![
            Incoming::Imap(Endpoint {
                host: "imap.example.test".to_owned(),
                port: 993,
                tls: Tls::Implicit,
            }),
            Incoming::Pop3 {
                endpoint: Endpoint {
                    host: "pop.example.test".to_owned(),
                    port: 995,
                    tls: Tls::StartTlsRequired,
                },
                leave: LeaveOnServer::Keep,
            },
            Incoming::Graph,
        ],
    );
    round_trip(
        "Outgoing",
        Outgoing::Smtp(Endpoint {
            host: "smtp.example.test".to_owned(),
            port: 465,
            tls: Tls::Implicit,
        }),
    );
    round_trip_each(
        "Username",
        vec![
            Username::SameAsAddress,
            Username::LocalPart,
            Username::Literal("login-name".to_owned()),
        ],
    );
    round_trip_each(
        "SaslMech",
        vec![SaslMech::Plain, SaslMech::Login, SaslMech::XOauth2],
    );
    round_trip("OAuthIssuer", OAuthIssuer::Google);
    round_trip_each(
        "AuthPlan",
        vec![
            AuthPlan::OAuth {
                issuer: OAuthIssuer::Google,
                scopes: vec!["https://mail.google.com/".to_owned()],
            },
            AuthPlan::Password {
                username: Username::LocalPart,
                sasl: vec![SaslMech::Login, SaslMech::Plain],
            },
        ],
    );
    round_trip("Identity", identity());
    round_trip(
        "AccountPlan",
        AccountPlan {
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
            identities: vec![identity()],
        },
    );

    round_trip_each(
        "ServerLabels",
        vec![ServerLabels::Supported, ServerLabels::LocalOnly],
    );
    round_trip_each(
        "ServerThreads",
        vec![ServerThreads::ProviderId, ServerThreads::Jwz],
    );
    round_trip_each(
        "WatchMode",
        vec![
            WatchMode::Idle,
            WatchMode::Poll {
                every: Duration::from_secs(300),
            },
        ],
    );
    round_trip_each(
        "ArchiveMeans",
        vec![
            ArchiveMeans::DropInbox,
            ArchiveMeans::MoveToFolder("Archive".to_owned()),
            ArchiveMeans::LocalOnly,
        ],
    );
    round_trip(
        "FolderRoles",
        FolderRoles(vec![("INBOX".to_owned(), MailboxRole::Inbox)]),
    );
    round_trip("FolderRoles/empty", FolderRoles::default());
    round_trip_each(
        "Condstore",
        vec![Condstore::Supported, Condstore::Qresync, Condstore::Absent],
    );
    round_trip_each("MoveExt", vec![MoveExt::Supported, MoveExt::Absent]);
    round_trip("AccountCaps", caps());
}

#[test]
fn remote_types_round_trip() {
    round_trip_each(
        "RemoteRef",
        vec![
            imap_ref(),
            RemoteRef::Pop {
                uidl: "UID-1".to_owned(),
            },
            graph_ref(),
        ],
    );
    round_trip("MailboxRef", mailbox_ref());
    round_trip_each(
        "SyncCursor",
        vec![
            imap_cursor(),
            SyncCursor::Imap {
                uidvalidity: 1,
                uidnext: 2,
                modseq: None,
            },
            SyncCursor::Pop,
            graph_cursor(),
        ],
    );
    round_trip_each("UidValidity", vec![UidValidity::Same, UidValidity::Reset]);
    round_trip_each(
        "FetchSince",
        vec![
            FetchSince::Beginning,
            FetchSince::After {
                cursor: SyncCursor::Pop,
            },
        ],
    );
    round_trip_each("ProtoOp", proto_ops());
    round_trip_each(
        "Retry",
        vec![
            Retry::Now,
            Retry::After(Duration::from_millis(1_500)),
            Retry::NeedsReauth,
            Retry::Fatal,
        ],
    );
}

#[test]
fn filter_and_view_types_round_trip() {
    round_trip_each(
        "TextMatch",
        vec![
            TextMatch::Contains("a".to_owned()),
            TextMatch::Exact("b".to_owned()),
        ],
    );
    round_trip_each(
        "DateRange",
        vec![
            DateRange::default(),
            DateRange {
                from: Some(at(1)),
                to: Some(at(2)),
            },
        ],
    );
    round_trip_each("Filter", filters());
    // Nested, so the recursive variants are exercised inside a container too.
    round_trip("Filter/nested", Filter::And(filters()));
    round_trip_each(
        "ViewKind",
        vec![
            ViewKind::Place {
                mailbox: MailboxRole::Inbox,
            },
            ViewKind::PlaceLabel {
                label: LabelId::from_uuid(uuid(3)),
            },
            ViewKind::Query,
        ],
    );
    round_trip_each(
        "Property",
        vec![
            Property::Date,
            Property::Subject,
            Property::From,
            Property::Sender,
            Property::Size,
            Property::Attachments,
            Property::Pin,
            Property::Unread,
            Property::Starred,
        ],
    );
    round_trip_each("SortDir", vec![SortDir::Asc, SortDir::Desc]);
    round_trip(
        "Sort",
        Sort {
            property: Property::Size,
            dir: SortDir::Asc,
        },
    );
    round_trip("View", view());
    round_trip("Cursor", Cursor("opaque".to_owned()));
    round_trip_each(
        "PageReq",
        vec![
            PageReq {
                after: None,
                limit: 25,
            },
            PageReq {
                after: Some(Cursor("opaque".to_owned())),
                limit: 0,
            },
        ],
    );
    round_trip("Query", query());
    round_trip(
        "Page",
        Page {
            items: vec![summary()],
            next: Some(Cursor("opaque".to_owned())),
        },
    );
}

#[test]
fn op_types_round_trip() {
    round_trip_each(
        "Target",
        vec![
            Target::Threads(vec![ThreadId::from_uuid(uuid(6))]),
            Target::Messages(vec![MessageId::from_uuid(uuid(5))]),
        ],
    );
    round_trip_each("Action", actions());
    round_trip_each(
        "OpKind",
        vec![
            OpKind::Archive,
            OpKind::Trash,
            OpKind::Restore,
            OpKind::Spam,
            OpKind::MarkRead,
            OpKind::MarkUnread,
            OpKind::Star,
            OpKind::Unstar,
            OpKind::AddLabel,
            OpKind::RemoveLabel,
            OpKind::Snooze,
            OpKind::Pin,
            OpKind::Mute,
            OpKind::Destroy,
            OpKind::Reply,
            OpKind::ReplyAll,
            OpKind::Forward,
        ],
    );
    // `Patch` carries one of every `Change` variant.
    round_trip("Patch", patch());
    round_trip_each("Change", patch().changes);
}

#[test]
fn content_and_message_types_round_trip() {
    round_trip_each(
        "Address",
        vec![
            address("me@example.test"),
            Address {
                name: None,
                email: "bare@example.test".parse().unwrap(),
            },
        ],
    );
    round_trip_each(
        "Body",
        vec![
            Body::Present {
                text: Some("hi".to_owned()),
                raw: BlobHash::from_bytes([7; 32]),
            },
            Body::Present {
                text: None,
                raw: BlobHash::from_bytes([7; 32]),
            },
        ],
    );
    round_trip_each(
        "Inline",
        vec![
            Inline::Attached,
            Inline::Embedded {
                cid: mail_domain::ContentId::parse("cid@example.test").unwrap(),
            },
        ],
    );
    round_trip("Attachment", attachment());
    round_trip("Label", label());
    round_trip_each(
        "MessageKey",
        vec![
            MessageKey::Rfc(rfc("abc@example.test")),
            MessageKey::Gmail(1),
            MessageKey::Synthetic([7u8; 32]),
        ],
    );
    round_trip("Message", message());
    round_trip("ThreadSummary", summary());
    round_trip("Thread", thread());
    round_trip("Ingest", ingest());
    round_trip(
        "Ingest with thread ids",
        Ingest {
            provider_threads: vec![(imap_ref(), "1876965017123110734".to_owned())],
            ..ingest()
        },
    );
    round_trip_each("Fetched", ingest().messages);
}

#[test]
fn draft_types_round_trip() {
    round_trip_each(
        "PendingAttachment",
        vec![
            PendingAttachment {
                name: "map.png".to_owned(),
                mime: ::mime::IMAGE_PNG,
                blob: BlobHash::from_bytes([10; 32]),
                cid: None,
            },
            PendingAttachment {
                name: "photo.png".to_owned(),
                mime: ::mime::IMAGE_PNG,
                blob: BlobHash::from_bytes([10; 32]),
                cid: Some(mail_domain::ContentId::parse("img1@mailo").unwrap()),
            },
        ],
    );
    round_trip_each(
        "SendState",
        vec![
            SendState::Editing,
            SendState::Queued,
            SendState::Sending,
            SendState::Scheduled { at: at(8) },
            SendState::Failed {
                reason: "550".to_owned(),
                retry: Retry::NeedsReauth,
            },
            SendState::Sent {
                at: at(7),
                message: Some(MessageId::from_uuid(uuid(5))),
            },
            SendState::Sent {
                at: at(7),
                message: None,
            },
        ],
    );
    round_trip_each("ReplyScope", vec![ReplyScope::Sender, ReplyScope::All]);
    round_trip("Draft", draft());
    round_trip("Template", template());
    round_trip_each(
        "Attendance",
        vec![
            Attendance::Accepted,
            Attendance::Tentative,
            Attendance::Declined,
        ],
    );
    round_trip(
        "InviteAnswer",
        InviteAnswer {
            message: MessageId::from_uuid(uuid(8)),
            attendance: Attendance::Declined,
            sequence: 0,
            comment: None,
            answered_at: at(9),
        },
    );
}

#[test]
fn state_types_round_trip() {
    round_trip_each("MailboxRole", MailboxRole::ALL.to_vec());
    round_trip_each(
        "MailboxSet",
        vec![
            MailboxSet::empty(),
            MailboxSet::only(MailboxRole::Inbox),
            MailboxRole::ALL.into_iter().collect::<MailboxSet>(),
        ],
    );
    round_trip_each("ReadState", vec![ReadState::Unread, ReadState::Read]);
    round_trip_each("Star", vec![Star::Unstarred, Star::Starred]);
    round_trip_each("Membership", vec![Membership::In, Membership::Out]);
    round_trip_each(
        "Attachments",
        vec![Attachments::None, Attachments::Present { count: 3 }],
    );
    round_trip_each("Pin", vec![Pin::Unpinned, Pin::Rank(-1)]);
    round_trip_each("Snooze", vec![Snooze::Inactive, Snooze::Until(at(9))]);
    round_trip_each(
        "LabelOrigin",
        vec![LabelOrigin::User, LabelOrigin::Provider],
    );
    round_trip_each("IsDefault", vec![IsDefault::Default, IsDefault::Alternate]);
    round_trip_each("Threading", vec![Threading::Threaded, Threading::Single]);
}

#[test]
fn id_types_round_trip() {
    round_trip("AccountId", account());
    round_trip("ThreadId", ThreadId::from_uuid(uuid(6)));
    round_trip("MessageId", MessageId::from_uuid(uuid(5)));
    round_trip("DraftId", DraftId::from_uuid(uuid(9)));
    round_trip("TemplateId", TemplateId::from_uuid(uuid(13)));
    round_trip("LabelId", LabelId::from_uuid(uuid(3)));
    round_trip("ViewId", ViewId::from_uuid(uuid(11)));
    round_trip("BlobHash", BlobHash::from_bytes([7; 32]));
    round_trip("IdentityId", IdentityId::from_uuid(uuid(2)));
    round_trip("ChangeId", ChangeId::from_uuid(uuid(12)));
    round_trip("OutboxId", OutboxId::from_i64(i64::MAX));

    // `#[serde(transparent)]`: an id is a bare string, not `{"0": "..."}`. A wrapper object
    // would make every id column in SQLite unqueryable.
    assert_eq!(
        serde_json::to_value(account()).expect("serialize"),
        serde_json::json!("01010101-0101-0101-0101-010101010101")
    );
    assert_eq!(
        serde_json::to_value(OutboxId::from_i64(7)).expect("serialize"),
        serde_json::json!(7)
    );
}

// ---------------------------------------------------------------------------------------
// Group 2 — shape assertions. A round trip alone would accept any stable encoding.
// ---------------------------------------------------------------------------------------

#[test]
fn mailbox_set_persists_as_role_names() {
    let set = MailboxSet::only(MailboxRole::Inbox).with(MailboxRole::Sent);
    let json = serde_json::to_value(set).expect("serialize");
    assert_eq!(
        json,
        serde_json::json!(["inbox", "sent"]),
        "MailboxSet must persist as an array of role names. The bitmask is an implementation \
         detail: a bare `5` in a SQLite column is unreadable, unqueryable, and silently \
         changes meaning the day a role is added to MailboxRole::ALL."
    );
    assert_eq!(
        serde_json::to_value(MailboxSet::empty()).expect("serialize"),
        serde_json::json!([])
    );
    // Order is `MailboxRole::ALL` order, not insertion order, so the encoding is canonical.
    let other: MailboxSet = [MailboxRole::Sent, MailboxRole::Inbox]
        .into_iter()
        .collect();
    assert_eq!(
        serde_json::to_value(other).expect("serialize"),
        serde_json::json!(["inbox", "sent"])
    );
    // And it reads names back, including a duplicate a hand-written row might carry.
    let parsed: MailboxSet =
        serde_json::from_str(r#"["sent","inbox","sent"]"#).expect("deserialize");
    assert_eq!(parsed, set);
}

#[test]
fn adjacently_tagged_enums_keep_their_tag() {
    // The `tag`/`content` pair is the persisted shape; internal tagging cannot represent
    // `RemoteRef::Pop(..)`-style newtype variants over non-maps, which is why §3 mandates it.
    assert_eq!(
        serde_json::to_value(RemoteRef::Pop {
            uidl: "UID-1".to_owned()
        })
        .expect("serialize"),
        serde_json::json!({"kind": "pop", "v": {"uidl": "UID-1"}})
    );
    assert_eq!(
        serde_json::to_value(Retry::Fatal).expect("serialize"),
        serde_json::json!({"kind": "fatal"})
    );
    assert_eq!(
        serde_json::to_value(ProtoOp::FetchCaps).expect("serialize"),
        serde_json::json!({"kind": "fetch_caps"})
    );
    // Fieldless enums are bare snake_case strings.
    assert_eq!(
        serde_json::to_value(Tls::StartTlsRequired).expect("serialize"),
        serde_json::json!("start_tls_required")
    );
}

#[test]
fn persisted_types_tolerate_unknown_fields() {
    // No `deny_unknown_fields` anywhere: a field added by a newer build must not turn a
    // downgrade into a hard startup failure.
    let json = r#"{"account":"01010101-0101-0101-0101-010101010101",
                   "path":"INBOX","future_field":42}"#;
    let parsed: MailboxRef = serde_json::from_str(json).expect("unknown field must be ignored");
    assert_eq!(parsed.path, "INBOX");
}

#[test]
fn presets_round_trip_and_carry_the_given_instant() {
    // A preset's output is persisted verbatim, so it is part of this suite.
    let gmail =
        mail_domain::presets::preset_for_issuer(OAuthIssuer::Google, "someone@gmail.com", at(3));
    round_trip("preset/gmail/plan", gmail.plan);
    round_trip("preset/gmail/caps", gmail.expected_caps.clone());
    assert_eq!(gmail.expected_caps.observed_at, at(3));

    let manual = mail_domain::presets::manual_pop3(
        "s1234567@example.edu",
        &mail_domain::presets::ManualPop3 {
            pop3: mail_domain::Endpoint {
                host: "pop.example.edu".to_owned(),
                port: 995,
                tls: mail_domain::Tls::Implicit,
            },
            smtp: mail_domain::Endpoint {
                host: "smtp.example.edu".to_owned(),
                port: 465,
                tls: mail_domain::Tls::Implicit,
            },
            login: Some("s1234567".to_owned()),
        },
    );
    round_trip("preset/manual_pop3/plan", manual.plan);
    round_trip("preset/manual_pop3/caps", manual.expected_caps);
}

// ---------------------------------------------------------------------------------------
// Group 3 — frozen fixtures.
//
// Each file below was written by an earlier build and must keep deserializing forever.
// APPEND-ONLY: if one fails, that is the finding — a persisted type just changed shape and
// every row already on disk stops loading. Add a new fixture; never edit an old one.
// ---------------------------------------------------------------------------------------

macro_rules! fixtures {
    ($($file:literal => $ty:ty = $value:expr),* $(,)?) => {
        /// Every fixture still parses as the type it was written from.
        #[test]
        fn frozen_fixtures_still_deserialize() {
            let dir = fixture_dir();
            let mut expected: Vec<&str> = Vec::new();
            $({
                expected.push($file);
                let path = dir.join($file);
                let text = std::fs::read_to_string(&path)
                    .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                let _parsed: $ty = serde_json::from_str(&text).unwrap_or_else(|e| panic!(
                    "{}: no longer deserializes as {}: {e}\n\
                     This is a schema break, not a test to fix. Do NOT edit the fixture.",
                    path.display(),
                    stringify!($ty),
                ));
            })*

            // A fixture nobody reads pins nothing, so the directory and the table must agree.
            let mut found: Vec<String> = std::fs::read_dir(&dir)
                .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
                .map(|entry| entry.expect("dir entry").file_name().to_string_lossy().into_owned())
                .filter(|name| name.ends_with(".json"))
                .collect();
            found.sort();
            let mut expected: Vec<String> = expected.into_iter().map(str::to_owned).collect();
            expected.sort();
            assert_eq!(found, expected, "every fixture must be listed in `fixtures!`");
        }

        /// Writes fixtures that do not exist yet, and **never** touches one that does.
        ///
        /// Run with `cargo test -p mail-domain --test domain -- --ignored serde::write_fixtures`
        /// after adding a new entry to `fixtures!`. Refusing to overwrite is what keeps the
        /// corpus append-only even when it is generated.
        #[test]
        #[ignore = "writes new fixture files; run by hand after adding an entry"]
        fn write_fixtures() {
            let dir = fixture_dir();
            std::fs::create_dir_all(&dir).expect("create fixtures dir");
            $({
                let path = dir.join($file);
                if path.exists() {
                    println!("keep  {}", path.display());
                } else {
                    let value: $ty = $value;
                    let json = serde_json::to_string_pretty(&value).expect("serialize fixture");
                    std::fs::write(&path, format!("{json}\n")).expect("write fixture");
                    println!("write {}", path.display());
                }
            })*
        }
    };
}

/// A draft's `openpgp` or `smime` on its own: what the mode fixtures hold.
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
struct Asked(#[serde(with = "mail_domain::protect::asked")] Option<Mode>);

fn fixture_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// The spellings of an issuer and an account id are stored data: a change here must fail where
/// the stored rows are, not at a user's first sync.
#[test]
fn issuers_and_account_ids_persist_as_the_rows_hold_them() {
    assert_eq!(
        serde_json::to_value(OAuthIssuer::Google).unwrap(),
        serde_json::json!("google")
    );
    assert_eq!(
        serde_json::to_value(OAuthIssuer::Microsoft).unwrap(),
        serde_json::json!("microsoft")
    );
    // An account id is the UUID's hyphenated lowercase text, as the `accounts` table, the rows
    // that name an account and every saved Space have always held it.
    let id = account_id_from_uuid(uuid(0xab));
    assert_eq!(id.to_string(), uuid(0xab).to_string());
    assert_eq!(
        serde_json::to_value(&id).unwrap(),
        serde_json::json!(uuid(0xab).to_string())
    );
    let from_old: AccountId =
        serde_json::from_str("\"67e55044-10b1-426f-9247-bb680e5fe0c8\"").unwrap();
    assert_eq!(from_old.as_str(), "67e55044-10b1-426f-9247-bb680e5fe0c8");
}

#[test]
fn an_account_id_is_a_lowercase_slug_of_at_most_64_bytes() {
    let (longest, too_long) = ("a".repeat(64), "a".repeat(65));
    for good in ["a", "0", "acct-a", "llama3.2", "a_b.c-d", longest.as_str()] {
        AccountId::parse(good).unwrap_or_else(|e| panic!("{good}: {e}"));
    }
    for bad in ["", "Acct", "-x", ".x", "a/b", "a b", too_long.as_str()] {
        AccountId::parse(bad).unwrap_err();
    }
    serde_json::from_str::<AccountId>("\"Not An Id\"").unwrap_err();
}

fixtures! {
    // The two OAuth issuers an `AccountPlan` can name, as stored: their spelling here is what every
    // saved OAuth account already holds.
    "auth_plans_oauth.json" => Vec<AuthPlan> = vec![
        AuthPlan::OAuth {
            issuer: OAuthIssuer::Google,
            scopes: vec!["https://mail.google.com/".to_owned()],
        },
        AuthPlan::OAuth {
            issuer: OAuthIssuer::Microsoft,
            scopes: vec!["https://outlook.office.com/IMAP.AccessAsUser.All".to_owned()],
        },
    ],
    "account_ids.json" => Vec<AccountId> = vec![
        account_id_from_uuid(uuid(1)),
        account_id_from_uuid(uuid(0xac)),
    ],
    "account_plan_gmail.json" => AccountPlan =
        presets::preset_for_issuer(OAuthIssuer::Google, "someone@gmail.com", at(3)).plan,
    // A Microsoft 365 account that sends through Graph rather than SMTP.
    "account_plan_graph.json" => AccountPlan = presets::send_through_graph(
        presets::microsoft_preset("me@contoso.example", at(3))
    ).plan,
    // A POP3 account that logs in with the local part of its address.
    "account_plan_local_part.json" => AccountPlan = AccountPlan {
        address: "s1234567@example.edu".to_owned(),
        incoming: Incoming::Pop3 {
            endpoint: Endpoint {
                host: "pop.example.edu".to_owned(),
                port: 995,
                tls: Tls::Implicit,
            },
            leave: LeaveOnServer::Keep,
        },
        outgoing: Outgoing::Smtp(Endpoint {
            host: "smtp.example.edu".to_owned(),
            port: 465,
            tls: Tls::Implicit,
        }),
        auth: AuthPlan::Password {
            username: Username::LocalPart,
            sasl: vec![SaslMech::Login, SaslMech::Plain],
        },
        identities: Vec::new(),
    },
    "account_plan_manual.json" => AccountPlan = AccountPlan {
        address: "me@example.test".to_owned(),
        incoming: Incoming::Pop3 {
            endpoint: Endpoint {
                host: "pop.example.test".to_owned(),
                port: 110,
                tls: Tls::StartTlsRequired,
            },
            leave: LeaveOnServer::DeleteAfterFetch,
        },
        outgoing: Outgoing::Smtp(Endpoint {
            host: "smtp.example.test".to_owned(),
            port: 587,
            tls: Tls::StartTlsRequired,
        }),
        auth: AuthPlan::Password {
            username: Username::Literal("login-name".to_owned()),
            sasl: vec![SaslMech::Plain],
        },
        identities: vec![identity()],
    },
    "account_caps_imap.json" => AccountCaps = caps(),
    "account_caps_pop3.json" => AccountCaps = AccountCaps {
        labels: ServerLabels::LocalOnly,
        threads: ServerThreads::Jwz,
        watch: WatchMode::Poll { every: Duration::from_secs(300) },
        archive: ArchiveMeans::MoveToFolder("Archive".to_owned()),
        folders: FolderRoles::default(),
        condstore: Condstore::Absent,
        move_ext: MoveExt::Absent,
        expunge: ExpungeMeans::Forbidden,
        top: Supported::Absent,
        pipelining: Supported::Absent,
        connections: ConnectionBudget::default(),
        observed_at: at(3),
    },
    "identity.json" => Identity = identity(),
    "remote_refs.json" => Vec<RemoteRef> = vec![
        imap_ref(),
        RemoteRef::Pop { uidl: "UID-1".to_owned() },
    ],
    "mailbox_ref.json" => MailboxRef = mailbox_ref(),
    "sync_cursors.json" => Vec<SyncCursor> = vec![imap_cursor(), SyncCursor::Pop],
    // JMAP: an account read and sent over one session URL, its addresses, and
    // its cursor. Additive variants; the files above are untouched.
    "account_plan_jmap.json" => AccountPlan =
        presets::jmap("me@example.test", "https://jmap.example.test/.well-known/jmap".parse().unwrap(), HttpAuth::Bearer).plan,
    "remote_refs_jmap.json" => Vec<RemoteRef> = vec![
        RemoteRef::Jmap { email_id: "Mf40b5f831".into() },
    ],
    "sync_cursors_jmap.json" => Vec<SyncCursor> = vec![
        SyncCursor::Jmap { email_state: "e42".to_owned(), mailbox_state: "m7".to_owned() },
    ],
    "uid_validity.json" => Vec<UidValidity> = vec![UidValidity::Same, UidValidity::Reset],
    "fetch_since.json" => Vec<FetchSince> = vec![
        FetchSince::Beginning,
        FetchSince::After { cursor: imap_cursor() },
    ],
    // Regenerated once, when `ProtoOp::Submit` gained `mail_from` and `rcpt_to`. The corpus is
    // append-only precisely so that a break like this cannot pass unnoticed, so the argument
    // for retiring the old file is recorded rather than assumed: the only writer of a stored
    // `ProtoOp` is `SqliteStore::queue`, fed by `resolve_intent`, which until that same commit
    // matched `SetFlags | SetMailbox | SetLabels` and nothing else. No `Submit` had ever been
    // written to any outbox, so no row of the old shape exists to be read back. The retired
    // content remains in git history.
    "proto_ops.json" => Vec<ProtoOp> = proto_ops(),
    "retries.json" => Vec<Retry> = vec![
        Retry::Now,
        Retry::After(Duration::from_secs(90)),
        Retry::NeedsReauth,
        Retry::Fatal,
    ],
    "filters.json" => Vec<Filter> = filters(),
    "view.json" => View = view(),
    "query.json" => Query = query(),
    "patch.json" => Patch = patch(),
    "actions.json" => Vec<Action> = actions(),
    "ingest.json" => Ingest = ingest(),
    // Gmail's thread id and inbox categories, added after the files above were frozen.
    "ingest_threads.json" => Ingest = Ingest {
        provider_threads: vec![(imap_ref(), "1876965017123110734".to_owned())],
        ..ingest()
    },
    "filter_category.json" => Vec<Filter> = Category::ALL.into_iter().map(Filter::Category).collect(),
    // Who wrote, who is a VIP now, and who was copied, added after the files above were frozen.
    "filters_people.json" => Vec<Filter> = vec![
        Filter::FromAddress("ada@example.test".parse().unwrap()),
        Filter::Vip,
        Filter::Cc(TextMatch::Contains("bob".to_owned())),
    ],
    "message.json" => Message = message(),
    "thread.json" => Thread = thread(),
    "label.json" => Label = label(),
    "draft.json" => Draft = draft(),
    // Muting a conversation (plan item 3). `thread.json` predates `ThreadSummary::mute` and must
    // keep loading as unmuted; these pin the field, the op and the change in their own spelling.
    "thread_muted.json" => Thread = muted_thread(),
    "actions_mute.json" => Vec<Action> = mute_actions(),
    "patch_mute.json" => Patch = mute_patch(),
    // Written when drafts gained `receipt`. `draft.json` above predates the field and must keep
    // loading as `Unrequested`; this one pins the field's own spelling.
    "draft_receipt.json" => Draft = Draft { receipt: ReceiptRequest::Requested, ..draft() },
    "receipt_answers.json" => Vec<ReceiptAnswer> = vec![ReceiptAnswer::Sent, ReceiptAnswer::Declined],
    // The keyword op, added after `proto_ops.json` was frozen.
    "proto_ops_keywords.json" => Vec<ProtoOp> = vec![ProtoOp::AddKeyword {
        remotes: vec![imap_ref()],
        keyword: Keyword::MdnSent,
    }],
    // Delete forever (plan item 4), added after the files above were frozen: the op, its kind in a
    // view's hover strip, and the outbox row that carries it to the server.
    "actions_destroy.json" => Vec<Action> = vec![Action {
        target: Target::Threads(vec![ThreadId::from_uuid(uuid(6))]),
        op: Op::Destroy,
    }],
    "proto_ops_destroy.json" => Vec<ProtoOp> = vec![ProtoOp::Destroy {
        remotes: vec![
            imap_ref(),
            RemoteRef::Pop { uidl: "UID-1".to_owned() },
            RemoteRef::Graph { mailbox: "Deleted Items".to_owned(), id: "AAMk-1".to_owned() },
            RemoteRef::Jmap { email_id: "Mf40b5f831".into() },
        ],
    }],
    "op_kinds_destroy.json" => Vec<OpKind> = vec![OpKind::Trash, OpKind::Destroy],
    // Remind me if no reply (plan item 8), added after the files above were frozen. `thread.json`
    // and `thread_muted.json` predate `ThreadSummary::follow_up` and must keep loading with no
    // reminder; these pin the field, its three states, the op, its kind and the change.
    "thread_follow_up.json" => Thread = waiting_thread(),
    "follow_ups.json" => Vec<FollowUp> = follow_ups(),
    "actions_follow_up.json" => Vec<Action> = follow_up_actions(),
    "patch_follow_up.json" => Patch = follow_up_patch(),
    "op_kinds_follow_up.json" => Vec<OpKind> = vec![OpKind::Snooze, OpKind::FollowUp],
    "send_states.json" => Vec<SendState> = vec![
        SendState::Editing,
        SendState::Queued,
        SendState::Sending,
        SendState::Failed { reason: "550 rejected".to_owned(), retry: Retry::NeedsReauth },
        SendState::Sent { at: at(7), message: Some(MessageId::from_uuid(uuid(5))) },
        SendState::Sent { at: at(7), message: None },
    ],
    // Send later: a send held in the outbox until a time the user chose.
    "send_states_scheduled.json" => Vec<SendState> = vec![SendState::Scheduled { at: at(8) }],
    "template.json" => Template = template(),
    "mailbox_sets.json" => Vec<MailboxSet> = vec![
        MailboxSet::empty(),
        MailboxSet::only(MailboxRole::Inbox),
        MailboxRole::ALL.into_iter().collect(),
    ],
    "folders.json" => Vec<Folder> = folders(),
    "proto_ops_folders.json" => Vec<ProtoOp> = folder_ops(),
    "patch_folders.json" => Patch = folder_patch(),
    // `Append` carried a `MailboxRole` until import needed flags no role implies; the old
    // shape is still in `proto_ops.json` and must keep reading. This is the new one.
    "proto_ops_append.json" => Vec<ProtoOp> = vec![ProtoOp::Append {
        mailbox: mailbox_ref(),
        flags: vec![SystemFlag::Seen, SystemFlag::Flagged],
        date: Some(at(4)),
        raw: BlobHash::from_bytes([7; 32]),
    }],
    // The local-only account imported mail lands in.
    "account_plan_local.json" => AccountPlan = presets::local_folders(at(3)).plan,
    // Rules and vacation replies, and the op that files into a folder.
    "rules.json" => Vec<Rule> = rules(),
    "vacation.json" => Vacation = vacation(),
    "proto_ops_file.json" => Vec<ProtoOp> = vec![ProtoOp::File {
        remotes: vec![imap_ref()],
        folder: "Money/Bills".to_owned(),
    }],
    // Copy to a folder, added after the files above were frozen: the op, and the outbox row that
    // carries it to the server.
    "actions_copy.json" => Vec<Action> = vec![Action {
        target: Target::Messages(vec![MessageId::from_uuid(uuid(8))]),
        op: Op::Copy(LabelId::from_uuid(uuid(3))),
    }],
    "proto_ops_copy.json" => Vec<ProtoOp> = vec![ProtoOp::Copy {
        remotes: vec![
            imap_ref(),
            RemoteRef::Graph { mailbox: "INBOX".to_owned(), id: "AAMk-2".to_owned() },
            RemoteRef::Jmap { email_id: "Mf40b5f831".into() },
        ],
        folder: "Money/Bills".to_owned(),
    }],
    "message_keys.json" => Vec<MessageKey> = vec![
        MessageKey::Rfc(rfc("abc@example.test")),
        MessageKey::Gmail(1),
        MessageKey::Synthetic([7u8; 32]),
    ],
    // Calendar invitations: the answer the store keeps per message.
    "attendances.json" => Vec<Attendance> = vec![
        Attendance::Accepted,
        Attendance::Tentative,
        Attendance::Declined,
    ],
    "invite_answer.json" => InviteAnswer = InviteAnswer {
        message: MessageId::from_uuid(uuid(8)),
        attendance: Attendance::Tentative,
        sequence: 2,
        comment: Some("might be late".to_owned()),
        answered_at: at(9),
    },
    // Microsoft Graph as an incoming protocol.
    "graph_incoming.json" => Vec<Incoming> = vec![Incoming::Graph],
    "graph_remote_refs.json" => Vec<RemoteRef> = vec![graph_ref()],
    "graph_sync_cursors.json" => Vec<SyncCursor> = vec![graph_cursor()],
    // OpenPGP. `draft.json` predates the draft's field and keeps loading as
    // `None`; this pins the field's own spelling.
    "draft_openpgp.json" => Draft = Draft { openpgp: Some(Mode::SignAndEncrypt), ..draft() },
    // Templates carry it too; `template.json` predates the field and loads as plain.
    "template_openpgp.json" => Template = Template { openpgp: Some(Mode::Encrypt), ..template() },
    "openpgp_modes.json" => Vec<Asked> = vec![
        Asked(None),
        Asked(Some(Mode::Sign)),
        Asked(Some(Mode::Encrypt)),
        Asked(Some(Mode::SignAndEncrypt)),
    ],
    "pgp_key.json" => PgpKey = pgp_key(),
    "autocrypt_peer.json" => AutocryptPeer = AutocryptPeer {
        address: "peer@example.test".to_owned(),
        last_seen: Some(at(6)),
        autocrypt_timestamp: Some(at(5)),
        key: Some(fingerprint()),
        prefer_encrypt: PreferEncrypt::Mutual,
        gossip_timestamp: None,
        gossip_key: None,
    },
    "verifications.json" => Vec<Verification> = vec![
        Verification::NoSignature,
        Verification::Good {
            signer: fingerprint(),
            trust: KeyTrust::Verified,
            coverage: Coverage::Whole,
        },
        Verification::Bad { coverage: Coverage::Part },
        Verification::UnknownKey { issuer: KeyId::from([0xAB; 8]), coverage: Coverage::Whole },
    ],
    // The verdicts a good-looking signature can fall short with (2026-12-12): revoked since,
    // a revocation not checked, and not accepted, with each reason.
    "verifications_withdrawn.json" => Vec<Verification> = vec![
        Verification::Revoked { signer: fingerprint(), coverage: Coverage::Whole },
        Verification::RevocationUnverified { signer: fingerprint(), coverage: Coverage::Part },
        Verification::Invalid {
            signer: fingerprint(),
            problem: SignatureProblem::WrongType,
            coverage: Coverage::Whole,
        },
        Verification::Invalid {
            signer: fingerprint(),
            problem: SignatureProblem::NoCreationTime,
            coverage: Coverage::Whole,
        },
        Verification::Invalid {
            signer: fingerprint(),
            problem: SignatureProblem::MadeInTheFuture,
            coverage: Coverage::Whole,
        },
        Verification::Invalid {
            signer: fingerprint(),
            problem: SignatureProblem::Expired,
            coverage: Coverage::Whole,
        },
        Verification::Invalid {
            signer: fingerprint(),
            problem: SignatureProblem::KeyCannotSign,
            coverage: Coverage::Whole,
        },
        Verification::Invalid {
            signer: fingerprint(),
            problem: SignatureProblem::KeyNotYetValid,
            coverage: Coverage::Whole,
        },
        Verification::Invalid {
            signer: fingerprint(),
            problem: SignatureProblem::KeyExpired,
            coverage: Coverage::Whole,
        },
        Verification::Invalid {
            signer: fingerprint(),
            problem: SignatureProblem::KeyRevoked,
            coverage: Coverage::Whole,
        },
        Verification::Invalid {
            signer: fingerprint(),
            problem: SignatureProblem::WeakHash,
            coverage: Coverage::Part,
        },
    ],
    "encryptions.json" => Vec<Encryption> = vec![
        Encryption::NotEncrypted,
        Encryption::Decrypted,
        Encryption::CannotDecrypt { to: vec![KeyId::from([0xCD; 8])] },
        Encryption::Locked { key: fingerprint() },
        Encryption::Unreadable { why: "modification detected".to_owned() },
    ],
    // S/MIME. `draft_openpgp.json` predates the field and loads as plain.
    "draft_smime.json" => Draft = Draft { smime: Some(Mode::SignAndEncrypt), ..draft() },
    "template_smime.json" => Template = Template { smime: Some(Mode::Sign), ..template() },
    "smime_modes.json" => Vec<Asked> = vec![
        Asked(None),
        Asked(Some(Mode::Sign)),
        Asked(Some(Mode::Encrypt)),
        Asked(Some(Mode::SignAndEncrypt)),
    ],
    "smime_cert.json" => SmimeCert = smime_cert(),
    // The key's own dates (10.16's migration, for the window). `pgp_key.json` predates them and
    // loads with neither.
    "pgp_key_dated.json" => PgpKey = PgpKey {
        created: Some(at(2)),
        expires: Some(at(30)),
        ..pgp_key()
    },
    // A certificate with an extension marked critical that is not processed (2026-12-12).
    "smime_cert_problem_critical.json" => Vec<CertProblem> = vec![
        CertProblem::CriticalExtension { extension: "2.5.29.30".to_owned() },
    ],
    "smime_verifications.json" => Vec<SmimeVerification> = vec![
        SmimeVerification::NoSignature,
        SmimeVerification::Good { signer: cert_fingerprint(), coverage: Coverage::Whole },
        SmimeVerification::Doubtful {
            signer: cert_fingerprint(),
            problems: vec![
                CertProblem::Untrusted,
                CertProblem::Expired { not_after: at(3) },
                CertProblem::NotYetValid { not_before: at(4) },
                CertProblem::NotForEmail,
                CertProblem::NotFrom { from: "a@example.test".to_owned() },
            ],
            coverage: Coverage::Part,
        },
        SmimeVerification::Bad { why: BadSignature::Altered, coverage: Coverage::Whole },
        SmimeVerification::Bad { why: BadSignature::Forged, coverage: Coverage::Whole },
        SmimeVerification::Bad {
            why: BadSignature::Weak { algorithm: "SHA-1".to_owned() },
            coverage: Coverage::Whole,
        },
        SmimeVerification::Bad {
            why: BadSignature::Unsupported { algorithm: "1.2.3".to_owned() },
            coverage: Coverage::Whole,
        },
        SmimeVerification::Bad {
            why: BadSignature::Malformed { why: "truncated".to_owned() },
            coverage: Coverage::Whole,
        },
        SmimeVerification::UnknownSigner { coverage: Coverage::Whole },
    ],
    "smime_encryptions.json" => Vec<SmimeEncryption> = vec![
        SmimeEncryption::NotEncrypted,
        SmimeEncryption::Decrypted,
        SmimeEncryption::CannotDecrypt { to: vec!["serial 01 from CN=CA".to_owned()] },
        SmimeEncryption::Unreadable { why: "3DES".to_owned() },
    ],
    "smime_encryptions_authenticated.json" => Vec<SmimeEncryption> = vec![
        SmimeEncryption::DecryptedAuthenticated,
    ],
    // Drafts kept on the server: the upload that replaces a draft's copy in Drafts, and the
    // removal once it is sent or discarded, as the outbox rows that carry them.
    "proto_ops_server_drafts.json" => Vec<ProtoOp> = vec![
        ProtoOp::KeepDraft {
            draft: DraftId::from_uuid(uuid(9)),
            mailbox: MailboxRef { account: account(), path: "Drafts".to_owned() },
            message_id: "00000000-0000-4000-8000-000000000009@example.test".to_owned(),
        },
        ProtoOp::DropDraft {
            draft: DraftId::from_uuid(uuid(9)),
            mailbox: MailboxRef { account: account(), path: "Drafts".to_owned() },
            message_id: "00000000-0000-4000-8000-000000000009@example.test".to_owned(),
        },
    ],
    // A draft's priority and its request for delivery reports, added after the files above were
    // frozen: `draft.json` and the rest predate both and load as Normal, asking for none, and
    // `proto_ops.json`'s submission predates the request it now carries.
    "draft_priority.json" => Draft = Draft {
        priority: Priority::High,
        delivery: DeliveryReport::Requested,
        automatic: false,
        ..draft()
    },
    "priorities.json" => Vec<Priority> = Priority::ALL.to_vec(),
    "proto_ops_delivery.json" => Vec<ProtoOp> = vec![ProtoOp::Submit {
        draft: DraftId::from_uuid(uuid(9)),
        raw: BlobHash::from_bytes([7; 32]),
        mail_from: "me@example.test".to_owned(),
        rcpt_to: vec!["to@example.test".to_owned()],
        delivery: DeliveryReport::Requested,
    }],
    // An image shown in the body, by its `Content-ID`. `draft.json` predates the field and its
    // attachment loads as a file.
    "draft_inline_image.json" => Draft = Draft {
        html: Some("<p>yes</p><img alt=\"\" src=\"cid:img1@mailo\">".to_owned()),
        attachments: vec![PendingAttachment {
            name: "photo.png".to_owned(),
            mime: ::mime::IMAGE_PNG,
            blob: BlobHash::from_bytes([10; 32]),
            cid: Some(mail_domain::ContentId::parse("img1@mailo").unwrap()),
        }],
        ..draft()
    },
    // Sizes and relative dates (search operators), added after `filters.json` was frozen.
    "filters_more.json" => Vec<Filter> = vec![
        Filter::Larger(5_000_000),
        Filter::Smaller(1_000),
        Filter::NewerThan(7),
        Filter::OlderThan(365),
    ],
    // Flag colours, added after every file above was frozen: the seven words, a message and a
    // thread flagged orange, the op and the change, the outbox row and a survey's colours.
    "hues.json" => Vec<Hue> = Hue::ALL.to_vec(),
    "message_flagged.json" => Message = Message { flag: Hue::Orange, ..message() },
    "thread_flagged.json" => Thread = Thread {
        summary: ThreadSummary { flag: Hue::Orange, ..summary() },
        ..thread()
    },
    "actions_flag.json" => Vec<Action> = vec![Action {
        target: Target::Threads(vec![ThreadId::from_uuid(uuid(6))]),
        op: Op::Flag(Hue::Orange),
    }],
    "patch_flag.json" => Patch = Patch {
        id: ChangeId::from_uuid(uuid(9)),
        changes: vec![
            Change::MessageStar(MessageId::from_uuid(uuid(4)), Star::Starred),
            Change::MessageFlag(MessageId::from_uuid(uuid(4)), Hue::Orange),
        ],
    },
    "proto_ops_flag.json" => Vec<ProtoOp> = vec![ProtoOp::SetFlag {
        remotes: vec![imap_ref()],
        hue: Hue::Purple,
    }],
    "ingest_flag_colors.json" => Ingest = Ingest {
        flag_colors: vec![(imap_ref(), Hue::Gray)],
        ..ingest()
    },
    // Labels as keywords on a plain IMAP server, added after the caps files above were frozen.
    "account_caps_keywords.json" => AccountCaps = AccountCaps {
        labels: ServerLabels::Keywords,
        ..caps()
    },
    // The actions added after `rules.json` was frozen.
    "rule_actions_more.json" => Vec<RuleAction> = vec![
        RuleAction::MarkUnread,
        RuleAction::Notify,
        RuleAction::Forward("ada@example.com".to_owned()),
        RuleAction::Reply("Away".to_owned()),
    ],
}

fn cert_fingerprint() -> email_crypto::smime::Fingerprint {
    email_crypto::smime::Fingerprint::from([0x5A; 32])
}

fn smime_cert() -> SmimeCert {
    SmimeCert {
        fingerprint: cert_fingerprint(),
        subject: "CN=Peer,E=peer@example.test".to_owned(),
        issuer: "CN=Example CA".to_owned(),
        serial: "0A1B".to_owned(),
        emails: vec!["peer@example.test".to_owned()],
        not_before: at(1),
        not_after: at(20),
        der: vec![0x30, 0x82],
        chain: vec![vec![0x30, 0x81]],
        source: CertSource::Received,
        first_seen: at(4),
        last_seen: at(6),
        trust: KeyTrust::Unverified,
        secret: SecretHeld::Absent,
    }
}

#[test]
fn smime_values_round_trip_and_a_certificate_fingerprint_persists_as_its_hex() {
    round_trip("SmimeCert", smime_cert());
    round_trip_each(
        "CertSource",
        vec![
            CertSource::Identity,
            CertSource::Imported,
            CertSource::Received,
        ],
    );
    assert_eq!(
        serde_json::to_value(cert_fingerprint()).unwrap(),
        serde_json::json!("5A".repeat(32))
    );
}

/// The draft writes each protection under its own field, as the spelling of the mode alone. Both
/// fields share the four spellings, and a draft is read back from what it wrote.
#[test]
fn a_draft_writes_every_protection_under_the_name_of_its_scheme() {
    let spellings = [
        (None, None, "none"),
        (Some(Mode::Sign), Some(Mode::Sign), "sign"),
        (Some(Mode::Encrypt), Some(Mode::Encrypt), "encrypt"),
        (
            Some(Mode::SignAndEncrypt),
            Some(Mode::SignAndEncrypt),
            "sign_and_encrypt",
        ),
    ];
    for (openpgp, smime, word) in spellings {
        let only_pgp = Draft { openpgp, ..draft() };
        let value = serde_json::to_value(&only_pgp).unwrap();
        assert_eq!(value["openpgp"], word);
        assert_eq!(value["smime"], "none");
        assert_eq!(serde_json::from_value::<Draft>(value).unwrap(), only_pgp);

        let only_smime = Draft { smime, ..draft() };
        let value = serde_json::to_value(&only_smime).unwrap();
        assert_eq!(value["openpgp"], "none");
        assert_eq!(value["smime"], word);
        assert_eq!(serde_json::from_value::<Draft>(value).unwrap(), only_smime);
    }
}

#[test]
fn a_draft_from_before_smime_loads_as_plain() {
    let old: Draft = serde_json::from_str(
        &std::fs::read_to_string(fixture_dir().join("draft_openpgp.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(old.smime, None);
    assert_eq!(old.openpgp, Some(Mode::SignAndEncrypt));
}

fn fingerprint() -> Fingerprint {
    "0123456789ABCDEF0123456789ABCDEF01234567"
        .parse()
        .expect("literal fingerprint")
}

fn pgp_key() -> PgpKey {
    PgpKey {
        fingerprint: fingerprint(),
        key_ids: vec![fingerprint().key_id(), KeyId::from([0x11; 8])],
        user_ids: vec!["Peer <peer@example.test>".to_owned()],
        emails: vec!["peer@example.test".to_owned()],
        key: vec![0x99, 0x00, 0x33],
        source: KeySource::Autocrypt,
        first_seen: at(4),
        last_seen: at(6),
        trust: KeyTrust::Unverified,
        secret: SecretHeld::Absent,
        created: None,
        expires: None,
    }
}

#[test]
fn openpgp_values_round_trip_and_a_fingerprint_persists_as_its_hex() {
    round_trip("PgpKey", pgp_key());
    round_trip_each(
        "KeySource",
        vec![
            KeySource::Generated,
            KeySource::Imported,
            KeySource::Wkd,
            KeySource::Autocrypt,
            KeySource::Gossip,
        ],
    );
    assert_eq!(
        serde_json::to_value(fingerprint()).unwrap(),
        serde_json::json!("0123456789ABCDEF0123456789ABCDEF01234567")
    );
    assert!(serde_json::from_value::<Fingerprint>(serde_json::json!("0123")).is_err());
    assert_eq!(
        serde_json::to_value(KeyId::from([0xAB; 8])).unwrap(),
        serde_json::json!("ABABABABABABABAB")
    );
    assert_eq!(
        serde_json::to_value(cert_fingerprint()).unwrap(),
        serde_json::json!("5A".repeat(32))
    );
    assert_eq!(
        serde_json::to_value(PreferEncrypt::Mutual).unwrap(),
        serde_json::json!("mutual")
    );
    assert_eq!(
        serde_json::to_value(Coverage::Part).unwrap(),
        serde_json::json!("part")
    );
}

#[test]
fn a_draft_from_before_openpgp_loads_as_plain() {
    let old: Draft = serde_json::from_str(
        &std::fs::read_to_string(fixture_dir().join("draft_receipt.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(old.openpgp, None);
}

#[test]
fn a_draft_and_a_submission_from_before_priorities_ask_nothing() {
    let old: Draft = serde_json::from_str(
        &std::fs::read_to_string(fixture_dir().join("draft_smime.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(old.priority, Priority::Normal);
    assert_eq!(old.delivery, DeliveryReport::Unrequested);
    let ops: Vec<ProtoOp> = serde_json::from_str(
        &std::fs::read_to_string(fixture_dir().join("proto_ops.json")).unwrap(),
    )
    .unwrap();
    let delivery: Vec<DeliveryReport> = ops
        .iter()
        .filter_map(|op| match op {
            ProtoOp::Submit { delivery, .. } => Some(*delivery),
            _ => None,
        })
        .collect();
    assert_eq!(delivery, [DeliveryReport::Unrequested]);
}

/// `RemoteIntent` is not persisted today — `Store::enqueue` resolves it to a `ProtoOp` before
/// anything reaches SQLite — but it is `Serialize`, so its shape is pinned here to keep the
/// adjacent-tagging convention honest if that ever changes.
#[test]
fn remote_intent_round_trips() {
    let m = MessageId::generate();
    let l = LabelId::generate();
    for value in [
        RemoteIntent::SetFlags {
            messages: vec![m],
            read: Some(ReadState::Read),
            star: None,
        },
        RemoteIntent::SetMailbox {
            messages: vec![m],
            role: MailboxRole::Archive,
        },
        RemoteIntent::SetLabels {
            messages: vec![m],
            add: vec![l],
            remove: Vec::new(),
        },
        RemoteIntent::AddKeyword {
            messages: vec![m],
            keyword: Keyword::MdnSent,
        },
        RemoteIntent::File {
            messages: vec![m],
            label: l,
        },
        RemoteIntent::Destroy { messages: vec![m] },
        RemoteIntent::KeepDraft {
            draft: DraftId::generate(),
            mailbox: mailbox_ref(),
            message_id: "d@example.test".to_owned(),
        },
        RemoteIntent::DropDraft {
            draft: DraftId::generate(),
            mailbox: mailbox_ref(),
            message_id: "d@example.test".to_owned(),
        },
        RemoteIntent::Copy {
            messages: vec![m],
            label: l,
        },
    ] {
        let json = serde_json::to_value(&value).expect("serialize");
        assert!(
            json.get("kind").is_some() && json.get("v").is_some(),
            "adjacent tagging: {json}"
        );
        let back: RemoteIntent = serde_json::from_value(json).expect("deserialize");
        assert_eq!(back, value);
    }
}

/// Grouping is a different axis from columns, and the type has to say so.
///
/// `group_by: Option<Property>` could not express "group by read state" or "group by label" —
/// two of the groupings a mail client most obviously wants — because the field was typed as the
/// thing we had rather than the thing we needed.
#[test]
fn group_key_round_trips_every_variant() {
    for value in [
        GroupKey::Property(Property::Date),
        GroupKey::Read,
        GroupKey::Star,
        GroupKey::Label(LabelId::generate()),
        GroupKey::Mailbox,
    ] {
        let json = serde_json::to_value(&value).expect("serialize");
        assert!(
            json.get("kind").is_some(),
            "adjacent tagging, like every other persisted enum: {json}"
        );
        let back: GroupKey = serde_json::from_value(json).expect("deserialize");
        assert_eq!(back, value);
    }
}

#[test]
fn folder_types_round_trip() {
    round_trip_each("Folder", folders());
    round_trip_each("ProtoOp::Folder", folder_ops());
    round_trip("folder Patch", folder_patch());
    round_trip(
        "RemoteIntent::Folder",
        RemoteIntent::Folder(FolderWork::Create {
            path: "Receipts".to_owned(),
        }),
    );
}

#[test]
fn jmap_types_round_trip() {
    round_trip_each("HttpAuth", vec![HttpAuth::Basic, HttpAuth::Bearer]);
    round_trip(
        "Incoming::Jmap",
        Incoming::Jmap {
            session: "https://jmap.example.test/.well-known/jmap"
                .parse()
                .unwrap(),
            auth: HttpAuth::Basic,
        },
    );
    round_trip("Outgoing::Jmap", Outgoing::Jmap);
    round_trip(
        "RemoteRef::Jmap",
        RemoteRef::Jmap {
            email_id: "Mf40b5f831".into(),
        },
    );
    round_trip(
        "SyncCursor::Jmap",
        SyncCursor::Jmap {
            email_state: "e42".to_owned(),
            mailbox_state: "m7".to_owned(),
        },
    );
}

/// A conversation written before muting existed was not muted, and still loads saying so.
#[test]
fn a_thread_from_before_mute_is_unmuted() {
    let text = std::fs::read_to_string(fixture_dir().join("thread.json")).expect("fixture");
    assert!(!text.contains("mute"), "the fixture must predate the field");
    let thread: Thread = serde_json::from_str(&text).expect("still deserializes");
    assert_eq!(thread.summary.mute, Mute::Unmuted);
    // And the value it now reads as is the old one with nothing else changed.
    assert_eq!(thread, self::thread());
}

/// Mute's persisted spellings: a fieldless enum as a bare string, and the op and the change
/// adjacently tagged like every other.
#[test]
fn mute_is_spelled_as_its_name() {
    assert_eq!(
        serde_json::to_value(Mute::Muted).unwrap(),
        serde_json::json!("muted")
    );
    assert_eq!(
        serde_json::to_value(Mute::Unmuted).unwrap(),
        serde_json::json!("unmuted")
    );
    assert_eq!(
        serde_json::to_value(Op::SetMute(Mute::Muted)).unwrap(),
        serde_json::json!({"kind": "set_mute", "v": "muted"})
    );
    assert_eq!(
        serde_json::to_value(OpKind::Mute).unwrap(),
        serde_json::json!("mute")
    );
    assert_eq!(
        serde_json::to_value(Change::ThreadMute(
            ThreadId::from_uuid(uuid(6)),
            Mute::Muted
        ))
        .unwrap(),
        serde_json::json!({"kind": "thread_mute", "v": [uuid(6).to_string(), "muted"]})
    );
    round_trip("Thread/muted", muted_thread());
    round_trip_each("Action/mute", mute_actions());
    round_trip("Patch/mute", mute_patch());
}

/// A conversation written before reminders existed had none, and still loads saying so — from
/// the oldest thread fixture and from the one written when muting arrived.
#[test]
fn a_thread_from_before_follow_ups_has_no_reminder() {
    for (name, expected) in [
        ("thread.json", self::thread()),
        ("thread_muted.json", muted_thread()),
    ] {
        let text = std::fs::read_to_string(fixture_dir().join(name)).expect("fixture");
        assert!(
            !text.contains("follow_up"),
            "{name}: the fixture must predate the field"
        );
        let thread: Thread = serde_json::from_str(&text).expect("still deserializes");
        assert_eq!(thread.summary.follow_up, FollowUp::Inactive, "{name}");
        assert_eq!(thread, expected, "{name}: nothing else changed");
    }
}

/// A follow-up's persisted spellings: adjacently tagged, the instants named, and the op and the
/// change tagged like every other.
#[test]
fn a_follow_up_is_spelled_with_its_two_instants() {
    let set = serde_json::to_value(at(2)).unwrap();
    let due = serde_json::to_value(at(9)).unwrap();
    assert_eq!(
        serde_json::to_value(FollowUp::Inactive).unwrap(),
        serde_json::json!({"kind": "inactive"})
    );
    assert_eq!(
        serde_json::to_value(FollowUp::Until {
            at: at(9),
            set: at(2)
        })
        .unwrap(),
        serde_json::json!({"kind": "until", "v": {"at": due, "set": set}})
    );
    assert_eq!(
        serde_json::to_value(FollowUp::Returned {
            at: at(9),
            set: at(2)
        })
        .unwrap(),
        serde_json::json!({"kind": "returned", "v": {"at": due, "set": set}})
    );
    assert_eq!(
        serde_json::to_value(Op::SetFollowUp(FollowUp::Inactive)).unwrap(),
        serde_json::json!({"kind": "set_follow_up", "v": {"kind": "inactive"}})
    );
    assert_eq!(
        serde_json::to_value(OpKind::FollowUp).unwrap(),
        serde_json::json!("follow_up")
    );
    assert_eq!(
        serde_json::to_value(Change::ThreadFollowUp(
            ThreadId::from_uuid(uuid(6)),
            FollowUp::Inactive
        ))
        .unwrap(),
        serde_json::json!({"kind": "thread_follow_up", "v": [uuid(6).to_string(), {"kind": "inactive"}]})
    );
    round_trip("Thread/follow_up", waiting_thread());
    round_trip_each("FollowUp", follow_ups());
    round_trip_each("Action/follow_up", follow_up_actions());
    round_trip("Patch/follow_up", follow_up_patch());
}

/// A draft written before inline images existed carries files only, and a file on it is still
/// written without a `cid`, so rows on disk keep the shape they had.
#[test]
fn a_draft_from_before_inline_images_carries_files() {
    let text = std::fs::read_to_string(fixture_dir().join("draft.json")).expect("fixture");
    assert!(!text.contains("cid"), "the fixture must predate the field");
    let draft: Draft = serde_json::from_str(&text).expect("still deserializes");
    assert!(draft.attachments.iter().all(|a| a.cid.is_none()));
    let written = serde_json::to_string(&draft.attachments).expect("serializes");
    assert!(!written.contains("cid"), "{written}");
}

/// A draft written before receipts existed did not ask for one, and still loads saying so.
#[test]
fn a_draft_from_before_receipts_asks_for_none() {
    let text = std::fs::read_to_string(fixture_dir().join("draft.json")).expect("fixture");
    assert!(
        !text.contains("receipt"),
        "the fixture must predate the field"
    );
    let draft: Draft = serde_json::from_str(&text).expect("still deserializes");
    assert_eq!(draft.receipt, ReceiptRequest::Unrequested);
}

/// `MailboxRole::as_str` is the persisted name: the SQL layer matches it against what serde
/// wrote, so the two must never drift apart.
#[test]
fn mailbox_role_word_is_its_serde_name() {
    for role in MailboxRole::ALL {
        let json = serde_json::to_string(&role).unwrap();
        assert_eq!(json, format!("\"{}\"", role.as_str()));
        assert_eq!(role.to_string(), role.as_str());
        assert_eq!(role.as_str().parse(), Ok(role));
    }
}

/// A message and a thread written before flags had colours were red if flagged at all, and still
/// load saying so; the colour's own spellings are a bare word, and the op, the change and the
/// outbox row are tagged like every other.
#[test]
fn a_flag_from_before_colours_is_red_and_a_colour_is_its_word() {
    for name in ["message.json", "thread.json"] {
        let text = std::fs::read_to_string(fixture_dir().join(name)).expect("fixture");
        assert!(
            !text.contains("\"flag\""),
            "{name}: the fixture must predate the field"
        );
    }
    let message: Message = serde_json::from_str(
        &std::fs::read_to_string(fixture_dir().join("message.json")).expect("fixture"),
    )
    .expect("still deserializes");
    assert_eq!(message.flag, Hue::Red);
    let thread: Thread = serde_json::from_str(
        &std::fs::read_to_string(fixture_dir().join("thread.json")).expect("fixture"),
    )
    .expect("still deserializes");
    assert_eq!(thread.summary.flag, Hue::Red);

    assert_eq!(
        serde_json::to_value(Op::Flag(Hue::Gray)).unwrap(),
        serde_json::json!({"kind": "flag", "v": "gray"})
    );
    assert_eq!(
        serde_json::to_value(Change::MessageFlag(
            MessageId::from_uuid(uuid(4)),
            Hue::Blue
        ))
        .unwrap(),
        serde_json::json!({"kind": "message_flag", "v": [uuid(4).to_string(), "blue"]})
    );
    round_trip_each("Hue", Hue::ALL.to_vec());
    round_trip(
        "RemoteIntent::SetFlag",
        RemoteIntent::SetFlag {
            messages: vec![MessageId::from_uuid(uuid(4))],
            hue: Hue::Yellow,
        },
    );
    round_trip(
        "ProtoOp::SetFlag",
        ProtoOp::SetFlag {
            remotes: vec![imap_ref()],
            hue: Hue::Green,
        },
    );
    round_trip("ServerLabels::Keywords", ServerLabels::Keywords);
}

/// `Outgoing` is stored in the account plan as a `kind` tag with the SMTP server in `v`, and the
/// ways of sending that have no server of their own are the tag alone. The tag is what stored
/// plans say, so a refactor of the type must not move it.
#[test]
fn outgoing_is_stored_as_a_kind_with_its_server_in_v() {
    let smtp = Outgoing::Smtp(Endpoint {
        host: "smtp.example.test".to_owned(),
        port: 465,
        tls: Tls::Implicit,
    });
    let server = smtp
        .server()
        .map(|server| (server.host.as_str(), server.port, server.tls));
    assert_eq!(server, Some(("smtp.example.test", 465, Tls::Implicit)));
    for (value, json) in [
        (
            smtp,
            serde_json::json!({
                "kind": "smtp",
                "v": {"host": "smtp.example.test", "port": 465, "tls": "implicit"}
            }),
        ),
        (Outgoing::Graph, serde_json::json!({"kind": "graph"})),
        (Outgoing::Jmap, serde_json::json!({"kind": "jmap"})),
        (Outgoing::Nowhere, serde_json::json!({"kind": "nowhere"})),
    ] {
        assert_eq!(serde_json::to_value(&value).unwrap(), json, "{value:?}");
        assert_eq!(
            serde_json::from_value::<Outgoing>(json).unwrap(),
            value,
            "{value:?}"
        );
    }
}

/// Only SMTP has a server of its own to open a socket to.
#[test]
fn only_smtp_has_a_submission_server() {
    for outgoing in [Outgoing::Graph, Outgoing::Jmap, Outgoing::Nowhere] {
        assert_eq!(outgoing.server(), None, "{outgoing:?}");
    }
}
