//! `mailo import` and `mailo export` against a real store and real files in a temporary
//! directory: formats in, the local-only account, idempotency, a search out, and the local
//! account's absence from everything that talks to a server.

use jiff::Timestamp;
use mail_app::cli;
use mail_core::ClientRegistry;
use mail_core::Environment;
use mail_core::Store;
use mail_core::compose;
use mail_core::export;
use mail_core::import;
use mail_core::sync;
use mail_domain::AccountId;
use mail_domain::archive::maildir::INFO;
use mail_domain::archive::mbox;
use mail_domain::id::new_account_id;
use mail_domain::*;
use std::sync::Arc;

fn now() -> Timestamp {
    Timestamp::from_second(1_700_000_000).unwrap()
}

async fn fresh_store() -> (Arc<Store>, tempfile::TempDir) {
    let (dir, store) = mail_core::fixtures::seed::open().await;
    (Arc::new(store), dir)
}

/// A small Takeout-style mbox: a thread of two, one of them unread in the inbox, the other
/// archived under a label with a comma in it, and a body line that begins `From `.
const TAKEOUT: &str = "\
From 1@xxx Tue Nov 07 13:20:51 +0000 2023
X-Gmail-Labels: Inbox,Unread
Message-ID: <first@example.test>
From: Ada <ada@example.test>
To: me@example.test
Subject: Lunch on Friday
Date: Tue, 07 Nov 2023 13:20:51 +0000

Shall we?
>From the archive, a quoted line.

From 2@xxx Wed Nov 08 09:00:00 +0000 2023
X-Gmail-Labels: Archived,\"Trips, 2023\",Starred
Message-ID: <second@example.test>
In-Reply-To: <first@example.test>
References: <first@example.test>
From: Bob <bob@example.test>
To: ada@example.test
Subject: Re: Lunch on Friday
Date: Wed, 08 Nov 2023 09:00:00 +0000

Yes, noon.

";

fn quiet(_: &mail_logic::transfer::Imported) {}

fn write(dir: &std::path::Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

async fn local_account(store: &Store) -> AccountId {
    sync::local_accounts(store)
        .await
        .into_iter()
        .next()
        .expect("the local account exists after an import")
}

async fn every_message(store: &Arc<Store>, account: AccountId) -> Vec<Message> {
    let client = crate::cli_mail::client(store);
    let stored = client.stored();
    let page = stored
        .threads(
            &mail_logic::scope::Scope::All,
            &Query {
                filter: Filter::Account(account),
                sort: Sort {
                    property: Property::Date,
                    dir: SortDir::Asc,
                },
                page: PageReq {
                    after: None,
                    limit: 1000,
                },
            },
            now(),
        )
        .await
        .unwrap();
    let mut out = Vec::new();
    for summary in &page.items {
        for id in stored.thread(summary.id).await.unwrap().messages {
            out.push(stored.message(id).await.unwrap());
        }
    }
    out.sort_by_key(|m| m.date);
    out
}

#[tokio::test]
async fn a_takeout_mbox_lands_in_local_folders_threaded_labelled_and_only_once() {
    let (store, dir) = fresh_store().await;
    let path = write(dir.path(), "All mail.mbox", TAKEOUT.as_bytes());
    let source = import::detect(&path).unwrap();
    assert_eq!(source, import::Source::new(&import::Mbox, path.clone()));

    let first = import::into_local(&store, &source, now(), &mut quiet)
        .await
        .unwrap();
    assert_eq!((first.read, first.added, first.already), (2, 2, 0));

    let again = import::into_local(&store, &source, now(), &mut quiet)
        .await
        .unwrap();
    assert_eq!(
        (again.read, again.added, again.already),
        (2, 0, 2),
        "re-importing the same file keeps nothing twice"
    );

    let account = local_account(&store).await;
    let messages = every_message(&store, account.clone()).await;
    assert_eq!(messages.len(), 2);
    let (lunch, reply) = (&messages[0], &messages[1]);
    assert_eq!(
        lunch.thread, reply.thread,
        "the reply threads onto the first"
    );
    assert_eq!(lunch.mailbox, MailboxRole::Inbox);
    assert_eq!(lunch.read, ReadState::Unread);
    assert_eq!(reply.mailbox, MailboxRole::Archive);
    assert_eq!(reply.read, ReadState::Read);
    assert_eq!(reply.star, Star::Starred);
    let names: Vec<String> = crate::cli_mail::client(&store)
        .stored()
        .labels(account)
        .await
        .unwrap()
        .into_iter()
        .filter(|l| reply.labels.contains(&l.id))
        .map(|l| l.name)
        .collect();
    assert_eq!(names, vec!["Trips, 2023".to_owned()]);

    // The body line was unquoted on the way in, and the bytes are stored in CRLF.
    let Body::Present { raw, .. } = &lunch.body else {
        panic!("imported with a body")
    };
    let bytes = mail_core::fixtures::seed::blob_bytes(&store, raw).await;
    let text = String::from_utf8_lossy(&bytes);
    assert!(
        text.contains("\r\nFrom the archive, a quoted line.\r\n"),
        "{text}"
    );

    // And it is searchable like any other mail.
    let found = export::select(
        &store,
        &mail_logic::scope::Scope::All,
        &export::What::Words("noon".to_owned()),
        now(),
    )
    .await
    .unwrap();
    assert_eq!(found, vec![reply.id]);
}

#[tokio::test]
async fn a_maildir_keeps_its_flags_and_its_folders() {
    let (store, dir) = fresh_store().await;
    let root = dir.path().join("Mail");
    for sub in [
        "cur",
        "new",
        "tmp",
        ".Receipts/cur",
        ".Receipts/new",
        ".Sent/cur",
    ] {
        std::fs::create_dir_all(root.join(sub)).unwrap();
    }
    let message = |id: &str, subject: &str| {
        format!(
            "Message-ID: <{id}@example.test>\nFrom: a@example.test\nSubject: {subject}\n\
             Date: Tue, 07 Nov 2023 13:20:51 +0000\n\nbody\n"
        )
    };
    write(
        &root.join("new"),
        "1699363251.M1P1Q1.host",
        message("new", "fresh").as_bytes(),
    );
    write(
        &root.join("cur"),
        &format!("1699363252.M1P1Q2.host{INFO}2,FS"),
        message("starred", "starred").as_bytes(),
    );
    write(
        &root.join(".Receipts/cur"),
        &format!("1699363253.M1P1Q3.host{INFO}2,S"),
        message("receipt", "a receipt").as_bytes(),
    );
    write(
        &root.join(".Sent/cur"),
        &format!("1699363254.M1P1Q4.host{INFO}2,S"),
        message("sent", "sent one").as_bytes(),
    );

    let source = import::detect(&root).unwrap();
    assert_eq!(source, import::Source::new(&import::Maildir, root.clone()));
    let total = import::into_local(&store, &source, now(), &mut quiet)
        .await
        .unwrap();
    assert_eq!(total.added, 4);

    let account = local_account(&store).await;
    let messages = every_message(&store, account.clone()).await;
    let by_subject = |subject: &str| {
        messages
            .iter()
            .find(|m| m.subject == subject)
            .unwrap_or_else(|| panic!("{subject} was imported"))
    };
    assert_eq!(by_subject("fresh").read, ReadState::Unread);
    assert_eq!(by_subject("fresh").mailbox, MailboxRole::Inbox);
    assert_eq!(by_subject("starred").star, Star::Starred);
    assert_eq!(by_subject("starred").read, ReadState::Read);
    assert_eq!(by_subject("a receipt").mailbox, MailboxRole::Archive);
    assert_eq!(by_subject("a receipt").labels.len(), 1);
    assert_eq!(by_subject("sent one").mailbox, MailboxRole::Sent);
}

#[tokio::test]
async fn a_single_eml_is_one_message_even_in_crlf() {
    let (store, dir) = fresh_store().await;
    let path = write(
        dir.path(),
        "note.eml",
        b"From: a@example.test\r\nSubject: just one\r\n\r\nhello\r\n",
    );
    let source = import::detect(&path).unwrap();
    assert_eq!(source, import::Source::new(&import::Eml, path.clone()));
    let first = import::into_local(&store, &source, now(), &mut quiet)
        .await
        .unwrap();
    assert_eq!(first.added, 1);
    // No Message-ID: the identity is a digest that includes the bytes, so it still dedupes.
    let again = import::into_local(&store, &source, now(), &mut quiet)
        .await
        .unwrap();
    assert_eq!((again.added, again.already), (0, 1));
}

#[tokio::test]
async fn a_thunderbird_profile_lands_in_local_folders_once_without_its_deleted_mail() {
    let (store, dir) = fresh_store().await;
    let profile = dir.path().join("abcd1234.default-release");
    let local = profile.join("Mail").join("Local Folders");
    std::fs::create_dir_all(local.join("Receipts.sbd")).unwrap();
    write(&profile, "prefs.js", b"user_pref(\"x\", 1);\n");
    write(&local, "Inbox.msf", b"");
    let message = |status: &str, id: &str, subject: &str| {
        format!(
            "From - Tue Nov 07 13:20:51 2023\nX-Mozilla-Status: {status}\n\
             Message-ID: <{id}@example.test>\nFrom: a@example.test\nTo: me@example.test\n\
             Subject: {subject}\nDate: Tue, 07 Nov 2023 13:20:51 +0000\n\nbody\n\n"
        )
    };
    let inbox = message("0000", "new", "still unread") + &message("0009", "gone", "deleted");
    write(&local, "Inbox", inbox.as_bytes());
    write(
        &local.join("Receipts.sbd"),
        "2023",
        message("0001", "receipt", "a receipt").as_bytes(),
    );

    let source = import::detect(&profile).unwrap();
    assert_eq!(
        source,
        import::Source::new(&import::Thunderbird, profile.clone())
    );
    let first = import::into_local(&store, &source, now(), &mut quiet)
        .await
        .unwrap();
    assert_eq!(
        (first.read, first.added),
        (2, 2),
        "the deleted one is left behind"
    );
    let again = import::into_local(&store, &source, now(), &mut quiet)
        .await
        .unwrap();
    assert_eq!((again.added, again.already), (0, 2));

    let messages = every_message(&store, local_account(&store).await).await;
    let by_subject = |subject: &str| {
        messages
            .iter()
            .find(|m| m.subject == subject)
            .unwrap_or_else(|| panic!("{subject} was imported"))
            .clone()
    };
    let unread = by_subject("still unread");
    assert_eq!(
        (unread.mailbox, unread.read),
        (MailboxRole::Inbox, ReadState::Unread)
    );
    let receipt = by_subject("a receipt");
    assert_eq!(
        (receipt.mailbox, receipt.read),
        (MailboxRole::Archive, ReadState::Read)
    );
    assert_eq!(receipt.labels.len(), 1);
}

#[tokio::test]
async fn a_search_exports_to_mbox_and_reads_back_the_same_bytes() {
    let (store, dir) = fresh_store().await;
    let path = write(dir.path(), "in.mbox", TAKEOUT.as_bytes());
    import::into_local(&store, &import::detect(&path).unwrap(), now(), &mut quiet)
        .await
        .unwrap();

    let chosen = export::select(
        &store,
        &mail_logic::scope::Scope::All,
        &export::What::Words("from:bob".to_owned()),
        now(),
    )
    .await
    .unwrap();
    assert_eq!(chosen.len(), 1, "only Bob's message, not the thread");
    let out = dir.path().join("out.mbox");
    let done = export::export(
        &store,
        &Environment::default(),
        &chosen,
        &export::Target::new(&export::MboxWriter, out.clone()),
        now(),
        &mut |_| {},
    )
    .await
    .unwrap();
    assert_eq!(done.written, 1);

    let file = std::fs::File::open(&out).unwrap();
    let back: Vec<_> = mbox::Reader::new(std::io::BufReader::new(file))
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(back.len(), 1);
    assert!(String::from_utf8_lossy(&back[0].raw).contains("Yes, noon."));
    assert_eq!(back[0].envelope.sender, "bob@example.test");

    // Never over an existing file.
    assert!(
        export::export(
            &store,
            &Environment::default(),
            &chosen,
            &export::Target::new(&export::MboxWriter, out),
            now(),
            &mut |_| {}
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn everything_exports_to_a_maildir_that_imports_back_as_the_same_mail() {
    let (store, dir) = fresh_store().await;
    let path = write(dir.path(), "in.mbox", TAKEOUT.as_bytes());
    import::into_local(&store, &import::detect(&path).unwrap(), now(), &mut quiet)
        .await
        .unwrap();

    let all = export::select(
        &store,
        &mail_logic::scope::Scope::All,
        &export::What::Words("all".to_owned()),
        now(),
    )
    .await
    .unwrap();
    let root = dir.path().join("Exported");
    let done = export::export(
        &store,
        &Environment::default(),
        &all,
        &export::Target::new(&export::MaildirWriter, root.clone()),
        now(),
        &mut |_| {},
    )
    .await
    .unwrap();
    assert_eq!(done.written, 2);
    // The archived message went to its label's folder, flagged read and starred.
    let receipts: Vec<String> = std::fs::read_dir(root.join(".Trips, 2023/cur"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(receipts.len(), 1);
    assert!(
        receipts[0].ends_with(&format!("{INFO}2,FS")),
        "{receipts:?}"
    );

    // Importing the export into a fresh store gives the same messages back.
    let (fresh, _fresh_dir) = fresh_store().await;
    let total = import::into_local(&fresh, &import::detect(&root).unwrap(), now(), &mut quiet)
        .await
        .unwrap();
    assert_eq!(total.added, 2);
    let reply = every_message(&fresh, local_account(&fresh).await)
        .await
        .into_iter()
        .find(|m| m.subject.starts_with("Re:"))
        .unwrap();
    assert_eq!(reply.star, Star::Starred);
    assert_eq!(reply.mailbox, MailboxRole::Archive);

    // And into .eml files, one each.
    let emls = dir.path().join("emls");
    let done = export::export(
        &store,
        &Environment::default(),
        &all,
        &export::Target::new(&export::EmlWriter, emls.clone()),
        now(),
        &mut |_| {},
    )
    .await
    .unwrap();
    assert_eq!(done.written, 2);
    assert_eq!(std::fs::read_dir(emls).unwrap().count(), 2);
}

/// An export is someone's mail: every file it writes, in each format, is its owner's alone
/// whatever the umask, as an attachment saved to disk is.
#[cfg(unix)]
#[tokio::test]
async fn every_file_an_export_writes_is_its_owner_s_alone() {
    use std::os::unix::fs::PermissionsExt as _;
    fn files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                files(&path, out);
            } else {
                out.push(path);
            }
        }
    }
    let (store, dir) = fresh_store().await;
    let path = write(dir.path(), "in.mbox", TAKEOUT.as_bytes());
    import::into_local(&store, &import::detect(&path).unwrap(), now(), &mut quiet)
        .await
        .unwrap();
    let all = export::select(
        &store,
        &mail_logic::scope::Scope::All,
        &export::What::Words("all".to_owned()),
        now(),
    )
    .await
    .unwrap();
    let out = dir.path().join("out");
    let targets = [
        export::Target::new(&export::MboxWriter, out.join("all.mbox")),
        export::Target::new(&export::MaildirWriter, out.join("Maildir")),
        export::Target::new(&export::EmlWriter, out.join("emls")),
    ];
    std::fs::create_dir(&out).unwrap();
    for target in &targets {
        let done = export::export(
            &store,
            &Environment::default(),
            &all,
            target,
            now(),
            &mut |_| {},
        )
        .await
        .unwrap();
        assert_eq!(done.written, 2);
    }
    let mut written = Vec::new();
    files(&out, &mut written);
    // The mbox, two messages in the Maildir, its folder's marker, and two .eml files.
    assert!(written.len() >= 5, "{written:?}");
    for file in written {
        let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "{} is {mode:o}", file.display());
    }
}

#[tokio::test]
async fn a_message_with_no_body_yet_is_skipped_and_counted() {
    let (store, _dir) = fresh_store().await;
    let account = new_account_id();
    mail_core::fixtures::seed::add(&store, &account, "ada@example.test").await;
    let message = Message {
        id: MessageId::generate(),
        thread: ThreadId::generate(),
        account: account.clone(),
        key: MessageKey::Rfc(
            mail_domain::RfcMessageId::parse("headers-only@example.test").unwrap(),
        ),
        date: now(),
        from: Some(Address {
            name: None,
            email: "a@example.test".parse().unwrap(),
        }),
        reply_to: vec![],
        to: vec![],
        cc: vec![],
        bcc: vec![],
        subject: "headers only".into(),
        in_reply_to: None,
        references: vec![],
        rfc_message_id: mail_domain::RfcMessageId::parse("headers-only@example.test"),
        read: ReadState::Unread,
        star: Star::Unstarred,
        flag: mail_domain::Hue::Red,
        marks: Default::default(),
        mailbox: MailboxRole::Inbox,
        labels: vec![],
        body: Body::Absent,
        attachments: vec![],
    };
    let raw = mail_core::fixtures::seed::put_blob(&store, b"raw message").await;
    mail_core::fixtures::in_write!(store, |write| mail_core::write::import(
        &mut write,
        &account,
        Import {
            messages: vec![Kept {
                key: message.key.clone(),
                raw,
                message,
                labels: vec![],
            }],
        },
        jiff::Timestamp::now(),
    )
    .await
    .unwrap());
    let chosen = export::select(
        &store,
        &mail_logic::scope::Scope::All,
        &export::What::Words("inbox".to_owned()),
        now(),
    )
    .await
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let target = export::Target::new(&export::EmlWriter, dir.path().join("out"));
    let done = export::export(
        &store,
        &Environment::default(),
        &chosen,
        &target,
        now(),
        &mut |_| {},
    )
    .await
    .unwrap();
    assert_eq!((done.written, done.absent), (0, 1));
    assert!(mail_os::said::export::said(&done, &target.path).contains("mailo sync"));
}

/// A large IMAP message is stored rebuilt from its parts, with each attachment left on the
/// server an empty part marked so. Fetching the attachment later marks it held and leaves the
/// stored message as it was, so the attachments alone no longer say the bytes are a stand-in.
/// Exported, it would be an `.eml` with an empty PDF under the original's name.
#[tokio::test]
async fn a_message_rebuilt_from_its_parts_is_not_exported_as_the_message_even_once_its_parts_are_here()
 {
    let (store, _dir) = fresh_store().await;
    let account = new_account_id();
    mail_core::fixtures::seed::add(&store, &account, "ada@example.test").await;
    let rebuilt =
        b"From: a@example.test\r\nSubject: The report\r\nMessage-ID: <r@example.test>\r\n\
        MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"mix\"\r\n\r\n\
        --mix\r\nContent-Type: text/plain\r\n\r\nAttached.\r\n\
        --mix\r\nContent-Type: application/pdf\r\n\
        Content-Disposition: attachment; filename=\"report.pdf\"\r\n\
        X-Mailo-Remote-Section: 2\r\nX-Mailo-Remote-Octets: 2000000\r\n\r\n\r\n--mix--\r\n";
    let raw = mail_core::fixtures::seed::put_blob(&store, rebuilt).await;
    let pdf = mail_core::fixtures::seed::put_blob(&store, b"%PDF-1.4").await;
    let message = Message {
        id: MessageId::generate(),
        thread: ThreadId::generate(),
        account: account.clone(),
        key: MessageKey::Rfc(mail_domain::RfcMessageId::parse("r@example.test").unwrap()),
        date: now(),
        from: Some(Address {
            name: None,
            email: "a@example.test".parse().unwrap(),
        }),
        reply_to: vec![],
        to: vec![],
        cc: vec![],
        bcc: vec![],
        subject: "The report".into(),
        in_reply_to: None,
        references: vec![],
        rfc_message_id: mail_domain::RfcMessageId::parse("r@example.test"),
        read: ReadState::Unread,
        star: Star::Unstarred,
        flag: mail_domain::Hue::Red,
        marks: Default::default(),
        mailbox: MailboxRole::Inbox,
        labels: vec![],
        body: Body::Present {
            text: Some("Attached.".into()),
            raw,
        },
        // Fetched since: held, as `Store::hold_part` leaves it.
        attachments: vec![Attachment {
            name: "report.pdf".into(),
            mime: mail_domain::media_type::parse("application/pdf"),
            size: 8,
            content: PartContent::Held(pdf),
            inline: Inline::Attached,
        }],
    };
    mail_core::fixtures::in_write!(store, |write| mail_core::write::import(
        &mut write,
        &account,
        Import {
            messages: vec![Kept {
                key: message.key.clone(),
                raw,
                message,
                labels: vec![],
            }],
        },
        jiff::Timestamp::now(),
    )
    .await
    .unwrap());
    let chosen = export::select(
        &store,
        &mail_logic::scope::Scope::All,
        &export::What::Words("inbox".to_owned()),
        now(),
    )
    .await
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let target = export::Target::new(&export::EmlWriter, dir.path().join("out"));
    let done = export::export(
        &store,
        &Environment::default(),
        &chosen,
        &target,
        now(),
        &mut |_| {},
    )
    .await
    .unwrap();
    assert_eq!((done.written, done.partial), (0, 1));
}

#[tokio::test]
async fn sync_never_touches_the_local_account() {
    let (store, dir) = fresh_store().await;
    let path = write(dir.path(), "in.mbox", TAKEOUT.as_bytes());
    import::into_local(&store, &import::detect(&path).unwrap(), now(), &mut quiet)
        .await
        .unwrap();
    let before = every_message(&store, local_account(&store).await).await;

    // A vault with no keyring: asking it for a credential would end the pass in an error.
    let ends = mail_core::Mail::new(store.clone(), tokio::runtime::Handle::current())
        .with_vault(mail_core::Vault::unavailable())
        .with_clients(ClientRegistry::default())
        .with_clock(mail_core::mail::Clock::following(now))
        .sync()
        .run(Default::default())
        .await
        .unwrap();
    assert!(ends.is_empty(), "an account with no server was passed over");
    let said = cli::sync::run_text(
        &mail_core::gather::accounts(&store, &Default::default())
            .await
            .unwrap(),
        &ends,
    );
    assert!(said.contains("kept on this computer"), "{said}");
    assert_eq!(
        every_message(&store, local_account(&store).await).await,
        before
    );

    // No folder work, and no sending.
    let listed = cli::run(
        &crate::cli_mail::mail_at(&store, now()),
        &cli::Command::Folder { verb: None },
    )
    .await
    .unwrap();
    assert!(listed.contains("only labels"), "{listed}");
    // An identity by hand: the local account has none, which is the point, but a draft row
    // must name one.
    let local = local_account(&store).await;
    let identity = mail_core::fixtures::seed::add_identity(
        &store,
        &local,
        "me@example.test",
        IsDefault::Default,
    )
    .await;
    let draft = Draft {
        id: DraftId::generate(),
        account: local.clone(),
        identity,
        to: vec![Address {
            name: None,
            email: "bob@example.test".parse().unwrap(),
        }],
        cc: vec![],
        bcc: vec![],
        subject: "from nowhere".into(),
        in_reply_to: None,
        forward_of: None,
        text: "hi".into(),
        html: None,
        attachments: vec![],
        state: SendState::Editing,
        updated: now(),
        receipt: ReceiptRequest::Unrequested,
        openpgp: None,
        smime: None,
        priority: mail_domain::Priority::Normal,
        delivery: mail_domain::DeliveryReport::Unrequested,
        original: None,
        automatic: false,
    };
    mail_core::fixtures::in_write!(store, |write| mail_core::write::apply(
        &mut write,
        &draft.account,
        &Patch {
            id: ChangeId::generate(),
            changes: vec![Change::DraftUpsert(Box::new(draft.clone()))],
        },
        jiff::Timestamp::now(),
    )
    .await
    .unwrap());
    let refused = compose::send(
        &store,
        &mail_core::Vault::unavailable(),
        &mail_logic::protection::no_passphrase,
        draft.id,
        now(),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(refused.contains("no server to send from"), "{refused}");
}

#[test]
fn the_commands_parse() {
    let args = |words: &[&str]| words.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>();
    assert_eq!(
        crate::cli_mail::parse(&args(&["import", "a.mbox"])).unwrap(),
        cli::Command::Import {
            path: "a.mbox".into(),
            to_mailbox: None,
        }
    );
    assert_eq!(
        crate::cli_mail::parse(&args(&[
            "import",
            "Mail",
            "--to-mailbox",
            "ada@example.test",
            "Old"
        ]))
        .unwrap(),
        cli::Command::Import {
            path: "Mail".into(),
            to_mailbox: Some(vec!["ada@example.test".into(), "Old".into()]),
        }
    );
    assert_eq!(
        crate::cli_mail::parse(&args(&[
            "export",
            "from:ada",
            "is:unread",
            "--mbox",
            "out.mbox"
        ]))
        .unwrap(),
        cli::Command::Export(cli::Export {
            query: "from:ada is:unread".into(),
            target: export::Target::new(&export::MboxWriter, "out.mbox".into()),
        })
    );
    assert!(crate::cli_mail::parse(&args(&["export", "--mbox", "out.mbox"])).is_err());
    assert!(crate::cli_mail::parse(&args(&["export", "inbox"])).is_err());
}
