//! A request for a read receipt (RFC 8098 §2), read from whole messages.

use email_headers::{Limits, Mailbox, ReceiptRequest, ReturnPathCheck};

/// A message asking for a receipt, with a `Received` trail.
const ASKING: &[u8] = b"\
Return-Path: <bounce+x1@example.test>\r\n\
Received: from mx.internal.reader.test (10.0.0.7) by imap.reader.test\r\n\
Delivered-To: me@reader.test\r\n\
From: Ada <ada@example.test>\r\n\
To: me@reader.test\r\n\
Subject: Quarterly figures\r\n\
Message-ID: <figures-1@example.test>\r\n\
Disposition-Notification-To: Ada <ada@example.test>\r\n\
\r\n\
Please confirm you have seen these.\r\n\
";

/// `raw` without the header lines starting with any of `drop`, and with `extra` added.
fn with_headers(raw: &[u8], drop: &[&str], extra: &str) -> Vec<u8> {
    let text = std::str::from_utf8(raw).unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    let mut out: Vec<&str> = head
        .split("\r\n")
        .filter(|line| !drop.iter().any(|name| line.starts_with(name)))
        .collect();
    if !extra.is_empty() {
        out.push(extra);
    }
    format!("{}\r\n\r\n{body}", out.join("\r\n")).into_bytes()
}

#[test]
fn a_request_is_seen_with_where_the_receipt_would_go() {
    let ask = ReceiptRequest::from_message(ASKING).expect("it asks");
    assert_eq!(ask.notify_to.len(), 1);
    let first: &Mailbox = ask.notify_to.first().unwrap();
    assert_eq!(first.name.as_deref(), Some("Ada"));
    assert_eq!(first.address, "ada@example.test");
    assert_eq!(ask.return_path, ReturnPathCheck::Agrees);
}

/// `(name, the header dropped from ASKING, the header added, what the ask reads of the
/// return path)`.
#[test]
fn the_ask_reads_the_return_path() {
    let cases: Vec<(&str, &str, &str, Option<ReturnPathCheck>)> = vec![
        (
            "a message that does not ask is not asking",
            "Disposition-Notification-To",
            "",
            None,
        ),
        (
            "a request with no address is not asking",
            "Disposition-Notification-To",
            "Disposition-Notification-To: not an address",
            None,
        ),
        (
            // RFC 8098 §2.1: anyone can write the header, and a receipt confirms the mailbox is read.
            "a request to another domain than the return path is flagged",
            "Disposition-Notification-To",
            "Disposition-Notification-To: tracker@collector.test",
            Some(ReturnPathCheck::Differs {
                return_path: "bounce+x1@example.test".to_owned(),
            }),
        ),
        (
            "with no return path there is nothing to compare",
            "Return-Path",
            "",
            Some(ReturnPathCheck::Unknown),
        ),
        (
            "with an empty return path there is nothing to compare",
            "Return-Path",
            "Return-Path: <>",
            Some(ReturnPathCheck::Unknown),
        ),
        (
            "the domain comparison ignores case",
            "Return-Path",
            "Return-Path: <Bounces@EXAMPLE.test>",
            Some(ReturnPathCheck::Agrees),
        ),
    ];
    for (name, drop, extra, want) in cases {
        let raw = with_headers(ASKING, &[drop], extra);
        assert_eq!(
            ReceiptRequest::from_message(&raw).map(|ask| ask.return_path),
            want,
            "{name}"
        );
    }
}

#[test]
fn a_disposition_notification_is_never_answered() {
    let report = with_headers(
        ASKING,
        &[],
        "Content-Type: multipart/report; report-type=disposition-notification; boundary=b",
    );
    assert_eq!(ReceiptRequest::from_message(&report), None);
}

/// One click must not mail a crowd: a request naming more than `max_notify_to` addresses is
/// read as no request at all.
#[test]
fn a_request_to_a_crowd_is_no_request() {
    let limit = Limits::default().max_notify_to;
    let names = |n: usize| {
        (0..n)
            .map(|i| format!("u{i}@example.test"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let at_limit = with_headers(
        ASKING,
        &["Disposition-Notification-To"],
        &format!("Disposition-Notification-To: {}", names(limit)),
    );
    assert_eq!(
        ReceiptRequest::from_message(&at_limit).map(|ask| ask.notify_to.len()),
        Some(limit)
    );
    let past = with_headers(
        ASKING,
        &["Disposition-Notification-To"],
        &format!("Disposition-Notification-To: {}", names(limit + 1)),
    );
    assert_eq!(ReceiptRequest::from_message(&past), None);
    let thousands = with_headers(
        ASKING,
        &["Disposition-Notification-To"],
        &format!("Disposition-Notification-To: {}", names(10_000)),
    );
    assert_eq!(ReceiptRequest::from_message(&thousands), None);
    // The same address twice is one address.
    let twice = with_headers(
        ASKING,
        &["Disposition-Notification-To"],
        "Disposition-Notification-To: a@example.test, A@example.test",
    );
    assert_eq!(
        ReceiptRequest::from_message(&twice).map(|ask| ask.notify_to.len()),
        Some(1)
    );
}

#[test]
fn the_body_is_not_read_and_not_copied() {
    let mut raw = ASKING.to_vec();
    raw.extend(std::iter::repeat_n(0xE9u8, 1_000_000));
    assert!(ReceiptRequest::from_message(&raw).is_some());
}
