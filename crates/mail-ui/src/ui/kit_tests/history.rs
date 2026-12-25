use crate::ui::fixtures::work;
use mail_ui_kit::history::history;

#[tokio::test]
async fn senders_are_counted_by_conversation_and_matched_whole() {
    let built = work().await;
    let _ = (built.root.path(), built.dana, built.sam);
    let seen = history(&crate::ui::fixtures::client(&built.store)).await;

    let dana = seen.get("Dana@Example.com").expect("Dana has written");
    assert_eq!(dana.threads, 2, "Dana started two conversations");
    assert_eq!(dana.name.as_deref(), Some("Dana Okafor"));
    assert!(!dana.replied, "nobody has written to Dana yet");

    let stranger = seen
        .get("no-reply@g00gle-security.xyz")
        .expect("the spoof is in the fixture");
    assert_eq!(stranger.threads, 1, "one conversation is a first mail");

    assert!(
        seen.get("example.com").is_none(),
        "a domain is not a sender"
    );
    assert!(
        seen.get("ana@example.com").is_none(),
        "an address is compared whole"
    );
}

#[tokio::test]
async fn writing_to_someone_is_what_replied_means() {
    use mail_domain::*;
    let built = work().await;
    let before = history(&crate::ui::fixtures::client(&built.store)).await;
    assert!(!before.get("dana@example.com").is_some_and(|d| d.replied));
    // A message sent from the Google account to Dana, as a sync of its Sent folder brings it.
    let google =
        mail_domain::id::account_id_from_uuid(uuid::uuid!("00000000-0000-4000-8000-0000000000b1"));
    let raw =
        crate::ui::fixtures::kept_blob(&built.store, b"Subject: Re: Design review\r\n\r\nyes\r\n")
            .await;
    let message = Message {
        id: MessageId::generate(),
        thread: ThreadId::generate(),
        account: google.clone(),
        key: MessageKey::Rfc(
            mail_domain::RfcMessageId::parse("sent-to-dana@example.test").unwrap(),
        ),
        date: jiff::Timestamp::now(),
        from: Some(Address {
            name: None,
            email: "poh@acme.example".parse().unwrap(),
        }),
        reply_to: vec![],
        to: vec![Address {
            name: None,
            email: "Dana@Example.com".parse().unwrap(),
        }],
        cc: vec![],
        bcc: vec![],
        subject: "Re: Design review".to_owned(),
        in_reply_to: None,
        references: vec![],
        rfc_message_id: mail_domain::RfcMessageId::parse("sent-to-dana@example.test"),
        read: ReadState::Read,
        star: Star::Unstarred,
        flag: mail_domain::Hue::Red,
        marks: Default::default(),
        mailbox: MailboxRole::Sent,
        labels: vec![],
        body: Body::Present {
            text: Some("yes".to_owned()),
            raw,
        },
        attachments: vec![],
    };
    mail_core::client::testing::core::write::ingest(
        &built.store,
        &google,
        Ingest {
            mailbox: MailboxRef {
                account: google.clone(),
                path: "INBOX".to_owned(),
            },
            validity: UidValidity::Same,
            cursor: None,
            messages: vec![Fetched {
                remote: RemoteRef::Pop {
                    uidl: "sent-to-dana".to_owned(),
                },
                key: message.key.clone(),
                raw,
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
    .unwrap();
    let after = history(&crate::ui::fixtures::client(&built.store)).await;
    assert!(
        after.get("dana@example.com").is_some_and(|d| d.replied),
        "a message to Dana from one of your accounts did not count"
    );
    let affinity = after.affinity();
    assert!(
        affinity.get("dana@example.com").is_some_and(|s| s.replied),
        "the ranker did not get the same history"
    );
    assert_eq!(
        after.names().get("dana@example.com").map(String::as_str),
        Some("Dana Okafor")
    );
}
