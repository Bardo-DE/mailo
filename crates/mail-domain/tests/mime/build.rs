//! A reply's In-Reply-To and References are what the recipient threads on.

use crate::support::{self, addr, at, emails, sender};
use email_headers::ReturnPathCheck;
use mail_domain::mime::{Disclosure, MimeError, base64_len, build, parse, posting};
use mail_domain::{
    BlobHash, DeliveryReport, Draft, Identity, Inline, Message, MessageId, PendingAttachment,
    Priority, ReceiptRequest,
};

struct ThreadCase {
    name: &'static str,
    /// `false` builds a new message: the parent is ignored.
    pass_parent: bool,
    references: &'static [&'static str],
    rfc_message_id: Option<&'static str>,
    expect_irt: Option<&'static str>,
    expect_refs: &'static [&'static str],
}

const THREADS: &[ThreadCase] = &[
    ThreadCase {
        name: "reply appends the parent id",
        pass_parent: true,
        references: &["root@example.test", "mid@example.test"],
        rfc_message_id: Some("parent@example.test"),
        expect_irt: Some("parent@example.test"),
        expect_refs: &[
            "root@example.test",
            "mid@example.test",
            "parent@example.test",
        ],
    },
    ThreadCase {
        name: "parent id already in references moves to the end",
        pass_parent: true,
        references: &["parent@example.test", "root@example.test"],
        rfc_message_id: Some("parent@example.test"),
        expect_irt: Some("parent@example.test"),
        expect_refs: &["root@example.test", "parent@example.test"],
    },
    ThreadCase {
        name: "parent without a message-id keeps its references",
        pass_parent: true,
        references: &["root@example.test"],
        rfc_message_id: None,
        expect_irt: None,
        expect_refs: &["root@example.test"],
    },
    ThreadCase {
        name: "parent id alone becomes references",
        pass_parent: true,
        references: &[],
        rfc_message_id: Some("parent@example.test"),
        expect_irt: Some("parent@example.test"),
        expect_refs: &["parent@example.test"],
    },
    ThreadCase {
        name: "a new message has no threading headers",
        pass_parent: false,
        references: &[],
        rfc_message_id: None,
        expect_irt: None,
        expect_refs: &[],
    },
];

fn identity() -> Identity {
    Identity {
        reply_to: Some(addr(None, "alias@example.test")),
        ..sender(Some("Me"), "me@example.test")
    }
}

fn draft(replying_to: Option<MessageId>, blob: Option<BlobHash>) -> Draft {
    Draft {
        cc: vec![addr(None, "cara@example.test")],
        bcc: vec![addr(None, "uma@example.test")],
        subject: "Re: Lunch".to_owned(),
        in_reply_to: replying_to,
        text: "thanks".to_owned(),
        html: Some("<p>thanks</p>".to_owned()),
        attachments: blob
            .map(|blob| PendingAttachment {
                name: "notes.bin".to_owned(),
                mime: mime::APPLICATION_OCTET_STREAM,
                blob,
                cid: None,
            })
            .into_iter()
            .collect(),
        ..support::draft()
    }
}

fn parent(references: &[&str], rfc_message_id: Option<&str>) -> Message {
    support::parent(
        references.iter().map(|id| (*id).to_owned()).collect(),
        rfc_message_id,
    )
}

#[test]
fn reply_round_trips_threading_headers() {
    let me = identity();
    let bytes = b"abc".to_vec();
    let blob = BlobHash::of(&bytes);
    for case in THREADS {
        let original = parent(case.references, case.rfc_message_id);
        let draft = draft(case.pass_parent.then_some(original.id), Some(blob));
        let parent_ref = case.pass_parent.then_some(&original);
        let raw = build(
            &draft,
            &me,
            parent_ref,
            &[(blob, bytes.clone())],
            Disclosure::Full,
        )
        .unwrap_or_else(|err| panic!("{}: {err}", case.name));
        let parsed = parse(&raw).unwrap_or_else(|err| panic!("{}: parse {err}", case.name));
        assert_eq!(
            parsed.in_reply_to.as_ref().map(|id| id.as_str()),
            case.expect_irt,
            "{}",
            case.name
        );
        assert_eq!(
            parsed
                .references
                .iter()
                .map(|id| id.as_str())
                .collect::<Vec<_>>(),
            case.expect_refs,
            "{}",
            case.name
        );
        if case.name == "reply appends the parent id" {
            assert_eq!(parsed.subject, "Re: Lunch", "{}", case.name);
            assert_eq!(parsed.text.as_deref().map(str::trim), Some("thanks"));
            assert!(
                parsed
                    .html
                    .as_deref()
                    .is_some_and(|html| html.contains("thanks")),
                "{}",
                case.name
            );
            assert_eq!(
                parsed.date.map(|date| date.as_second()),
                Some(at().as_second())
            );
            let from = parsed.from.as_ref().expect("from");
            assert_eq!(from.email, "me@example.test");
            assert_eq!(from.name.as_deref(), Some("Me"));
            assert_eq!(emails(&parsed.reply_to), vec!["alias@example.test"]);
            assert_eq!(emails(&parsed.to), vec!["bea@example.test"]);
            assert_eq!(emails(&parsed.cc), vec!["cara@example.test"]);
            assert_eq!(emails(&parsed.bcc), vec!["uma@example.test"]);
            assert_eq!(parsed.attachments.len(), 1, "{}", case.name);
            assert_eq!(parsed.attachments[0].name, "notes.bin");
            assert_eq!(parsed.attachments[0].mime, mime::APPLICATION_OCTET_STREAM);
            assert_eq!(parsed.attachments[0].bytes, bytes);
            assert_eq!(parsed.attachments[0].inline, Inline::Attached);
            let id = parsed.rfc_message_id.as_ref().expect("message-id").as_str();
            assert!(
                id.contains(&draft.id.to_string()),
                "{id} should be derived from the draft id"
            );
        }
    }
}

#[test]
fn build_rejects_unsendable_drafts() {
    let me = identity();
    let original = parent(&[], Some("parent@example.test"));
    let blob = BlobHash::of(b"attachment");

    let mut empty = draft(None, None);
    empty.to.clear();
    empty.cc.clear();
    empty.bcc.clear();
    let err = build(&empty, &me, None, &[], Disclosure::Full).expect_err("no recipients");
    assert!(matches!(err, MimeError::NoRecipients), "{err:?}");

    let mut bcc_only = empty.clone();
    bcc_only.bcc.push(addr(None, "uma@example.test"));
    let raw = build(&bcc_only, &me, None, &[], Disclosure::Full).expect("bcc alone is a recipient");
    let parsed = parse(&raw).expect("bcc-only message parses");
    assert_eq!(emails(&parsed.bcc), vec!["uma@example.test"]);

    let missing = draft(Some(original.id), Some(blob));
    let err =
        build(&missing, &me, Some(&original), &[], Disclosure::Full).expect_err("missing blob");
    assert!(
        matches!(err, MimeError::MissingPart(ref got) if got == &blob.to_string()),
        "{err:?}"
    );
}

#[test]
fn hostile_header_values_cannot_inject_a_header() {
    let me = identity();
    let mut draft = draft(None, Some(BlobHash::of(b"attachment")));
    let blob = draft.attachments[0].blob;
    draft.subject = "Hello\r\nBcc: injected@evil.test".to_owned();
    // An address with a line break in it is not one: it cannot reach a draft at all.
    assert!(
        "a@b.test\r\nBcc: injected@evil.test"
            .parse::<mail_domain::EmailAddress>()
            .is_err()
    );
    draft.to = vec![addr(Some("Evil\r\nBcc: also@evil.test"), "a@b.test")];
    draft.cc.clear();
    draft.bcc.clear();
    draft.attachments[0].mime =
        mail_domain::media_type::parse("text/plain\r\nBcc: injected@evil.test");
    draft.attachments[0].name = "notes\r\nBcc: injected@evil.test.bin".to_owned();
    let raw = build(
        &draft,
        &me,
        None,
        &[(blob, b"abc".to_vec())],
        Disclosure::Full,
    )
    .expect("builds");
    let parsed = parse(&raw).expect("parses");
    assert!(
        parsed.bcc.is_empty(),
        "injected bcc landed in the message: {parsed:?}"
    );
    assert_eq!(parsed.to.len(), 1);
    assert_eq!(parsed.to[0].email, "a@b.test");
    assert_eq!(parsed.attachments[0].mime, mime::APPLICATION_OCTET_STREAM);
}

/// Blind copies must reach their recipients without the other recipients learning of them.
///
/// The two halves of that sentence pull in opposite directions, and a client that gets either
/// half wrong fails quietly: strip `Bcc` from the headers but not add it to the envelope and
/// the blind recipient never receives the mail; leave it in the headers and everyone on `To`
/// sees exactly who was copied in confidence. Nothing bounces either way.
mod blind_copies {
    use super::*;

    /// One draft with To, Cc and Bcc: the wire bytes never name the blind recipient, the
    /// envelope carries every recipient, and MAIL FROM is the identity. The stored copy built
    /// with `Disclosure::Full` keeps Bcc, which `build_rejects_unsendable_drafts` checks.
    #[test]
    fn a_blind_copy_is_enveloped_and_never_written() {
        let me = identity();
        let draft = draft(None, None);

        let raw = build(&draft, &me, None, &[], Disclosure::HideBlind).expect("builds");
        let parsed = parse(&raw).expect("parses");
        assert!(
            parsed.bcc.is_empty(),
            "wire: a Bcc header reached the wire: {:?}",
            parsed.bcc
        );
        // Not merely absent from the parsed struct — absent from the bytes. A header the
        // parser happens not to surface would still be delivered verbatim.
        let text = String::from_utf8_lossy(&raw).to_lowercase();
        assert!(
            !text.contains("bcc:"),
            "wire: raw bytes still carry a Bcc header"
        );
        assert!(
            !text.contains("uma@example.test"),
            "wire: the blind address appears in the transmitted bytes"
        );

        let post = posting(&draft, &me, None, &[]).expect("has recipients");
        // To, Cc and Bcc alike: the envelope is how the blind copy is actually delivered.
        for rcpt in ["bea@example.test", "cara@example.test", "uma@example.test"] {
            assert!(
                post.rcpt_to.contains(&rcpt.to_owned()),
                "envelope: {rcpt} would never receive this: {:?}",
                post.rcpt_to
            );
        }
        assert!(
            !String::from_utf8_lossy(&post.message)
                .to_lowercase()
                .contains("bcc:"),
            "envelope: posting must build with HideBlind"
        );

        // The fixture identity has `reply_to: alias@example.test`. MAIL FROM is the return
        // path for bounces; pointing it at a list alias sends every bounce to the list.
        assert_eq!(me.reply_to.as_ref().unwrap().email, "alias@example.test");
        assert_eq!(
            post.mail_from, "me@example.test",
            "mail from: the identity, not its reply-to"
        );
    }

    #[test]
    fn someone_on_both_to_and_bcc_is_delivered_to_once() {
        let me = identity();
        let mut draft = draft(None, None);
        draft.bcc = vec![addr(None, "BEA@example.test")];
        let post = posting(&draft, &me, None, &[]).expect("has recipients");

        // Case-insensitively the same mailbox. Two RCPT TO lines mean two copies.
        assert_eq!(
            post.rcpt_to,
            vec![
                "bea@example.test".to_owned(),
                "cara@example.test".to_owned()
            ],
            "duplicate recipient survived"
        );
    }

    #[test]
    fn a_blind_only_message_still_builds_and_still_has_an_envelope() {
        // Nothing in the headers names anyone. RFC 5322 requires only Date and From, so this
        // is a valid message — and the earlier NoRecipients guard must not reject it just
        // because hiding Bcc left the header set empty.
        let me = identity();
        let mut draft = draft(None, None);
        draft.to.clear();
        draft.cc.clear();

        let post = posting(&draft, &me, None, &[]).expect("bcc alone is still a recipient");
        assert_eq!(post.rcpt_to, vec!["uma@example.test".to_owned()]);
        let parsed = parse(&post.message).expect("parses");
        assert!(parsed.to.is_empty() && parsed.cc.is_empty() && parsed.bcc.is_empty());
    }

    #[test]
    fn a_draft_with_nobody_on_it_is_refused_rather_than_sent_into_the_void() {
        let me = identity();
        let mut draft = draft(None, None);
        draft.to.clear();
        draft.cc.clear();
        draft.bcc.clear();
        assert!(matches!(
            posting(&draft, &me, None, &[]),
            Err(MimeError::NoRecipients)
        ));
    }
}

#[test]
fn a_draft_that_asks_for_a_receipt_says_so_and_one_that_does_not_does_not() {
    let me = identity();
    let mut asking = draft(None, None);
    asking.receipt = ReceiptRequest::Requested;
    let sent = posting(&asking, &me, None, &[]).unwrap();
    let text = String::from_utf8_lossy(&sent.message);
    // To the sender's own address, not the identity's `Reply-To` alias: the recipient's client
    // compares it with the return path, which is `mail_from`.
    assert!(
        text.contains("Disposition-Notification-To: \"Me\" <me@example.test>\r\n"),
        "{text}"
    );
    let with_path = [
        b"Return-Path: <".as_slice(),
        sent.mail_from.as_bytes(),
        b">\r\n",
        &sent.message,
    ]
    .concat();
    let ask = support::receipt_request(&with_path).expect("the built message asks");
    assert_eq!(ask.notify_to[0].address, "me@example.test");
    assert_eq!(ask.return_path, ReturnPathCheck::Agrees);

    let plain = posting(&draft(None, None), &me, None, &[]).unwrap();
    assert!(!String::from_utf8_lossy(&plain.message).contains("Disposition-Notification-To"));
    assert_eq!(support::receipt_request(&plain.message), None);
}

/// One priority's headers: what `X-Priority` and `Importance` say, or `None` for neither.
struct PriorityCase {
    priority: Priority,
    expect: Option<(&'static str, &'static str)>,
}

const PRIORITIES: &[PriorityCase] = &[
    PriorityCase {
        priority: Priority::High,
        expect: Some(("1", "high")),
    },
    PriorityCase {
        priority: Priority::Normal,
        expect: None,
    },
    PriorityCase {
        priority: Priority::Low,
        expect: Some(("5", "low")),
    },
];

#[test]
fn a_priority_is_written_both_ways_and_normal_writes_neither() {
    let me = identity();
    for case in PRIORITIES {
        let mut draft = draft(None, None);
        draft.priority = case.priority;
        let sent = posting(&draft, &me, None, &[]).unwrap();
        let text = String::from_utf8_lossy(&sent.message);
        let header = |name: &str| {
            text.split("\r\n\r\n")
                .next()
                .unwrap_or("")
                .split("\r\n")
                .filter_map(|line| line.split_once(": "))
                .filter(|(field, _)| field.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.to_owned())
                .collect::<Vec<_>>()
        };
        match case.expect {
            Some((x_priority, importance)) => {
                assert_eq!(
                    header("X-Priority"),
                    [x_priority],
                    "{:?}: {text}",
                    case.priority
                );
                assert_eq!(
                    header("Importance"),
                    [importance],
                    "{:?}: {text}",
                    case.priority
                );
            }
            None => {
                assert!(
                    header("X-Priority").is_empty(),
                    "{:?}: {text}",
                    case.priority
                );
                assert!(
                    header("Importance").is_empty(),
                    "{:?}: {text}",
                    case.priority
                );
            }
        }
    }
}

#[test]
fn a_draft_with_no_html_goes_as_plain_text_alone() {
    let me = identity();
    let mut plain = draft(None, None);
    plain.html = None;
    let sent = posting(&plain, &me, None, &[]).unwrap();
    let text = String::from_utf8_lossy(&sent.message).to_ascii_lowercase();
    assert!(text.contains("content-type: text/plain"), "{text}");
    assert!(!text.contains("text/html"), "{text}");
    assert!(!text.contains("multipart/alternative"), "{text}");
    let parsed = parse(&sent.message).unwrap();
    assert_eq!(parsed.text.as_deref().map(str::trim_end), Some("thanks"));
    assert_eq!(parsed.html, None);

    // The same draft with its HTML is both, as the composer's rich text sends.
    let rich = posting(&draft(None, None), &me, None, &[]).unwrap();
    let text = String::from_utf8_lossy(&rich.message).to_ascii_lowercase();
    assert!(text.contains("multipart/alternative"), "{text}");
}

#[test]
fn a_delivery_report_is_asked_of_the_envelope_and_never_of_the_bytes() {
    let me = identity();
    // One part, so no boundary is drawn that could differ between the two builds.
    let mut asking = draft(None, None);
    asking.html = None;
    asking.delivery = DeliveryReport::Requested;
    let asked = posting(&asking, &me, None, &[]).unwrap();
    assert_eq!(asked.delivery, DeliveryReport::Requested);
    let unasked = Draft {
        delivery: DeliveryReport::Unrequested,
        original: None,
        automatic: false,
        ..asking.clone()
    };
    let plain = posting(&unasked, &me, None, &[]).unwrap();
    assert_eq!(plain.delivery, DeliveryReport::Unrequested);
    // Only the request differs: the message itself is byte for byte the same.
    assert_eq!(asked.message, plain.message);
}

#[test]
fn a_message_passed_on_as_it_was_goes_under_what_was_written() {
    let me = identity();
    let html = b"<hr><p>Quarterly <a href=\"https://example.test/q\">numbers</a>\
        <img src=\"cid:chart@example.test\"></p>";
    let chart = BlobHash::of(b"chart");
    let forward = |above: Option<&str>| Draft {
        text: "see <below>".to_owned(),
        html: above.map(str::to_owned),
        original: Some(mail_domain::Original {
            text: "---------- Forwarded message ----------\r\nQuarterly numbers".to_owned(),
            html: BlobHash::of(html),
            pictures: vec![mail_domain::PendingAttachment {
                name: "chart.png".to_owned(),
                mime: mime::IMAGE_PNG,
                blob: chart,
                cid: mail_domain::ContentId::parse("chart@example.test"),
            }],
        }),
        ..draft(None, None)
    };
    let parts = [
        (BlobHash::of(html), html.to_vec()),
        (chart, b"chart".to_vec()),
    ];
    // (what the editor wrote as HTML, what stands above the original in the HTML part)
    for (above, written) in [
        (Some("<p>see below</p>"), "<p>see below</p><hr>"),
        // A plain-text message still sends the original's HTML, its own words escaped above.
        (None, "see &lt;below&gt;</div><hr>"),
    ] {
        let sent = posting(&forward(above), &me, None, &parts).unwrap();
        let parsed = parse(&sent.message).unwrap();
        let text = parsed.text.unwrap();
        let mine = text.find("see <below>").unwrap();
        assert!(mine < text.find("Quarterly numbers").unwrap(), "{text}");
        let body = parsed.html.unwrap();
        assert!(body.contains(written), "{body}");
        assert!(body.contains("href=\"https://example.test/q\""), "{body}");
        let picture = parsed
            .attachments
            .iter()
            .find(|part| part.name == "chart.png")
            .expect("the picture goes with it");
        assert!(
            matches!(picture.inline, mail_domain::Inline::Embedded { .. }),
            "{:?}",
            picture.inline
        );
    }

    let missing = posting(&forward(None), &me, None, &parts[1..]);
    assert!(
        matches!(missing, Err(MimeError::MissingPart(_))),
        "{missing:?}"
    );
}

/// A message carried whole, as forwarding one as an attachment does. RFC 2046 §5.2.1 allows a
/// `message/rfc822` part only `7bit`, `8bit` or `binary`; mail-builder gives every part that is
/// not text base64, which a reader that honours the RFC shows as an opaque file.
mod enclosed_message {
    use super::*;

    struct Case {
        name: &'static str,
        carried: &'static str,
        /// What the part's body must be: the carried bytes, lines ending in CRLF.
        expect: &'static str,
        encoding: &'static str,
    }

    const CASES: &[Case] = &[
        Case {
            name: "short ASCII lines",
            carried: "From: ada@example.test\r\nSubject: Lunch\r\n\r\nThursday?\r\n",
            expect: "From: ada@example.test\r\nSubject: Lunch\r\n\r\nThursday?\r\n",
            encoding: "7bit",
        },
        Case {
            name: "8-bit bytes",
            carried: "From: ada@example.test\r\nSubject: Lunch\r\nContent-Type: text/plain; \
                      charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\nUn café ?\r\n",
            expect: "From: ada@example.test\r\nSubject: Lunch\r\nContent-Type: text/plain; \
                     charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\nUn café ?\r\n",
            encoding: "8bit",
        },
        Case {
            name: "bare line feeds, as an mbox import stores them",
            carried: "From: ada@example.test\nSubject: Lunch\n\nThursday?\n",
            expect: "From: ada@example.test\r\nSubject: Lunch\r\n\r\nThursday?\r\n",
            encoding: "7bit",
        },
    ];

    fn carrying(bytes: &[u8]) -> Vec<u8> {
        let blob = BlobHash::of(b"attachment");
        let mut draft = draft(None, Some(blob));
        draft.html = None;
        draft.attachments[0].name = "Lunch.eml".to_owned();
        draft.attachments[0].mime = mail_domain::media_type::parse("message/rfc822");
        build(
            &draft,
            &identity(),
            None,
            &[(blob, bytes.to_vec())],
            Disclosure::HideBlind,
        )
        .unwrap()
    }

    /// The enclosed part's own header block and body, found by its content type.
    fn part(built: &[u8]) -> (String, Vec<u8>) {
        let parsed = mail_parser::MessageParser::default().parse(built).unwrap();
        let part = parsed
            .parts()
            .find(|part| {
                part.content_type()
                    .is_some_and(|ct| ct.ctype() == "message" && ct.subtype() == Some("rfc822"))
            })
            .expect("a message/rfc822 part");
        let header = built[part.offset_header() as usize..part.offset_body() as usize].to_vec();
        let body = built[part.offset_body() as usize..part.offset_end() as usize].to_vec();
        (String::from_utf8_lossy(&header).into_owned(), body)
    }

    #[test]
    fn it_goes_as_the_bytes_it_is_under_an_encoding_rfc_2046_allows() {
        for case in CASES {
            let built = carrying(case.carried.as_bytes());
            let (header, body) = part(&built);
            assert!(
                header.contains(&format!("Content-Transfer-Encoding: {}\r\n", case.encoding)),
                "{}: {header}",
                case.name
            );
            assert!(
                !header.to_ascii_lowercase().contains("base64"),
                "{}: {header}",
                case.name
            );
            assert!(
                header.contains("attachment") && header.contains("Lunch.eml"),
                "{}: {header}",
                case.name
            );
            assert!(
                body.starts_with(case.expect.as_bytes()),
                "{}: {:?}",
                case.name,
                String::from_utf8_lossy(&body)
            );
            let rest = &body[case.expect.len()..];
            assert!(
                rest.iter().all(|byte| matches!(byte, b'\r' | b'\n')),
                "{}: more than the message in the part: {:?}",
                case.name,
                String::from_utf8_lossy(rest)
            );
        }
    }

    #[test]
    fn it_parses_back_to_the_message_it_carried() {
        for case in CASES {
            let built = carrying(case.carried.as_bytes());
            let outer = parse(&built).unwrap();
            assert_eq!(outer.attachments.len(), 1, "{}", case.name);
            assert_eq!(
                outer.attachments[0].mime.essence_str(),
                "message/rfc822",
                "{}",
                case.name
            );
            let inner = parse(&outer.attachments[0].bytes).unwrap();
            // What was carried, in its canonical CRLF form (the case's `expect`).
            let original = parse(case.expect.as_bytes()).unwrap();
            assert_eq!(inner.subject, original.subject, "{}", case.name);
            assert_eq!(inner.from, original.from, "{}", case.name);
            assert_eq!(inner.text, original.text, "{}", case.name);
        }
    }

    #[test]
    fn a_message_smtp_cannot_carry_as_itself_goes_as_a_file_never_as_binary() {
        // A line over 998 octets (RFC 5322 §2.1.1) and a NUL: both need `binary`, which this
        // client's submission cannot negotiate, and base64 under message/rfc822 is forbidden.
        let long = format!(
            "From: ada@example.test\r\nSubject: Long\r\n\r\n{}\r\n",
            "x".repeat(1200)
        );
        let nul = b"From: ada@example.test\r\nSubject: Nul\r\n\r\na\0b\r\n".to_vec();
        for carried in [long.into_bytes(), nul] {
            let built = carrying(&carried);
            let text = String::from_utf8_lossy(&built).to_ascii_lowercase();
            assert!(!text.contains("transfer-encoding: binary"), "{text}");
            assert!(!text.contains("message/rfc822"), "{text}");
            let outer = parse(&built).unwrap();
            assert_eq!(outer.attachments.len(), 1);
            assert_eq!(outer.attachments[0].mime, mime::APPLICATION_OCTET_STREAM);
            assert_eq!(outer.attachments[0].name, "Lunch.eml");
            // Every byte still arrives, with its line ends made CRLF.
            assert_eq!(outer.attachments[0].bytes, carried);
            for line in built.split(|b| *b == b'\n') {
                assert!(line.len() <= 999, "a line of {} octets", line.len());
            }
        }
    }
}

/// The text part says it is flowed, so its soft breaks at 72 are not read as the sender's.
#[test]
fn the_text_part_is_labelled_flowed() {
    let mut plain = draft(None, None);
    plain.html = None;
    let sent = posting(&plain, &identity(), None, &[]).unwrap();
    let parsed = parse(&sent.message).unwrap();
    assert_eq!(
        parsed.flowed,
        mail_domain::mime::Flowed::Flowed {
            delsp: mail_domain::mime::Delsp::No
        }
    );
}

/// A redirect is the original, every byte as it came, beneath a `Resent-` block; its envelope is
/// the new recipients alone, and what the original's journey left on it (`Return-Path`, a sent
/// copy's `Bcc`) stays behind.
#[test]
fn a_redirect_is_the_original_beneath_its_resent_block() {
    let original = b"Return-Path: <ada@example.test>\r\n\
                     From: Ada <ada@example.test>\r\n\
                     To: me@example.test\r\n\
                     Bcc: secret@example.test\r\n\
                     Date: Sat, 14 Mar 2026 09:00:00 +0000\r\n\
                     Message-ID: <first@example.test>\r\n\
                     Subject: Plans\r\n\
                     \r\n\
                     The plan is on.\r\n";
    let me = addr(Some("Zoë Me"), "me@example.test");
    let id = mail_domain::DraftId::generate();
    let to = [
        addr(Some("Bea"), "bea@example.test"),
        addr(None, "BEA@example.test"),
        addr(None, "cy@example.test"),
    ];
    let post = mail_domain::mime::resent(
        original,
        &mail_domain::mime::Resending {
            from: &me,
            to: &to,
            at: at(),
            id,
        },
    )
    .expect("a redirect");
    assert_eq!(post.mail_from, "me@example.test");
    assert_eq!(post.rcpt_to, ["bea@example.test", "cy@example.test"]);

    let text = String::from_utf8(post.message.clone()).unwrap();
    let head: Vec<&str> = text.lines().take(4).collect();
    assert!(
        head[0].starts_with("Resent-Date: Sun, 15 Mar 2026 12:00:00"),
        "{text}"
    );
    assert!(head[1].starts_with("Resent-From: ") && head[1].contains("<me@example.test>"));
    assert!(
        head[1].contains("=?utf-8?"),
        "a name outside ASCII is encoded: {}",
        head[1]
    );
    assert!(
        head[2].starts_with("Resent-To: \"Bea\" <bea@example.test>"),
        "{}",
        head[2]
    );
    assert_eq!(head[3], format!("Resent-Message-ID: <{id}@example.test>"));
    assert!(email_headers::date::is_resent(&post.message));
    for gone in ["Return-Path", "Bcc", "secret@example.test"] {
        assert!(!text.contains(gone), "{gone} left behind: {text}");
    }
    // The rest is the original's own: its author, date, id and body read back unchanged.
    assert!(text.ends_with(
        "From: Ada <ada@example.test>\r\nTo: me@example.test\r\n\
         Date: Sat, 14 Mar 2026 09:00:00 +0000\r\nMessage-ID: <first@example.test>\r\n\
         Subject: Plans\r\n\r\nThe plan is on.\r\n"
    ));
    let parsed = parse(&post.message).expect("still a message");
    assert_eq!(parsed.from, Some(addr(Some("Ada"), "ada@example.test")));
    assert_eq!(
        parsed.rfc_message_id.as_ref().map(|id| id.as_str()),
        Some("first@example.test")
    );

    // Leaving later moves the redirect's own date and never its author's.
    let left = jiff::civil::date(2026, 3, 16)
        .at(8, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp();
    let stamped =
        String::from_utf8(email_headers::date::replace(&post.message, left.into())).unwrap();
    assert!(stamped.starts_with("Resent-Date: Mon, 16 Mar 2026 08:00:00 +0000\r\n"));
    assert!(stamped.contains("Date: Sat, 14 Mar 2026 09:00:00 +0000\r\n"));

    let nobody = mail_domain::mime::resent(
        original,
        &mail_domain::mime::Resending {
            from: &me,
            to: &[],
            at: at(),
            id,
        },
    );
    assert!(matches!(nobody, Err(MimeError::NoRecipients)));
}

/// What [`base64_len`] says an attachment costs is what it adds to the built message: measured
/// against an empty one, at a line's edge and either side of it.
#[test]
fn an_attachment_costs_what_base64_len_says() {
    let me = identity();
    let blob = BlobHash::of(b"attachment");
    let built = |len: usize| {
        // High bytes, so the part is base64 and not text.
        let bytes = vec![0xFF_u8; len];
        build(
            &draft(None, Some(blob)),
            &me,
            None,
            &[(blob, bytes)],
            Disclosure::Full,
        )
        .unwrap_or_else(|err| panic!("{len}: {err}"))
    };
    // Boundaries are drawn at random and are not all one length, so they are taken out of what is
    // measured: two builds of one shape draw each as often.
    let measured = |len: usize| {
        let bytes = built(len);
        let text = String::from_utf8_lossy(&bytes);
        let mut boundaries: Vec<&str> = text
            .split("boundary=\"")
            .skip(1)
            .filter_map(|rest| rest.split('"').next())
            .collect();
        boundaries.sort_unstable();
        boundaries.dedup();
        let drawn: usize = boundaries
            .iter()
            .map(|boundary| text.matches(boundary).count() * boundary.len())
            .sum();
        (bytes.len() - drawn) as u64
    };
    let empty = measured(0);
    for len in [1_usize, 2, 3, 56, 57, 58, 114, 1000, 70_000] {
        assert_eq!(
            measured(len) - empty,
            base64_len(len as u64),
            "an attachment of {len} octets"
        );
    }
    let table: &[(u64, u64)] = &[(0, 0), (1, 6), (57, 78), (58, 84), (114, 156)];
    for (octets, expected) in table {
        assert_eq!(base64_len(*octets), *expected, "{octets} octets");
    }
}
