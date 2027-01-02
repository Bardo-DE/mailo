//! `Op::apply`, `Op::kind`, and the thread rollup they rebuild.
//!
//! The load-bearing property is that `Applied::inverse` restores the state that existed
//! *before* the op, rather than being a mechanical mirror of the op. Every hand-written case
//! below is a witness for one way those two differ; `inverse_restores_the_prior_state` is the
//! general statement.

use jiff::Timestamp;
use mail_domain::testing::{account, now};
use mail_domain::{
    AccountCaps, ArchiveMeans, Attachments, BlobHash, Body, Change, Condstore, ConnectionBudget,
    ExpungeMeans, FolderRoles, LabelId, MailboxRole, MailboxSet, Membership, Message, MessageId,
    MessageKey, MoveExt, Op, OpPreview, Patch, Pin, ReadState, RemoteIntent, RfcMessageId,
    ServerLabels, ServerThreads, Snooze, Star, Supported, Target, Thread, ThreadId, ThreadSummary,
    WatchMode,
};
use mail_domain::{Address, Attachment, FollowUp, Hue, Inline, Mute, PartContent, SortFacts};
use proptest::prelude::*;
use std::time::Duration;
use uuid::Uuid;

// ---------------------------------------------------------------------------------------
// Fixtures. Every instant is fixed: nothing below `mail_core::runtime` calls `Timestamp::now()`, tests
// included, so that a failure reproduces.
// ---------------------------------------------------------------------------------------

const fn tid(n: u128) -> ThreadId {
    ThreadId::from_uuid(Uuid::from_u128(n))
}
const fn mid(n: u128) -> MessageId {
    MessageId::from_uuid(Uuid::from_u128(n))
}
const fn lid(n: u128) -> LabelId {
    LabelId::from_uuid(Uuid::from_u128(n))
}

const THREAD: ThreadId = tid(0x7001);
const OTHER_THREAD: ThreadId = tid(0x7002);
const LABEL_A: LabelId = lid(0xa1);
const LABEL_B: LabelId = lid(0xb2);
const LABEL_C: LabelId = lid(0xc3);

/// A fixed instant, `secs` seconds after the epoch.
fn at(secs: i64) -> Timestamp {
    Timestamp::from_second(secs).expect("a small positive timestamp is always in range")
}

fn addr(name: Option<&str>, email: &str) -> Address {
    Address {
        name: name.map(str::to_owned),
        email: email.parse().unwrap(),
    }
}

/// A message with every flag at its quietest setting; tests mutate the fields they care about.
fn message(n: u128, date: i64) -> Message {
    Message {
        id: mid(n),
        thread: THREAD,
        account: account(),
        key: MessageKey::Rfc(RfcMessageId::parse(&format!("m{n}@example.test")).unwrap()),
        date: at(date),
        from: Some(addr(None, "ada@example.test")),
        reply_to: Vec::new(),
        to: vec![addr(None, "bob@example.test")],
        cc: Vec::new(),
        bcc: Vec::new(),
        subject: format!("Subject {n}"),
        in_reply_to: None,
        references: Vec::new(),
        rfc_message_id: RfcMessageId::parse(&format!("m{n}@example.test")),
        read: ReadState::Unread,
        star: Star::Unstarred,
        flag: mail_domain::Hue::Red,
        marks: Default::default(),
        mailbox: MailboxRole::Inbox,
        labels: Vec::new(),
        body: Body::Present {
            text: None,
            raw: BlobHash::of(&n.to_le_bytes()),
        },
        attachments: Vec::new(),
    }
}

fn attachment(name: &str) -> Attachment {
    Attachment {
        name: name.to_owned(),
        mime: mime::TEXT_PLAIN,
        size: 3,
        content: PartContent::Held(BlobHash::of(b"blob 0xf00d")),
        inline: Inline::Attached,
    }
}

/// The summary of `messages` with every thread-level setting off.
fn derive(messages: &[Message]) -> ThreadSummary {
    ThreadSummary::derive(
        THREAD,
        messages,
        Snooze::Inactive,
        Pin::Unpinned,
        Mute::Unmuted,
        FollowUp::Inactive,
    )
}

fn thread_of(messages: &[Message], snooze: Snooze, pin: Pin, mute: Mute) -> Thread {
    following(messages, snooze, pin, mute, FollowUp::Inactive)
}

fn following(
    messages: &[Message],
    snooze: Snooze,
    pin: Pin,
    mute: Mute,
    follow_up: FollowUp,
) -> Thread {
    Thread {
        summary: ThreadSummary::derive(THREAD, messages, snooze, pin, mute, follow_up),
        messages: messages.iter().map(|m| m.id).collect(),
    }
}

fn account_caps(archive: ArchiveMeans, labels: ServerLabels) -> AccountCaps {
    AccountCaps {
        labels,
        threads: ServerThreads::Jwz,
        watch: WatchMode::Poll {
            every: Duration::from_secs(300),
        },
        archive,
        folders: FolderRoles::default(),
        condstore: Condstore::Absent,
        move_ext: MoveExt::Absent,
        expunge: ExpungeMeans::Forbidden,
        top: Supported::Absent,
        pipelining: Supported::Absent,
        connections: ConnectionBudget::default(),
        observed_at: at(0),
    }
}

fn server_caps() -> AccountCaps {
    account_caps(ArchiveMeans::DropInbox, ServerLabels::Supported)
}

/// The thread every hand-written `apply` case runs against: three messages that disagree about
/// everything an op can touch.
///
/// | message | date | mailbox | read   | star      | labels |
/// |---------|------|---------|--------|-----------|--------|
/// | m1      | 100  | Inbox   | Unread | Unstarred | A      |
/// | m2      | 200  | Archive | Read   | Starred   | -      |
/// | m3      | 300  | Trash   | Unread | Unstarred | A, B   |
fn mixed_thread() -> Vec<Message> {
    let mut m1 = message(1, 100);
    m1.labels = vec![LABEL_A];

    let mut m2 = message(2, 200);
    m2.mailbox = MailboxRole::Archive;
    m2.read = ReadState::Read;
    m2.star = Star::Starred;

    let mut m3 = message(3, 300);
    m3.mailbox = MailboxRole::Trash;
    m3.labels = vec![LABEL_A, LABEL_B];

    vec![m1, m2, m3]
}

// ---------------------------------------------------------------------------------------
// Op::kind
// ---------------------------------------------------------------------------------------

// ---------------------------------------------------------------------------------------
// ThreadSummary::derive
// ---------------------------------------------------------------------------------------

#[test]
fn derive_rolls_up_the_thread() {
    let mut m1 = message(1, 300); // deliberately not in date order
    m1.subject = "Original subject".to_owned();
    m1.from = Some(addr(Some("Ada"), "Ada@Example.test"));
    m1.mailbox = MailboxRole::Inbox;
    m1.labels = vec![LABEL_B, LABEL_A];
    m1.attachments = vec![attachment("one.txt")];

    let mut m2 = message(2, 100);
    m2.subject = "Re: Original subject".to_owned();
    m2.from = Some(addr(Some("Bob"), "bob@example.test"));
    m2.mailbox = MailboxRole::Sent;
    m2.read = ReadState::Read;
    m2.labels = vec![LABEL_A];

    let mut m3 = message(3, 500);
    m3.subject = "Re: Re: Original subject".to_owned();
    // Same address as m1 in a different case: one participant, first spelling wins.
    m3.from = Some(addr(Some("Ada Lovelace"), "ada@example.test"));
    m3.mailbox = MailboxRole::Archive;
    m3.read = ReadState::Read;
    m3.star = Star::Starred;
    m3.labels = vec![LABEL_C];
    m3.attachments = vec![attachment("two.txt"), attachment("three.txt")];
    m3.body = Body::Present {
        text: Some("  the   newest\n\nbody  ".to_owned()),
        raw: m3.body.raw().expect("fixture has a body"),
    };

    let s = ThreadSummary::derive(
        THREAD,
        &[m1, m2, m3],
        Snooze::Until(at(900)),
        Pin::Rank(4),
        Mute::Unmuted,
        FollowUp::Until {
            at: at(950),
            set: at(10),
        },
    );

    assert_eq!(s.id, THREAD);
    assert_eq!(s.account, account());
    // Oldest is m2 (date 100); its reply prefix stays exactly as it arrived.
    assert_eq!(s.subject, "Re: Original subject");
    // Newest is m3 (date 500).
    assert_eq!(s.snippet, "the newest body");
    assert_eq!(s.from, Some(addr(Some("Ada Lovelace"), "ada@example.test")));
    assert_eq!(s.last_date, at(500));
    assert_eq!(
        s.participants,
        vec![
            addr(Some("Bob"), "bob@example.test"),
            addr(Some("Ada"), "Ada@Example.test"),
        ],
        "oldest first, deduplicated case-insensitively by email"
    );
    assert_eq!(s.message_count, 3);
    assert_eq!(s.read, ReadState::Unread, "m1 is unread, so the thread is");
    assert_eq!(s.star, Star::Starred, "m3 is starred, so the thread is");
    assert_eq!(
        s.mailboxes,
        MailboxSet::empty()
            .with(MailboxRole::Inbox)
            .with(MailboxRole::Sent)
            .with(MailboxRole::Archive)
    );
    assert_eq!(
        s.labels,
        vec![LABEL_A, LABEL_B, LABEL_C],
        "union in the order first seen, scanning oldest first"
    );
    assert_eq!(s.attachments, Attachments::Present { count: 3 });
    assert_eq!(
        s.snooze,
        Snooze::Until(at(900)),
        "thread state, carried through"
    );
    assert_eq!(s.pin, Pin::Rank(4), "thread state, carried through");
    assert_eq!(
        s.follow_up,
        FollowUp::Until {
            at: at(950),
            set: at(10)
        },
        "thread state, carried through"
    );
}

#[test]
fn derive_rolls_read_and_star_over_every_message() {
    struct Case {
        name: &'static str,
        flags: &'static [(ReadState, Star)],
        read: ReadState,
        star: Star,
    }
    const CASES: &[Case] = &[
        Case {
            name: "all read, none starred",
            flags: &[
                (ReadState::Read, Star::Unstarred),
                (ReadState::Read, Star::Unstarred),
            ],
            read: ReadState::Read,
            star: Star::Unstarred,
        },
        Case {
            name: "one unread wins",
            flags: &[
                (ReadState::Read, Star::Unstarred),
                (ReadState::Unread, Star::Unstarred),
            ],
            read: ReadState::Unread,
            star: Star::Unstarred,
        },
        Case {
            name: "one starred wins",
            flags: &[
                (ReadState::Read, Star::Unstarred),
                (ReadState::Read, Star::Starred),
            ],
            read: ReadState::Read,
            star: Star::Starred,
        },
        Case {
            name: "a single message decides both",
            flags: &[(ReadState::Unread, Star::Starred)],
            read: ReadState::Unread,
            star: Star::Starred,
        },
    ];

    for case in CASES {
        let messages: Vec<Message> = case
            .flags
            .iter()
            .enumerate()
            .map(|(i, (read, star))| {
                let mut m = message(i as u128, 100 * (i as i64 + 1));
                m.read = *read;
                m.star = *star;
                m
            })
            .collect();
        let s = derive(&messages);
        assert_eq!(s.read, case.read, "{}: read", case.name);
        assert_eq!(s.star, case.star, "{}: star", case.name);
    }
}

/// What a shop pads its plain text with is not its preview, and a plain `&` is no reference.
#[test]
fn a_snippet_reads_character_references_and_drops_invisible_padding() {
    for (text, snippet) in [
        (
            "New in&nbsp;store &#847; &#847; &zwnj; \u{200c} now",
            "New in store now",
        ),
        ("AT&T & R&D; a < b", "AT&T & R&D; a < b"),
        ("It&#39;s on &#x1F389;", "It's on \u{1f389}"),
        ("New in &#847; &#8", "New in"),
        (
            "\u{1f469}\u{200d}\u{1f4bb} hi",
            "\u{1f469}\u{200d}\u{1f4bb} hi",
        ),
    ] {
        assert_eq!(
            mail_domain::message::snippet_of(Some(text)),
            snippet,
            "{text}"
        );
    }
    // Hostile text costs no more than its length.
    let hostile = "&".repeat(4_000_000);
    assert_eq!(mail_domain::message::snippet_of(Some(&hostile)).len(), 140);
}

#[test]
fn derive_builds_the_snippet_from_the_newest_body() {
    let cases: Vec<(&str, Option<String>, String)> = vec![
        ("no text part at all", None, String::new()),
        ("empty text part", Some(String::new()), String::new()),
        (
            "whitespace only",
            Some("  \n\t  ".to_owned()),
            String::new(),
        ),
        (
            "every run of whitespace collapses",
            Some("Hi  there,\r\n\r\n\tlong time.".to_owned()),
            "Hi there, long time.".to_owned(),
        ),
        (
            "truncated to 140 characters",
            Some("a".repeat(200)),
            "a".repeat(140),
        ),
        (
            "counted in characters, not bytes",
            Some("é".repeat(200)),
            "é".repeat(140),
        ),
        (
            "no trailing separator when the budget runs out mid-gap",
            // 139 'a's, then a space, then a word: the space would be character 140, so the
            // snippet stops before it rather than ending in one.
            Some(format!("{} tail", "a".repeat(139))),
            "a".repeat(139),
        ),
    ];

    for (name, text, expected) in cases {
        let mut newest = message(2, 200);
        newest.body = Body::Present {
            text,
            raw: newest.body.raw().expect("fixture has a body"),
        };
        let older = message(1, 100); // has no text part; must not be consulted
        let s = derive(&[older, newest]);
        assert_eq!(s.snippet, expected, "{name}");
        assert!(s.snippet.chars().count() <= 140, "{name}: length bound");
    }
}

#[test]
fn derive_breaks_date_ties_by_position() {
    let mut first = message(1, 100);
    first.subject = "first".to_owned();
    first.from = Some(addr(None, "first@example.test"));
    let mut second = message(2, 100);
    second.subject = "second".to_owned();
    second.from = Some(addr(None, "second@example.test"));

    let s = derive(&[first, second]);
    assert_eq!(
        s.subject, "first",
        "the earlier position is the older message"
    );
    assert_eq!(s.from, Some(addr(None, "second@example.test")));
}

/// The list sorts a conversation by its newest message: its subject as threading compares it,
/// its sender as the row names it, and its text's bytes with what each part says it weighs.
#[test]
fn sort_facts_are_the_newest_message_s() {
    let mut older = message(1, 100);
    older.subject = "Zebra".to_owned();
    older.attachments = vec![attachment("big.bin"); 4];
    let mut newest = message(2, 200);
    newest.subject = "Re:  Lunch   Plans".to_owned();
    newest.from = Some(addr(Some("Émile"), "e@example.test"));
    newest.body = Body::Present {
        text: Some("héllo".to_owned()),
        raw: BlobHash::of(b"blob 0xb002"),
    };
    newest.attachments = vec![attachment("a.txt")];
    let facts = SortFacts::of(&[newest, older]).expect("two messages");
    assert_eq!(facts.subject, "lunch plans");
    assert_eq!(facts.sender, "émile");
    assert_eq!(facts.size, 6 + 3, "six bytes of text and a part of three");
    assert_eq!(SortFacts::of(&[]), None);

    // Of two at one date, the later in the thread, as `derive` takes it.
    let mut first = message(1, 100);
    first.subject = "first".to_owned();
    let mut second = message(2, 100);
    second.subject = "second".to_owned();
    let facts = SortFacts::of(&[first, second]).expect("two messages");
    assert_eq!(facts.subject, "second");
}

// ---------------------------------------------------------------------------------------
// Op::apply -- forward and inverse
// ---------------------------------------------------------------------------------------

struct ApplyCase {
    name: &'static str,
    op: Op,
    forward: Vec<Change>,
    inverse: Vec<Change>,
}

#[test]
fn apply_over_a_whole_thread() {
    let messages = mixed_thread();
    let thread = thread_of(&messages, Snooze::Inactive, Pin::Unpinned, Mute::Unmuted);
    let target = Target::Threads(vec![THREAD]);
    let snoozed = Snooze::Until(at(900));

    let cases = vec![
        ApplyCase {
            // Only m1 is in the inbox: m2 is archived already, and m3 stays in Trash.
            name: "archive a thread spanning three mailboxes",
            op: Op::Archive,
            forward: vec![Change::MessageMailbox(mid(1), MailboxRole::Archive)],
            inverse: vec![Change::MessageMailbox(mid(1), MailboxRole::Inbox)],
        },
        ApplyCase {
            name: "trash skips what is already trashed",
            op: Op::Trash,
            forward: vec![
                Change::MessageMailbox(mid(1), MailboxRole::Trash),
                Change::MessageMailbox(mid(2), MailboxRole::Trash),
            ],
            inverse: vec![
                Change::MessageMailbox(mid(1), MailboxRole::Inbox),
                Change::MessageMailbox(mid(2), MailboxRole::Archive),
            ],
        },
        ApplyCase {
            name: "spam moves everything",
            op: Op::Spam,
            forward: vec![
                Change::MessageMailbox(mid(1), MailboxRole::Spam),
                Change::MessageMailbox(mid(2), MailboxRole::Spam),
                Change::MessageMailbox(mid(3), MailboxRole::Spam),
            ],
            inverse: vec![
                Change::MessageMailbox(mid(1), MailboxRole::Inbox),
                Change::MessageMailbox(mid(2), MailboxRole::Archive),
                Change::MessageMailbox(mid(3), MailboxRole::Trash),
            ],
        },
        ApplyCase {
            name: "restore lifts archived and trashed messages only",
            op: Op::Restore,
            forward: vec![
                Change::MessageMailbox(mid(2), MailboxRole::Inbox),
                Change::MessageMailbox(mid(3), MailboxRole::Inbox),
            ],
            inverse: vec![
                Change::MessageMailbox(mid(2), MailboxRole::Archive),
                Change::MessageMailbox(mid(3), MailboxRole::Trash),
            ],
        },
        ApplyCase {
            name: "restore from Archive leaves what is in Trash",
            op: Op::RestoreFrom(MailboxRole::Archive),
            forward: vec![Change::MessageMailbox(mid(2), MailboxRole::Inbox)],
            inverse: vec![Change::MessageMailbox(mid(2), MailboxRole::Archive)],
        },
        ApplyCase {
            // The mixed read/unread case: m2 was already read and stays out of both patches,
            // so undoing restores the mix rather than marking the whole thread unread.
            name: "mark read over a half-read thread",
            op: Op::SetRead(ReadState::Read),
            forward: vec![
                Change::MessageRead(mid(1), ReadState::Read),
                Change::MessageRead(mid(3), ReadState::Read),
            ],
            inverse: vec![
                Change::MessageRead(mid(1), ReadState::Unread),
                Change::MessageRead(mid(3), ReadState::Unread),
            ],
        },
        ApplyCase {
            name: "mark unread over a half-read thread",
            op: Op::SetRead(ReadState::Unread),
            forward: vec![Change::MessageRead(mid(2), ReadState::Unread)],
            inverse: vec![Change::MessageRead(mid(2), ReadState::Read)],
        },
        ApplyCase {
            name: "star over a half-starred thread",
            op: Op::SetStar(Star::Starred),
            forward: vec![
                Change::MessageStar(mid(1), Star::Starred),
                Change::MessageStar(mid(3), Star::Starred),
            ],
            inverse: vec![
                Change::MessageStar(mid(1), Star::Unstarred),
                Change::MessageStar(mid(3), Star::Unstarred),
            ],
        },
        ApplyCase {
            name: "unstar over a half-starred thread",
            op: Op::SetStar(Star::Unstarred),
            forward: vec![Change::MessageStar(mid(2), Star::Unstarred)],
            inverse: vec![Change::MessageStar(mid(2), Star::Starred)],
        },
        ApplyCase {
            // Each message is starred where it was not and coloured, and each goes back to its
            // own star: m2 was starred red already, and stays starred on undo.
            name: "flag orange over a half-starred thread",
            op: Op::Flag(Hue::Orange),
            forward: vec![
                Change::MessageStar(mid(1), Star::Starred),
                Change::MessageFlag(mid(1), Hue::Orange),
                Change::MessageFlag(mid(2), Hue::Orange),
                Change::MessageStar(mid(3), Star::Starred),
                Change::MessageFlag(mid(3), Hue::Orange),
            ],
            inverse: vec![
                Change::MessageStar(mid(1), Star::Unstarred),
                Change::MessageFlag(mid(1), Hue::Red),
                Change::MessageFlag(mid(2), Hue::Red),
                Change::MessageStar(mid(3), Star::Unstarred),
                Change::MessageFlag(mid(3), Hue::Red),
            ],
        },
        ApplyCase {
            // A red flag is a star with no colour change: m2 is already exactly that.
            name: "flag red over a half-starred thread",
            op: Op::Flag(Hue::Red),
            forward: vec![
                Change::MessageStar(mid(1), Star::Starred),
                Change::MessageStar(mid(3), Star::Starred),
            ],
            inverse: vec![
                Change::MessageStar(mid(1), Star::Unstarred),
                Change::MessageStar(mid(3), Star::Unstarred),
            ],
        },
        ApplyCase {
            // The crux: m1 and m3 already carry A. They contribute nothing to `forward` and
            // nothing to `inverse`, so undoing does not strip a label the user already had.
            name: "add a label two messages already carry",
            op: Op::Label(LABEL_A, Membership::In),
            forward: vec![Change::MessageLabel(mid(2), LABEL_A, Membership::In)],
            inverse: vec![Change::MessageLabel(mid(2), LABEL_A, Membership::Out)],
        },
        ApplyCase {
            name: "remove a label only two messages carry",
            op: Op::Label(LABEL_A, Membership::Out),
            forward: vec![
                Change::MessageLabel(mid(1), LABEL_A, Membership::Out),
                Change::MessageLabel(mid(3), LABEL_A, Membership::Out),
            ],
            inverse: vec![
                Change::MessageLabel(mid(1), LABEL_A, Membership::In),
                Change::MessageLabel(mid(3), LABEL_A, Membership::In),
            ],
        },
        ApplyCase {
            name: "add a label nobody carries",
            op: Op::Label(LABEL_C, Membership::In),
            forward: vec![
                Change::MessageLabel(mid(1), LABEL_C, Membership::In),
                Change::MessageLabel(mid(2), LABEL_C, Membership::In),
                Change::MessageLabel(mid(3), LABEL_C, Membership::In),
            ],
            inverse: vec![
                Change::MessageLabel(mid(1), LABEL_C, Membership::Out),
                Change::MessageLabel(mid(2), LABEL_C, Membership::Out),
                Change::MessageLabel(mid(3), LABEL_C, Membership::Out),
            ],
        },
        ApplyCase {
            // m2 is already archived, so it only gains the label, and m3 stays in Trash.
            name: "file into the folder a label names",
            op: Op::File(LABEL_B),
            forward: vec![
                Change::MessageMailbox(mid(1), MailboxRole::Archive),
                Change::MessageLabel(mid(1), LABEL_B, Membership::In),
                Change::MessageLabel(mid(2), LABEL_B, Membership::In),
            ],
            inverse: vec![
                Change::MessageMailbox(mid(1), MailboxRole::Inbox),
                Change::MessageLabel(mid(1), LABEL_B, Membership::Out),
                Change::MessageLabel(mid(2), LABEL_B, Membership::Out),
            ],
        },
        ApplyCase {
            name: "remove a label nobody carries",
            op: Op::Label(LABEL_C, Membership::Out),
            forward: Vec::new(),
            inverse: Vec::new(),
        },
        ApplyCase {
            name: "snooze the thread",
            op: Op::SetSnooze(snoozed),
            forward: vec![Change::ThreadSnooze(THREAD, snoozed)],
            inverse: vec![Change::ThreadSnooze(THREAD, Snooze::Inactive)],
        },
        ApplyCase {
            name: "snooze to the value it already has",
            op: Op::SetSnooze(Snooze::Inactive),
            forward: Vec::new(),
            inverse: Vec::new(),
        },
        ApplyCase {
            name: "pin the thread",
            op: Op::SetPin(Pin::Rank(3)),
            forward: vec![Change::ThreadPin(THREAD, Pin::Rank(3))],
            inverse: vec![Change::ThreadPin(THREAD, Pin::Unpinned)],
        },
        ApplyCase {
            name: "pin to the value it already has",
            op: Op::SetPin(Pin::Unpinned),
            forward: Vec::new(),
            inverse: Vec::new(),
        },
        ApplyCase {
            name: "mute the thread",
            op: Op::SetMute(Mute::Muted),
            forward: vec![Change::ThreadMute(THREAD, Mute::Muted)],
            inverse: vec![Change::ThreadMute(THREAD, Mute::Unmuted)],
        },
        ApplyCase {
            name: "unmute a thread that is not muted",
            op: Op::SetMute(Mute::Unmuted),
            forward: Vec::new(),
            inverse: Vec::new(),
        },
    ];

    for case in cases {
        let applied = case
            .op
            .apply(&target, &thread, &messages, &server_caps(), now());
        assert_eq!(
            applied.forward.changes, case.forward,
            "{}: forward",
            case.name
        );
        assert_eq!(
            applied.inverse.changes, case.inverse,
            "{}: inverse",
            case.name
        );
        assert_ne!(
            applied.forward.id, applied.inverse.id,
            "{}: a patch id names one application event, so an undo gets its own",
            case.name
        );
    }
}

#[test]
fn target_messages_acts_on_a_subset_of_the_thread() {
    let messages = mixed_thread();
    let thread = thread_of(&messages, Snooze::Inactive, Pin::Unpinned, Mute::Unmuted);

    let target = Target::Messages(vec![mid(1)]);
    let applied =
        Op::SetRead(ReadState::Read).apply(&target, &thread, &messages, &server_caps(), now());
    assert_eq!(
        applied.forward.changes,
        vec![Change::MessageRead(mid(1), ReadState::Read)],
        "only the named message moves, though m3 is also unread"
    );

    // Two of the three, and only the one that is not already in Trash is touched.
    let target = Target::Messages(vec![mid(2), mid(3)]);
    let applied = Op::Trash.apply(&target, &thread, &messages, &server_caps(), now());
    assert_eq!(
        applied.forward.changes,
        vec![Change::MessageMailbox(mid(2), MailboxRole::Trash)]
    );
    assert_eq!(
        applied.inverse.changes,
        vec![Change::MessageMailbox(mid(2), MailboxRole::Archive)]
    );

    // A message of some other thread names nothing here.
    let target = Target::Messages(vec![mid(99)]);
    let applied = Op::Archive.apply(&target, &thread, &messages, &server_caps(), now());
    assert!(applied.forward.changes.is_empty());
    assert!(applied.inverse.changes.is_empty());
}

/// Archiving a conversation is clearing it from the inbox: a reply stays in Sent, and what the
/// person deleted or made spam stays there.
#[test]
fn archiving_moves_only_what_is_in_the_inbox() {
    let messages: Vec<Message> = MailboxRole::ALL
        .into_iter()
        .zip(1..)
        .map(|(mailbox, n)| Message {
            id: mid(n),
            mailbox,
            ..mixed_thread().remove(0)
        })
        .collect();
    let thread = thread_of(&messages, Snooze::Inactive, Pin::Unpinned, Mute::Unmuted);
    let target = Target::Threads(vec![THREAD]);
    let applied = Op::Archive.apply(&target, &thread, &messages, &server_caps(), now());
    let inbox = mid(1);
    assert_eq!(
        applied.forward.changes,
        [Change::MessageMailbox(inbox, MailboxRole::Archive)]
    );
    assert_eq!(
        applied.inverse.changes,
        [Change::MessageMailbox(inbox, MailboxRole::Inbox)]
    );
    assert_eq!(
        applied.remote,
        Some(RemoteIntent::SetMailbox {
            messages: vec![inbox],
            role: MailboxRole::Archive,
        })
    );
}

/// A conversation goes into a folder without the reply in Sent or what was deleted, unless that is
/// where all of it is.
#[test]
fn filing_takes_what_is_in_the_inbox_or_archive_first() {
    use MailboxRole::{Archive, Inbox, Sent, Spam, Trash};
    for (roles, filed) in [
        (vec![Inbox, Sent, Trash, Spam, Archive], vec![1, 5]),
        (vec![Sent, Trash], vec![2]),
        (vec![Sent, Spam], vec![2]),
        (vec![Sent, Sent], vec![1, 2]),
    ] {
        let messages: Vec<Message> = (1..)
            .zip(&roles)
            .map(|(n, mailbox)| Message {
                mailbox: *mailbox,
                ..message(n, 100)
            })
            .collect();
        let thread = thread_of(&messages, Snooze::Inactive, Pin::Unpinned, Mute::Unmuted);
        let target = Target::Threads(vec![THREAD]);
        let applied = Op::File(LABEL_C).apply(&target, &thread, &messages, &server_caps(), now());
        let want = Some(RemoteIntent::File {
            messages: filed.into_iter().map(mid).collect(),
            label: LABEL_C,
        });
        assert_eq!(applied.remote, want, "{roles:?}");
    }
}

/// Filed from the list of Trash, a conversation's deleted message goes, and its inbox stays.
#[test]
fn filing_from_a_place_takes_what_is_there() {
    let messages = mixed_thread();
    let thread = thread_of(&messages, Snooze::Inactive, Pin::Unpinned, Mute::Unmuted);
    let target = Target::Threads(vec![THREAD]);
    for (place, filed) in [
        (MailboxRole::Trash, vec![mid(3)]),
        (MailboxRole::Spam, vec![mid(1), mid(2)]),
    ] {
        let applied =
            Op::FileFrom(place, LABEL_C).apply(&target, &thread, &messages, &server_caps(), now());
        let want = Some(RemoteIntent::File {
            messages: filed,
            label: LABEL_C,
        });
        assert_eq!(applied.remote, want, "from {place:?}");
    }
}

/// Archiving answers a reminder that came back, and undoing brings it back; one still waiting is
/// left to wait.
#[test]
fn archiving_answers_a_reminder_that_came_back() {
    let messages = mixed_thread();
    let (at, set) = (at(900), at(100));
    for (had, left) in [
        (FollowUp::Returned { at, set }, Some(FollowUp::Inactive)),
        (FollowUp::Until { at, set }, None),
    ] {
        let mut thread = thread_of(&messages, Snooze::Inactive, Pin::Unpinned, Mute::Unmuted);
        thread.summary.follow_up = had;
        let target = Target::Threads(vec![THREAD]);
        let applied = Op::Archive.apply(&target, &thread, &messages, &server_caps(), now());
        let reminder = |changes: &[Change]| {
            changes.iter().find_map(|change| match change {
                Change::ThreadFollowUp(_, now) => Some(*now),
                _ => None,
            })
        };
        assert_eq!(reminder(&applied.forward.changes), left, "{had:?}");
        assert_eq!(reminder(&applied.inverse.changes), left.map(|_| had));

        // Of two messages in the inbox one is archived: the conversation is still there.
        let mut both = messages.clone();
        both[1].mailbox = MailboxRole::Inbox;
        let one = Target::Messages(vec![mid(1)]);
        let applied = Op::Archive.apply(&one, &thread, &both, &server_caps(), now());
        assert_eq!(reminder(&applied.forward.changes), None, "{had:?}");
    }
}

/// A follow-up from each state to each, over the whole thread and through one of its messages:
/// the change is the thread's, its inverse is the state it had, a set to what it already is
/// changes nothing, and none of it is ever sent to a server.
#[test]
fn a_follow_up_applies_and_inverts_from_every_state() {
    let messages = mixed_thread();
    let off = FollowUp::Inactive;
    let waiting = FollowUp::Until {
        at: at(900),
        set: at(100),
    };
    let later = FollowUp::Until {
        at: at(990),
        set: at(100),
    };
    let returned = FollowUp::Returned {
        at: at(900),
        set: at(100),
    };
    // (name, prior, wanted)
    let cases = [
        ("remind me", off, waiting),
        ("move the reminder", waiting, later),
        ("it comes due with no reply", waiting, returned),
        ("a reply clears a waiting reminder", waiting, off),
        ("a reply clears a returned one", returned, off),
        ("remind me again after it came back", returned, later),
        ("the same reminder again", waiting, waiting),
        ("clear what is not set", off, off),
    ];
    for (name, prior, wanted) in cases {
        let thread = following(
            &messages,
            Snooze::Inactive,
            Pin::Unpinned,
            Mute::Unmuted,
            prior,
        );
        for target in [
            Target::Threads(vec![THREAD]),
            Target::Messages(vec![mid(2)]),
        ] {
            let applied =
                Op::SetFollowUp(wanted).apply(&target, &thread, &messages, &server_caps(), now());
            let (forward, inverse) = if prior == wanted {
                (Vec::new(), Vec::new())
            } else {
                (
                    vec![Change::ThreadFollowUp(THREAD, wanted)],
                    vec![Change::ThreadFollowUp(THREAD, prior)],
                )
            };
            assert_eq!(
                applied.forward.changes, forward,
                "{name} via {target:?}: forward"
            );
            assert_eq!(
                applied.inverse.changes, inverse,
                "{name} via {target:?}: inverse"
            );
            assert!(
                applied.remote.is_none(),
                "{name}: a follow-up is never sent"
            );
        }
    }
}

#[test]
fn a_thread_target_that_names_another_thread_changes_nothing() {
    let messages = mixed_thread();
    let thread = thread_of(&messages, Snooze::Inactive, Pin::Unpinned, Mute::Unmuted);
    let target = Target::Threads(vec![OTHER_THREAD]);

    for op in [
        Op::Archive,
        Op::SetRead(ReadState::Read),
        Op::SetSnooze(Snooze::Until(at(900))),
        Op::SetPin(Pin::Rank(1)),
        Op::SetMute(Mute::Muted),
        Op::SetFollowUp(FollowUp::Until {
            at: at(900),
            set: at(100),
        }),
    ] {
        let applied = op.apply(&target, &thread, &messages, &server_caps(), now());
        assert!(applied.forward.changes.is_empty(), "{op:?}: forward");
        assert!(applied.inverse.changes.is_empty(), "{op:?}: inverse");
    }
}

#[test]
fn a_message_target_snoozes_and_pins_the_whole_thread() {
    // There is no such thing as snoozing half a conversation: naming one of its messages
    // targets the thread.
    let messages = mixed_thread();
    let thread = thread_of(&messages, Snooze::Inactive, Pin::Unpinned, Mute::Unmuted);
    let target = Target::Messages(vec![mid(2)]);

    let applied =
        Op::SetPin(Pin::Rank(9)).apply(&target, &thread, &messages, &server_caps(), now());
    assert_eq!(
        applied.forward.changes,
        vec![Change::ThreadPin(THREAD, Pin::Rank(9))]
    );
}

// ---------------------------------------------------------------------------------------
// Op::apply -- remote work
// ---------------------------------------------------------------------------------------

#[test]
fn ops_with_no_server_form_queue_no_remote_work() {
    // These discriminate for real: `Applied::remote` is `Some(RemoteIntent)` under
    // server-backed capabilities, so a `None` here means the capability was honoured rather
    // than that the domain could not address the server. The positive half of the contract is
    // `server_capabilities_queue_remote_intent` below.
    let messages = mixed_thread();
    let thread = thread_of(&messages, Snooze::Inactive, Pin::Unpinned, Mute::Unmuted);
    let target = Target::Threads(vec![THREAD]);

    let cases: Vec<(&str, Op, AccountCaps)> = vec![
        (
            "archive under ArchiveMeans::LocalOnly",
            Op::Archive,
            account_caps(ArchiveMeans::LocalOnly, ServerLabels::Supported),
        ),
        (
            "restore under ArchiveMeans::LocalOnly",
            Op::Restore,
            account_caps(ArchiveMeans::LocalOnly, ServerLabels::Supported),
        ),
        (
            "add a label under ServerLabels::LocalOnly",
            Op::Label(LABEL_C, Membership::In),
            account_caps(ArchiveMeans::DropInbox, ServerLabels::LocalOnly),
        ),
        (
            "file under ArchiveMeans::LocalOnly",
            Op::File(LABEL_C),
            account_caps(ArchiveMeans::LocalOnly, ServerLabels::Supported),
        ),
        (
            "remove a label under ServerLabels::LocalOnly",
            Op::Label(LABEL_A, Membership::Out),
            account_caps(ArchiveMeans::DropInbox, ServerLabels::LocalOnly),
        ),
        // Snooze, pin and mute have no server representation at all, even under server-backed
        // capabilities.
        (
            "snooze under server capabilities",
            Op::SetSnooze(Snooze::Until(at(900))),
            server_caps(),
        ),
        (
            "pin under server capabilities",
            Op::SetPin(Pin::Rank(2)),
            server_caps(),
        ),
        (
            "mute under server capabilities",
            Op::SetMute(Mute::Muted),
            server_caps(),
        ),
    ];

    for (name, op, caps) in cases {
        let applied = op.apply(&target, &thread, &messages, &caps, now());
        assert!(applied.remote.is_none(), "{name}");
        assert!(
            !applied.forward.changes.is_empty(),
            "{name}: local-only still means local *work*, not a no-op"
        );
    }
}

// ---------------------------------------------------------------------------------------
// The property: inverse restores the prior state.
// ---------------------------------------------------------------------------------------

/// Everything an [`Op`] can mutate. The summary is derived, so it is not part of the state.
#[derive(Debug, Clone, PartialEq, Eq)]
struct State {
    messages: Vec<Message>,
    snooze: Snooze,
    pin: Pin,
    mute: Mute,
    follow_up: FollowUp,
}

fn find(messages: &mut [Message], id: MessageId) -> &mut Message {
    messages
        .iter_mut()
        .find(|m| m.id == id)
        .expect("a patch from Op::apply only ever names messages it was given")
}

/// Apply a [`Patch`] to a [`State`], the way `mail-store` will.
fn replay(mut state: State, patch: &Patch) -> State {
    for change in &patch.changes {
        match change {
            Change::MessageRead(id, read) => find(&mut state.messages, *id).read = *read,
            Change::MessageStar(id, star) => find(&mut state.messages, *id).star = *star,
            Change::MessageFlag(id, hue) => find(&mut state.messages, *id).flag = *hue,
            Change::MessageMailbox(id, role) => find(&mut state.messages, *id).mailbox = *role,
            Change::MessageLabel(id, label, Membership::In) => {
                let m = find(&mut state.messages, *id);
                if !m.labels.contains(label) {
                    m.labels.push(*label);
                }
            }
            Change::MessageLabel(id, label, Membership::Out) => {
                find(&mut state.messages, *id).labels.retain(|l| l != label);
            }
            Change::ThreadSnooze(_, snooze) => state.snooze = *snooze,
            Change::ThreadPin(_, pin) => state.pin = *pin,
            Change::ThreadMute(_, mute) => state.mute = *mute,
            Change::ThreadFollowUp(_, follow_up) => state.follow_up = *follow_up,
            other => panic!("an Op never produces {other:?}"),
        }
    }
    state
}

/// A message's labels are a *set*: `Change::MessageLabel` carries membership, not position, so
/// re-adding a removed label may land it at the end. Compare membership, not order.
fn canonical(mut state: State) -> State {
    for m in &mut state.messages {
        m.labels.sort_unstable();
    }
    state
}

fn arb_read() -> impl Strategy<Value = ReadState> {
    prop_oneof![Just(ReadState::Unread), Just(ReadState::Read)]
}

fn arb_star() -> impl Strategy<Value = Star> {
    prop_oneof![Just(Star::Unstarred), Just(Star::Starred)]
}

fn arb_hue() -> impl Strategy<Value = Hue> {
    proptest::sample::select(Hue::ALL.to_vec())
}

fn arb_mailbox() -> impl Strategy<Value = MailboxRole> {
    prop_oneof![
        Just(MailboxRole::Inbox),
        Just(MailboxRole::Archive),
        Just(MailboxRole::Sent),
        Just(MailboxRole::Drafts),
        Just(MailboxRole::Trash),
        Just(MailboxRole::Spam),
    ]
}

fn arb_label() -> impl Strategy<Value = LabelId> {
    prop_oneof![Just(LABEL_A), Just(LABEL_B), Just(LABEL_C)]
}

fn arb_labels() -> impl Strategy<Value = Vec<LabelId>> {
    proptest::collection::vec(arb_label(), 0..4).prop_map(|mut v| {
        v.sort_unstable();
        v.dedup();
        v
    })
}

fn arb_snooze() -> impl Strategy<Value = Snooze> {
    prop_oneof![
        Just(Snooze::Inactive),
        (0i64..2_000).prop_map(|s| Snooze::Until(at(s))),
    ]
}

fn arb_pin() -> impl Strategy<Value = Pin> {
    prop_oneof![Just(Pin::Unpinned), (-4i64..4).prop_map(Pin::Rank)]
}

fn arb_mute() -> impl Strategy<Value = Mute> {
    prop_oneof![Just(Mute::Unmuted), Just(Mute::Muted)]
}

fn arb_follow_up() -> impl Strategy<Value = FollowUp> {
    prop_oneof![
        Just(FollowUp::Inactive),
        (1i64..1_000, 1i64..1_000).prop_map(|(a, s)| FollowUp::Until {
            at: at(a),
            set: at(s)
        }),
        (1i64..1_000, 1i64..1_000).prop_map(|(a, s)| FollowUp::Returned {
            at: at(a),
            set: at(s)
        }),
    ]
}

fn arb_message(index: u128) -> impl Strategy<Value = Message> {
    (
        1i64..1_000,
        arb_read(),
        arb_star(),
        arb_hue(),
        arb_mailbox(),
        arb_labels(),
    )
        .prop_map(move |(date, read, star, flag, mailbox, labels)| {
            let mut m = message(index, date);
            m.read = read;
            m.star = star;
            m.flag = flag;
            m.mailbox = mailbox;
            m.labels = labels;
            m
        })
}

fn arb_messages() -> impl Strategy<Value = Vec<Message>> {
    (1usize..5).prop_flat_map(|n| (0..n).map(|i| arb_message(i as u128)).collect::<Vec<_>>())
}

fn arb_op() -> impl Strategy<Value = Op> {
    prop_oneof![
        Just(Op::Archive),
        Just(Op::Trash),
        Just(Op::Restore),
        Just(Op::RestoreFrom(MailboxRole::Archive)),
        Just(Op::RestoreFrom(MailboxRole::Trash)),
        Just(Op::RestoreFrom(MailboxRole::Sent)),
        arb_label().prop_map(|label| Op::FileFrom(MailboxRole::Trash, label)),
        arb_label().prop_map(|label| Op::FileFrom(MailboxRole::Archive, label)),
        Just(Op::Spam),
        arb_read().prop_map(Op::SetRead),
        arb_star().prop_map(Op::SetStar),
        arb_hue().prop_map(Op::Flag),
        (
            arb_label(),
            prop_oneof![Just(Membership::In), Just(Membership::Out)]
        )
            .prop_map(|(l, m)| Op::Label(l, m)),
        arb_snooze().prop_map(Op::SetSnooze),
        arb_pin().prop_map(Op::SetPin),
        arb_mute().prop_map(Op::SetMute),
        arb_follow_up().prop_map(Op::SetFollowUp),
        arb_label().prop_map(Op::File),
        arb_label().prop_map(Op::Copy),
    ]
}

/// A thread target that hits, a thread target that misses, or any subset of the messages.
fn arb_target(ids: Vec<MessageId>) -> impl Strategy<Value = Target> {
    let n = ids.len();
    prop_oneof![
        Just(Target::Threads(vec![THREAD])),
        Just(Target::Threads(vec![OTHER_THREAD, THREAD])),
        Just(Target::Threads(vec![OTHER_THREAD])),
        proptest::sample::subsequence(ids, 0..=n).prop_map(Target::Messages),
    ]
}

fn arb_state_and_target() -> impl Strategy<Value = (Vec<Message>, Target)> {
    arb_messages().prop_flat_map(|messages| {
        let ids: Vec<MessageId> = messages.iter().map(|m| m.id).collect();
        (Just(messages), arb_target(ids))
    })
}

proptest! {
    /// Apply an arbitrary op to an arbitrary thread, then apply its inverse: the state that
    /// comes back must be the state we started from. This is the only thing that proves
    /// `inverse` is computed from the prior state rather than by mirroring the op.
    #[test]
    fn inverse_restores_the_prior_state(
        (messages, target) in arb_state_and_target(),
        snooze in arb_snooze(),
        pin in arb_pin(),
        mute in arb_mute(),
        follow_up in arb_follow_up(),
        op in arb_op(),
        server in any::<bool>(),
    ) {
        let state = State { messages, snooze, pin, mute, follow_up };
        let thread = following(
            &state.messages,
            state.snooze,
            state.pin,
            state.mute,
            state.follow_up,
        );
        let caps = if server {
            server_caps()
        } else {
            account_caps(ArchiveMeans::LocalOnly, ServerLabels::LocalOnly)
        };

        let applied = op.apply(&target, &thread, &state.messages, &caps, now());

        let forward = replay(state.clone(), &applied.forward);
        let back = replay(forward.clone(), &applied.inverse);

        prop_assert_eq!(canonical(back), canonical(state.clone()));
        prop_assert_ne!(applied.forward.id, applied.inverse.id);
        prop_assert_eq!(
            applied.forward.changes.is_empty(),
            applied.inverse.changes.is_empty(),
            "a patch and its undo are empty together"
        );
        // An op that changes nothing must not have moved the state either.
        if applied.forward.changes.is_empty() {
            prop_assert_eq!(canonical(forward), canonical(state));
        }
    }
}

/// Filing is one intent naming each changed message once, although one changes twice; m3 stays in
/// Trash.
#[test]
fn filing_queues_one_intent_naming_each_message_once() {
    let messages = mixed_thread();
    let thread = thread_of(&messages, Snooze::Inactive, Pin::Unpinned, Mute::Unmuted);
    let target = Target::Threads(vec![THREAD]);
    for caps in [
        account_caps(ArchiveMeans::DropInbox, ServerLabels::Supported),
        // A server with folders but no labels still files: the folder is where it moves.
        account_caps(
            ArchiveMeans::MoveToFolder("Archive".to_owned()),
            ServerLabels::LocalOnly,
        ),
    ] {
        let applied = Op::File(LABEL_C).apply(&target, &thread, &messages, &caps, now());
        assert_eq!(
            applied.remote,
            Some(RemoteIntent::File {
                messages: vec![mid(1), mid(2)],
                label: LABEL_C,
            }),
            "{:?}",
            caps.archive
        );
    }
}

/// A copy labels the messages that lack the folder's label and moves none of them; the server
/// is asked to copy exactly those, and only where it has a notion of folders at all.
#[test]
fn copying_labels_what_lacks_the_folder_and_moves_nothing() {
    let messages = mixed_thread();
    let thread = thread_of(&messages, Snooze::Inactive, Pin::Unpinned, Mute::Unmuted);
    let target = Target::Threads(vec![THREAD]);
    let folders = account_caps(
        ArchiveMeans::MoveToFolder("Archive".to_owned()),
        ServerLabels::LocalOnly,
    );
    let applied = Op::Copy(LABEL_B).apply(&target, &thread, &messages, &folders, now());
    // m3 has the label already: copying it there again is nothing to do here or there.
    assert_eq!(
        applied.forward.changes,
        vec![
            Change::MessageLabel(mid(1), LABEL_B, Membership::In),
            Change::MessageLabel(mid(2), LABEL_B, Membership::In),
        ]
    );
    assert_eq!(
        applied.inverse.changes,
        vec![
            Change::MessageLabel(mid(1), LABEL_B, Membership::Out),
            Change::MessageLabel(mid(2), LABEL_B, Membership::Out),
        ]
    );
    assert_eq!(
        applied.remote,
        Some(RemoteIntent::Copy {
            messages: vec![mid(1), mid(2)],
            label: LABEL_B,
        })
    );
    // (case, capabilities, whether the server is told)
    let cases = [
        (
            "labels",
            account_caps(ArchiveMeans::DropInbox, ServerLabels::Supported),
            true,
        ),
        (
            "nowhere to copy to",
            account_caps(ArchiveMeans::LocalOnly, ServerLabels::LocalOnly),
            false,
        ),
    ];
    for (case, caps, told) in cases {
        let applied = Op::Copy(LABEL_B).apply(&target, &thread, &messages, &caps, now());
        assert_eq!(applied.remote.is_some(), told, "{case}");
        assert_eq!(applied.forward.changes.len(), 2, "{case}");
    }
}

/// The other half of `local_only_capabilities_queue_no_remote_work`: when the server *can*
/// hold the state, the intent must actually be produced, name only the messages that changed,
/// and stay addressed in local ids.
#[test]
fn server_capabilities_queue_remote_intent() {
    let messages = mixed_thread();
    let thread = thread_of(&messages, Snooze::Inactive, Pin::Unpinned, Mute::Unmuted);
    let target = Target::Threads(vec![THREAD]);
    let caps = account_caps(ArchiveMeans::DropInbox, ServerLabels::Supported);

    let archive = Op::Archive.apply(&target, &thread, &messages, &caps, now());
    match archive.remote {
        Some(RemoteIntent::SetMailbox { messages: m, role }) => {
            assert_eq!(role, MailboxRole::Archive);
            // Only what actually moved: a message already in Archive is not re-sent.
            let moved: Vec<MessageId> = archive
                .forward
                .changes
                .iter()
                .filter_map(|c| match c {
                    Change::MessageMailbox(id, _) => Some(*id),
                    _ => None,
                })
                .collect();
            assert_eq!(m, moved, "intent must name exactly the changed messages");
            assert!(!m.is_empty());
        }
        other => panic!("expected SetMailbox intent, got {other:?}"),
    }

    let star = Op::SetStar(Star::Starred).apply(&target, &thread, &messages, &caps, now());
    assert!(
        matches!(
            star.remote,
            Some(RemoteIntent::SetFlags {
                star: Some(Star::Starred),
                read: None,
                ..
            })
        ),
        "star must travel as a flag, with read untouched: {:?}",
        star.remote
    );

    let label = Op::Label(LABEL_C, Membership::In).apply(&target, &thread, &messages, &caps, now());
    match label.remote {
        Some(RemoteIntent::SetLabels { add, remove, .. }) => {
            assert_eq!(add, vec![LABEL_C]);
            assert!(remove.is_empty());
        }
        other => panic!("expected SetLabels intent, got {other:?}"),
    }
}

/// A local no-op must not become a remote round trip telling the server what it already knows.
#[test]
fn an_op_that_changes_nothing_queues_nothing() {
    let messages = mixed_thread();
    let thread = thread_of(&messages, Snooze::Inactive, Pin::Unpinned, Mute::Unmuted);
    let caps = account_caps(ArchiveMeans::DropInbox, ServerLabels::Supported);
    // A target naming no message of this thread selects nothing, so nothing changes.
    let applied = Op::SetStar(Star::Starred).apply(
        &Target::Messages(vec![MessageId::generate()]),
        &thread,
        &messages,
        &caps,
        now(),
    );
    assert!(applied.forward.changes.is_empty());
    assert!(
        applied.remote.is_none(),
        "no local change means nothing to tell the server"
    );
}

/// `recipients` is a union over To and Cc, deduplicated case-insensitively. Bcc must never
/// appear: a blind copy is not a fact the thread's other readers share.
#[test]
fn derive_rolls_up_recipients_without_bcc() {
    let mut a = message(1, 100);
    a.to = vec![addr(None, "Ada@Example.test")];
    a.cc = vec![addr(None, "cc@example.test")];
    a.bcc = vec![addr(None, "blind@example.test")];
    let mut b = message(2, 200);
    // Same person, different spelling: one entry, first spelling wins.
    b.to = vec![addr(None, "ada@example.test")];
    b.cc = vec![];
    b.bcc = vec![];

    let summary = derive(&[a, b]);
    let emails: Vec<&str> = summary
        .recipients
        .iter()
        .map(|a| a.email.as_str())
        .collect();
    assert_eq!(emails, vec!["Ada@example.test", "cc@example.test"]);
    assert!(
        !summary.recipients.iter().any(|a| a.email.contains("blind")),
        "Bcc must not surface in a list row"
    );
}

/// The list's paperclip counts files, not the images an HTML body shows inline.
#[test]
fn embedded_images_are_not_counted_as_attachments() {
    let mut newsletter = message(1, 10);
    newsletter.attachments = vec![
        Attachment {
            inline: Inline::Embedded {
                cid: mail_domain::ContentId::parse("logo@x").unwrap(),
            },
            ..attachment("logo.png")
        },
        Attachment {
            inline: Inline::Embedded {
                cid: mail_domain::ContentId::parse("banner@x").unwrap(),
            },
            ..attachment("banner.png")
        },
    ];
    let mut report = message(2, 20);
    report.attachments = vec![
        attachment("report.pdf"),
        Attachment {
            inline: Inline::Embedded {
                cid: mail_domain::ContentId::parse("chart@x").unwrap(),
            },
            ..attachment("chart.png")
        },
    ];

    let only_images = derive(&[newsletter.clone()]);
    assert_eq!(only_images.attachments, Attachments::None);
    let both = derive(&[newsletter, report]);
    assert_eq!(both.attachments, Attachments::Present { count: 1 });
}

// ---------------------------------------------------------------------------------------
// Op::Destroy -- delete forever, from Trash or Spam only, and never undone.
// ---------------------------------------------------------------------------------------

/// One message per role, each in its own place in the thread: which of them `Destroy` removes.
#[test]
fn destroy_removes_only_what_is_in_trash_or_spam() {
    // (the role a message is in, whether Delete forever may remove it)
    const CASES: &[(MailboxRole, bool)] = &[
        (MailboxRole::Inbox, false),
        (MailboxRole::Archive, false),
        (MailboxRole::Sent, false),
        (MailboxRole::Drafts, false),
        (MailboxRole::Trash, true),
        (MailboxRole::Spam, true),
    ];
    for (role, removed) in CASES {
        let mut only = message(1, 100);
        only.mailbox = *role;
        let messages = vec![only];
        let thread = thread_of(&messages, Snooze::Inactive, Pin::Unpinned, Mute::Unmuted);
        for target in [
            Target::Threads(vec![THREAD]),
            Target::Messages(vec![mid(1)]),
        ] {
            let applied = Op::Destroy.apply(&target, &thread, &messages, &server_caps(), now());
            if *removed {
                assert_eq!(
                    applied.forward.changes,
                    vec![Change::MessageDelete(mid(1))],
                    "{role:?} via {target:?}"
                );
                assert_eq!(
                    applied.remote,
                    Some(RemoteIntent::Destroy {
                        messages: vec![mid(1)]
                    }),
                    "{role:?} via {target:?}"
                );
            } else {
                assert!(
                    applied.forward.changes.is_empty(),
                    "{role:?} via {target:?}: refused, so nothing changes here"
                );
                assert_eq!(
                    applied.remote, None,
                    "{role:?} via {target:?}: refused, so nothing is queued"
                );
            }
            assert!(
                applied.inverse.changes.is_empty(),
                "{role:?}: a destroyed message has no way back"
            );
        }
    }
}

#[test]
fn destroying_a_thread_leaves_its_messages_outside_trash_alone() {
    // m1 is in the inbox, m2 archived, m3 in Trash: only m3 goes, and the server hears of m3 only.
    let messages = mixed_thread();
    let thread = thread_of(&messages, Snooze::Inactive, Pin::Unpinned, Mute::Unmuted);
    let applied = Op::Destroy.apply(
        &Target::Threads(vec![THREAD]),
        &thread,
        &messages,
        &server_caps(),
        now(),
    );
    assert_eq!(applied.forward.changes, vec![Change::MessageDelete(mid(3))]);
    assert!(applied.inverse.changes.is_empty());
    assert_eq!(
        applied.remote,
        Some(RemoteIntent::Destroy {
            messages: vec![mid(3)]
        })
    );
}

#[test]
fn destroy_reaches_the_server_even_where_filing_is_local() {
    // Left on a POP3 server or a local-archive account, the message would be fetched again.
    let mut trashed = message(1, 100);
    trashed.mailbox = MailboxRole::Spam;
    let messages = vec![trashed];
    let thread = thread_of(&messages, Snooze::Inactive, Pin::Unpinned, Mute::Unmuted);
    let local = account_caps(ArchiveMeans::LocalOnly, ServerLabels::LocalOnly);
    let applied = Op::Destroy.apply(
        &Target::Threads(vec![THREAD]),
        &thread,
        &messages,
        &local,
        now(),
    );
    assert_eq!(
        applied.remote,
        Some(RemoteIntent::Destroy {
            messages: vec![mid(1)]
        })
    );
}

proptest! {
    /// Whatever the thread and target, Destroy removes exactly the targeted messages in Trash or
    /// Spam, leaves the rest as they were, and has nothing to undo.
    #[test]
    fn destroy_never_reaches_past_trash_and_spam(
        (messages, target) in arb_state_and_target(),
    ) {
        let thread = thread_of(&messages, Snooze::Inactive, Pin::Unpinned, Mute::Unmuted);
        let applied = Op::Destroy.apply(&target, &thread, &messages, &server_caps(), now());
        let named = |m: &Message| match &target {
            Target::Threads(ids) => ids.contains(&m.thread),
            Target::Messages(ids) => ids.contains(&m.id),
        };
        let expected: Vec<Change> = messages
            .iter()
            .filter(|m| named(m) && matches!(m.mailbox, MailboxRole::Trash | MailboxRole::Spam))
            .map(|m| Change::MessageDelete(m.id))
            .collect();
        prop_assert_eq!(&applied.forward.changes, &expected);
        prop_assert!(applied.inverse.changes.is_empty());
        prop_assert_eq!(applied.remote.is_some(), !expected.is_empty());
    }
}

// ---------------------------------------------------------------------------------------
// Flag colours
// ---------------------------------------------------------------------------------------

/// A coloured flag asks the server for that colour, on every account kind: a server that keeps
/// no colours still keeps the flag.
#[test]
fn a_flag_in_a_colour_asks_the_server_for_it() {
    let messages = mixed_thread();
    let thread = thread_of(&messages, Snooze::Inactive, Pin::Unpinned, Mute::Unmuted);
    let target = Target::Threads(vec![THREAD]);
    for caps in [
        server_caps(),
        account_caps(ArchiveMeans::LocalOnly, ServerLabels::LocalOnly),
    ] {
        let applied = Op::Flag(Hue::Green).apply(&target, &thread, &messages, &caps, now());
        assert_eq!(
            applied.remote,
            Some(RemoteIntent::SetFlag {
                messages: vec![mid(1), mid(2), mid(3)],
                hue: Hue::Green,
            }),
            "{:?}",
            caps.labels
        );
    }
}

/// Clearing a coloured flag puts its colour back to red, as the server's keywords go with
/// `\Flagged`, and the undo brings the colour back.
#[test]
fn unstarring_a_coloured_flag_puts_the_colour_back_to_red() {
    let mut messages = mixed_thread();
    messages[1].flag = Hue::Orange;
    let thread = thread_of(&messages, Snooze::Inactive, Pin::Unpinned, Mute::Unmuted);
    assert_eq!(
        thread.summary.flag,
        Hue::Orange,
        "the thread wears its flag's colour"
    );
    let applied = Op::SetStar(Star::Unstarred).apply(
        &Target::Threads(vec![THREAD]),
        &thread,
        &messages,
        &server_caps(),
        now(),
    );
    assert_eq!(
        applied.forward.changes,
        vec![
            Change::MessageStar(mid(2), Star::Unstarred),
            Change::MessageFlag(mid(2), Hue::Red),
        ]
    );
    assert_eq!(
        applied.inverse.changes,
        vec![
            Change::MessageStar(mid(2), Star::Starred),
            Change::MessageFlag(mid(2), Hue::Orange),
        ]
    );
}

/// The thread's colour is its newest starred message's, whatever older ones say.
#[test]
fn a_thread_wears_its_newest_flag() {
    let mut messages = mixed_thread();
    messages[0].star = Star::Starred;
    messages[0].flag = Hue::Blue;
    messages[1].flag = Hue::Yellow;
    messages[2].flag = Hue::Purple;
    let thread = thread_of(&messages, Snooze::Inactive, Pin::Unpinned, Mute::Unmuted);
    // m3 is newest but not starred: its colour is not a flag.
    assert_eq!(thread.summary.flag, Hue::Yellow);
}

// ---------------------------------------------------------------------------------------
// The preview: what a list can show before the operation is written.
// ---------------------------------------------------------------------------------------

/// `messages` after `patch`, the way the store writes it; deleted ones gone.
fn after_patch(mut messages: Vec<Message>, patch: &Patch) -> Vec<Message> {
    for change in &patch.changes {
        match change {
            Change::MessageRead(id, read) => find(&mut messages, *id).read = *read,
            Change::MessageStar(id, star) => find(&mut messages, *id).star = *star,
            Change::MessageFlag(id, hue) => find(&mut messages, *id).flag = *hue,
            Change::MessageMailbox(id, role) => find(&mut messages, *id).mailbox = *role,
            Change::MessageLabel(id, label, Membership::In) => {
                let m = find(&mut messages, *id);
                if !m.labels.contains(label) {
                    m.labels.push(*label);
                }
            }
            Change::MessageLabel(id, label, Membership::Out) => {
                find(&mut messages, *id).labels.retain(|l| l != label);
            }
            Change::MessageDelete(id) => messages.retain(|m| m.id != *id),
            // Thread-level state is the summary's own, set below.
            Change::ThreadSnooze(..)
            | Change::ThreadPin(..)
            | Change::ThreadMute(..)
            | Change::ThreadFollowUp(..) => {}
            other => panic!("an Op never produces {other:?}"),
        }
    }
    messages
}

proptest! {
    /// Where a preview says what a conversation becomes, it is what summarising the messages the
    /// operation leaves gives; where it says the conversation is gone, none is left. It may say
    /// it does not know, but only for the two things a summary cannot tell.
    #[test]
    fn a_preview_agrees_with_summarising_what_apply_leaves(
        messages in arb_messages(),
        snooze in arb_snooze(),
        pin in arb_pin(),
        mute in arb_mute(),
        follow_up in arb_follow_up(),
        op in prop_oneof![arb_op(), Just(Op::Destroy)],
    ) {
        let thread = following(&messages, snooze, pin, mute, follow_up);
        let applied = op.apply(
            &Target::Threads(vec![THREAD]),
            &thread,
            &messages,
            &server_caps(),
            now(),
        );
        let left = after_patch(messages.clone(), &applied.forward);
        // Thread-level state the operation sets, as the store writes it.
        let (mut snooze, mut pin, mut mute, mut follow_up) = (snooze, pin, mute, follow_up);
        for change in &applied.forward.changes {
            match change {
                Change::ThreadSnooze(_, v) => snooze = *v,
                Change::ThreadPin(_, v) => pin = *v,
                Change::ThreadMute(_, v) => mute = *v,
                Change::ThreadFollowUp(_, v) => follow_up = *v,
                _ => {}
            }
        }
        match op.preview(&thread.summary) {
            OpPreview::Gone => prop_assert!(left.is_empty()),
            OpPreview::Becomes(shown) => {
                prop_assert!(!left.is_empty());
                let mut real = ThreadSummary::derive(THREAD, &left, snooze, pin, mute, follow_up);
                let mut shown = *shown;
                real.labels.sort_unstable();
                shown.labels.sort_unstable();
                prop_assert_eq!(shown, real);
            }
            OpPreview::Unknown => prop_assert!(
                matches!(op, Op::Destroy | Op::SetStar(Star::Starred)),
                "{:?} cannot be previewed, though a summary says enough",
                op
            ),
        }
    }
}
