//! Getting a file out of a message, and the file name that comes with it.
//!
//! The name on an attachment is a MIME parameter chosen by whoever sent the message. It is not a
//! fact about the file and it is not a promise about where it belongs: `../../.ssh/
//! authorized_keys` is a well-formed attachment name. Everything here is about the difference
//! between what a message claims and what gets written.

use crate::support::{account, edit_messages, store};
use mail_core::attach;
use mail_core::fixtures::{in_read, in_write, seed};
use mail_core::{CoreError, Store};
use mail_domain::*;
use mail_store::message as stored;

/// A message carrying one attachment with the name a sender chose.
async fn with_attachment(store: &Store, claimed: &str, bytes: &[u8]) -> MessageId {
    ingested(store, claimed, bytes, b"raw", Here::Whole).await
}

/// How much of a message the fixture stores.
#[derive(Clone, Copy, PartialEq)]
enum Here {
    Whole,
    HeadersOnly,
}

/// The fixture's message as first stored: its bytes `sent`, and its body as `here` says. A
/// stored body is never replaced by an upsert, so a test that needs other bytes starts here.
async fn ingested(
    store: &Store,
    claimed: &str,
    bytes: &[u8],
    sent: &[u8],
    here: Here,
) -> MessageId {
    let (raw, held) = in_write!(store, |write| (
        mail_store::blob::put(&mut write, sent).await.unwrap(),
        mail_store::blob::put(&mut write, bytes).await.unwrap(),
    ));
    let thread = seed::bare_thread(store, &account()).await;
    let rfc = seed::rfc(&format!("{}@example.test", uuid::Uuid::new_v4()));
    let record = stored::Record {
        key: MessageKey::Rfc(rfc.clone()),
        rfc_message_id: Some(rfc),
        date: jiff::Timestamp::now(),
        from: Some(seed::person("sender@example.test")),
        to: vec![],
        subject: "here you go".to_owned(),
        body: match here {
            Here::Whole => stored::Body::Whole {
                text: Some("see attached".to_owned()),
                raw,
            },
            Here::HeadersOnly => stored::Body::Headers,
        },
        parts: vec![stored::Part {
            name: Some(claimed.to_owned()),
            mime: "application/pdf".to_owned(),
            size: bytes.len() as u64,
            inline: Inline::Attached,
            content: stored::Content::Held(held),
        }],
        ..seed::record(&account(), thread, 1)
    };
    let id = record.id;
    seed::put(store, &[record]).await;
    id
}

/// A message with nothing attached, which is most of them.
async fn plain_message(store: &Store) -> MessageId {
    let id = with_attachment(store, "x.pdf", b"x").await;
    // Rewritten through the store rather than constructed separately, so the only difference
    // from the fixture above is the thing being tested.
    edit_messages(store, |message| {
        let ours = message.id == id;
        if ours {
            message.parts.clear();
        }
        ours
    })
    .await;
    id
}

mod names {
    use mail_logic::attach::safe_name;

    #[test]
    fn a_name_that_climbs_out_of_the_directory_does_not() {
        // The whole reason this function exists. Each of these is a valid MIME filename.
        for hostile in [
            "../../../.ssh/authorized_keys",
            "../../etc/passwd",
            "/etc/passwd",
            "..\\..\\Windows\\System32\\evil.dll",
            "C:\\Users\\ada\\evil.exe",
            "dir/../../../escape.sh",
        ] {
            let safe = safe_name(hostile);
            assert!(
                !safe.contains('/'),
                "{hostile:?} kept a separator: {safe:?}"
            );
            assert!(
                !safe.contains('\\'),
                "{hostile:?} kept a separator: {safe:?}"
            );
            assert!(safe != ".." && safe != ".", "{hostile:?} -> {safe:?}");
            assert!(!safe.is_empty());
        }
    }

    /// `(row, claimed name, name written)`.
    const CASES: &[(&str, &str, &str)] = &[
        // A climbing name keeps the name a person would expect, not mangled beyond recognition.
        ("climbs, unix", "../../etc/passwd", "passwd"),
        ("climbs, windows", "..\\..\\Windows\\evil.dll", "evil.dll"),
        ("absolute", "/etc/passwd", "passwd"),
        // Only dots or nothing gets a name.
        ("empty", "", "attachment"),
        ("blank", "   ", "attachment"),
        ("dot", ".", "attachment"),
        ("dot dot", "..", "attachment"),
        ("slash", "/", "attachment"),
        ("backslash", "\\", "attachment"),
        ("slashes", "///", "attachment"),
        // The rule must not be so eager that it mangles normal mail.
        ("ordinary", "report.pdf", "report.pdf"),
        (
            "spaces and brackets",
            "Q3 results (final).xlsx",
            "Q3 results (final).xlsx",
        ),
        ("not latin", "架構圖.png", "架構圖.png"),
        ("dashes", "notes-2026-09-22.md", "notes-2026-09-22.md"),
        ("dotfile", ".gitignore", ".gitignore"),
        ("ampersand", "R&D 100%.pdf", "R&D 100%.pdf"),
        // What Windows refuses, or reads as something other than a file.
        ("stream", "invoice.pdf:evil.exe", "invoice.pdf_evil.exe"),
        ("refused", "a<b>c|d?e*f\"g.txt", "a_b_c_d_e_f_g.txt"),
        ("trailing dot", "report.pdf.", "report.pdf"),
        ("trailing dot and space", "report.exe . ", "report.exe"),
        ("device", "CON", "_CON"),
        ("device with extension", "nul.txt", "_nul.txt"),
        ("numbered device", "com1.pdf", "_com1.pdf"),
        ("not a device", "console.txt", "console.txt"),
        ("not a numbered device", "com10.txt", "com10.txt"),
        // Format characters, which are not drawn but change what is: an override that shows
        // `invoice\u{202E}fdp.exe` as `invoiceexe.pdf`, a zero-width space, a byte-order mark.
        (
            "right-to-left override",
            "invoice\u{202E}fdp.exe",
            "invoicefdp.exe",
        ),
        ("isolates", "a\u{2066}b\u{2069}.txt", "ab.txt"),
        ("zero width", "re\u{200B}port.pdf", "report.pdf"),
        ("byte-order mark", "\u{FEFF}notes.md", "notes.md"),
        ("tag characters", "x\u{E0041}.txt", "x.txt"),
    ];

    #[test]
    fn safe_name_cases() {
        for &(row, claimed, want) in CASES {
            assert_eq!(safe_name(claimed), want, "{row}: {claimed:?}");
        }
    }

    #[test]
    fn control_characters_do_not_survive() {
        // A newline in a name makes a terminal print something other than what was written, and
        // a NUL truncates the name at the syscall — so the file that appears is not the file
        // the listing described.
        let sneaky = safe_name("report.pdf\n\rTotal: 0 files\u{0}.exe");
        assert!(
            !sneaky.contains('\n') && !sneaky.contains('\r'),
            "{sneaky:?}"
        );
        assert!(!sneaky.contains('\u{0}'), "{sneaky:?}");
        assert!(sneaky.starts_with("report.pdf"), "{sneaky:?}");
    }

    #[test]
    fn programs_and_scripts_are_told_from_documents() {
        for name in [
            "setup.exe",
            "x.command",
            "Run.SH",
            "a.jar",
            "invoice.pdf.js",
            "x.app",
        ] {
            assert!(mail_logic::attach::runs_when_opened(name), "{name}");
        }
        for name in [
            "report.pdf",
            "photo.jpg",
            "notes.txt",
            "archive.zip",
            "exe",
            ".sh",
        ] {
            assert!(!mail_logic::attach::runs_when_opened(name), "{name}");
        }
    }

    #[test]
    fn a_very_long_name_is_shortened_but_keeps_what_opens_it() {
        let long = format!("{}.pdf", "a".repeat(400));
        let safe = safe_name(&long);
        assert!(safe.len() <= 255, "{} bytes", safe.len());
        assert!(
            safe.ends_with(".pdf"),
            "the extension decides which program opens it: {safe:?}"
        );
    }
}

mod saving {
    use super::*;

    #[tokio::test]
    async fn an_attachment_is_written_where_it_was_asked_for_and_nowhere_else() {
        let (_db, store) = store().await;
        let id = with_attachment(&store, "../../escape.pdf", b"%PDF-1.7 pretend").await;
        let out = tempfile::tempdir().unwrap();

        let path = attach::save(&store, id, 0, out.path()).await.unwrap();

        assert_eq!(path, out.path().join("escape.pdf"));
        assert_eq!(std::fs::read(&path).unwrap(), b"%PDF-1.7 pretend");
        assert!(
            path.starts_with(out.path()),
            "it escaped the directory: {}",
            path.display()
        );
    }

    #[tokio::test]
    async fn saving_twice_keeps_both_rather_than_replacing_one() {
        // Two messages with the same attachment name is ordinary — "invoice.pdf" from the same
        // supplier every month — and losing last month's to this month's is not acceptable.
        let (_db, store) = store().await;
        let first = with_attachment(&store, "invoice.pdf", b"january").await;
        let second = with_attachment(&store, "invoice.pdf", b"february").await;
        let out = tempfile::tempdir().unwrap();

        let a = attach::save(&store, first, 0, out.path()).await.unwrap();
        let b = attach::save(&store, second, 0, out.path()).await.unwrap();

        assert_ne!(a, b, "the second overwrote the first");
        assert_eq!(std::fs::read(&a).unwrap(), b"january");
        assert_eq!(std::fs::read(&b).unwrap(), b"february");
        assert_eq!(b.file_name().unwrap(), "invoice (2).pdf");
    }

    #[tokio::test]
    async fn asking_for_an_attachment_that_is_not_there_says_how_many_are() {
        let (_db, store) = store().await;
        let id = with_attachment(&store, "one.pdf", b"x").await;
        let out = tempfile::tempdir().unwrap();

        let why = attach::save(&store, id, 7, out.path())
            .await
            .unwrap_err()
            .to_string();
        assert!(why.contains("1 attachment"), "{why}");
        assert!(why.contains("no attachment number 7"), "{why}");
    }

    #[tokio::test]
    async fn the_listing_shows_the_name_that_will_be_written() {
        // Not the claim. A listing that showed `../../escape.pdf` would be describing something
        // that does not happen.
        let (_db, store) = store().await;
        let id = with_attachment(&store, "../../escape.pdf", b"x").await;
        let out = attach::list(&store, id).await.unwrap();
        assert_eq!(out.len(), 1, "{out:?}");
        assert_eq!(out[0].name, "escape.pdf", "{out:?}");
        assert_eq!(out[0].mime, ::mime::APPLICATION_PDF, "{out:?}");
    }

    #[tokio::test]
    async fn a_message_with_nothing_attached_says_so() {
        // The shape of most mail, asked of the stored message itself rather than a copy, and
        // asserted exactly: a disjunction would be true either way.
        let (_db, store) = store().await;
        let id = plain_message(&store).await;
        let out = attach::list(&store, id).await.unwrap();
        assert!(out.is_empty(), "{out:?}");
    }
}

/// The whole chain, from bytes a server would send to a file on disk.
///
/// Everything above builds an `Attachment` by hand. This one starts from RFC 5322 bytes with a
/// hostile `filename` parameter, ingests them the way a sync does, and saves what comes out —
/// so the MIME parser, the blob the runtime writes, the listing and the name are all the real
/// ones rather than four things that agree with each other in a fixture.
mod from_the_wire {
    use super::*;

    const RAW: &[u8] = b"From: Accounts <billing@example.test>\r\n\
To: ada@example.test\r\n\
Subject: your invoice\r\n\
Date: Tue, 22 Sep 2026 09:00:00 +0800\r\n\
Message-ID: <invoice@example.test>\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/mixed; boundary=\"b1\"\r\n\
\r\n\
--b1\r\n\
Content-Type: text/plain; charset=utf-8\r\n\
Content-Transfer-Encoding: 7bit\r\n\
\r\n\
Invoice attached.\r\n\
--b1\r\n\
Content-Type: application/pdf\r\n\
Content-Disposition: attachment; filename=\"../../escape/invoice.pdf\"\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
JVBERi0xLjQKMSAwIG9iajw8L1R5cGUvQ2F0YWxvZz4+ZW5kb2JqCg==\r\n\
--b1--\r\n";

    #[tokio::test]
    async fn a_multipart_message_becomes_a_file_on_disk_under_a_name_it_did_not_choose() {
        let (_db, store) = store().await;
        seed::folders(&store, &account(), &["INBOX"]).await;
        mail_core::runtime::absorb(
            &store,
            account(),
            MailboxRef {
                account: account(),
                path: "INBOX".to_owned(),
            },
            Some(SyncCursor::Pop),
            vec![mail_core::runtime::Arrival {
                remote: RemoteRef::Pop {
                    uidl: "u1".to_owned(),
                },
                raw: RAW.to_vec(),
            }],
            false,
            jiff::Timestamp::now(),
        )
        .await
        .unwrap();

        let message_id = in_read!(store, |read| {
            let threads = mail_core::read::threads(
                &mut read,
                &Query {
                    filter: Filter::All,
                    sort: Sort {
                        property: Property::Date,
                        dir: SortDir::Desc,
                    },
                    page: PageReq {
                        after: None,
                        limit: 10,
                    },
                },
                jiff::Timestamp::now(),
            )
            .await
            .unwrap();
            mail_core::read::thread(&mut read, threads.items[0].id)
                .await
                .unwrap()
                .expect("the conversation is stored")
                .messages[0]
        });

        // The parser found it, the runtime stored its bytes, and the listing names what will be
        // written rather than what the sender asked for.
        let listed = attach::list(&store, message_id).await.unwrap();
        assert_eq!(listed.len(), 1, "{listed:?}");
        assert_eq!(
            listed[0].name, "invoice.pdf",
            "the claim reached the listing: {listed:?}"
        );
        assert_eq!(listed[0].mime, ::mime::APPLICATION_PDF, "{listed:?}");

        let out = tempfile::tempdir().unwrap();
        let path = attach::save(&store, message_id, 0, out.path())
            .await
            .unwrap();
        assert_eq!(path, out.path().join("invoice.pdf"));
        assert!(
            std::fs::read(&path).unwrap().starts_with(b"%PDF-1.4"),
            "the base64 was not decoded on the way through"
        );
        assert!(
            !out.path().join("..").join("..").join("escape").exists(),
            "something was written where the message asked"
        );
    }
}

/// Where the window puts a file when the reader is asked to save one.
mod where_it_goes {
    use super::*;

    /// Absolute as this platform counts it: Windows wants a drive for that.
    const ELSEWHERE: &str = if cfg!(windows) {
        r"C:\somewhere-else"
    } else {
        "/tmp/somewhere-else"
    };

    /// `(row, the desktop's setting, home, where it goes)`.
    const CASES: &[(&str, Option<&str>, Option<&str>, &str)] = &[
        (
            "the desktop's own download directory wins",
            Some(ELSEWHERE),
            Some("/home/nobody"),
            ELSEWHERE,
        ),
        // A relative setting would put the file wherever the process was started, which for a
        // desktop launcher is somewhere the user cannot guess and cannot be told afterwards.
        (
            "a relative setting is ignored rather than followed",
            Some("Downloads"),
            Some("/home/nobody"),
            "/home/nobody/Downloads",
        ),
        (
            "without a setting it is Downloads under home",
            None,
            Some("/home/nobody"),
            "/home/nobody/Downloads",
        ),
        (
            "with no home at all it is here rather than nowhere",
            None,
            None,
            ".",
        ),
    ];

    #[test]
    fn the_download_directory_cases() {
        for &(row, setting, home, want) in CASES {
            assert_eq!(
                attach::downloads_from(
                    setting.map(std::ffi::OsStr::new),
                    home.map(std::ffi::OsStr::new)
                ),
                std::path::PathBuf::from(want),
                "{row}"
            );
        }
    }

    #[tokio::test]
    async fn saving_twice_keeps_both_rather_than_overwriting() {
        // Saving is one request and can be made again. `free_path` already refuses to
        // overwrite; this is the property that a second request depends on. Into a directory
        // not made yet, which saving makes.
        let (_db, store) = store().await;
        let dir = tempfile::tempdir().unwrap();
        let message = with_attachment(&store, "report.pdf", b"first").await;
        let into = dir.path().join("saved");

        let one = attach::save(&store, message, 0, &into).await.unwrap();
        let two = attach::save(&store, message, 0, &into).await.unwrap();
        assert_ne!(one, two, "the second save replaced the first");
        assert!(one.exists() && two.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_where_the_name_would_go_is_not_written_through() {
        // Another program, or another user in a shared folder, leaves a link under the name a
        // save will choose. The save takes the next name and the link's target is untouched.
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target");
        std::os::unix::fs::symlink(&target, dir.path().join("report.pdf")).unwrap();

        let written = attach::write_new(dir.path(), "report.pdf", b"mail").unwrap();
        assert_eq!(written, dir.path().join("report (2).pdf"));
        assert!(!target.exists(), "the link was written through");
    }

    #[cfg(unix)]
    #[test]
    fn a_saved_file_is_its_owner_s_alone() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let written = attach::write_new(dir.path(), "report.pdf", b"mail").unwrap();
        let mode = std::fs::metadata(&written).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{mode:o}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_saved_file_carries_the_quarantine_mark() {
        let dir = tempfile::tempdir().unwrap();
        let written = attach::write_new(dir.path(), "x.command", b"echo hi").unwrap();
        let mark = mail_core::runtime::quarantine::read(&written).expect("no quarantine mark");
        assert!(
            mark.starts_with("0081;") && mark.contains(";mailo;"),
            "{mark}"
        );
    }
}

/// An attachment a sync left on the server: downloaded when saved, and only then.
mod left_on_the_server {
    use super::*;

    /// The fixture's message, with its one attachment turned into a part still on the server.
    async fn with_remote_part(store: &Store) -> MessageId {
        let id = with_attachment(store, "report.pdf", b"unused").await;
        edit_messages(store, |message| {
            let ours = message.id == id;
            if ours {
                message.parts = vec![stored::Part {
                    name: Some("report.pdf".to_owned()),
                    mime: "application/pdf".to_owned(),
                    size: 900,
                    inline: Inline::Attached,
                    content: stored::Content::Remote("2".parse().unwrap()),
                }];
            }
            ours
        })
        .await;
        id
    }

    #[tokio::test]
    async fn saving_downloads_the_part_first_and_then_writes_it() {
        let (_db, store) = store().await;
        let id = with_remote_part(&store).await;
        let out = tempfile::tempdir().unwrap();

        let mut asked = Vec::new();
        let saved = attach::fetch_and_save(&store, id, 0, out.path(), async |section| {
            asked.push(section.to_string());
            // What the network half does: store the bytes, record the part as held.
            let mut write = store.write().await?;
            let blob = mail_store::blob::put(&mut write, b"%PDF-1.4").await?;
            stored::hold_part(&mut write, id, section, blob, 8).await?;
            write.commit().await?;
            Ok(())
        })
        .await
        .unwrap();

        assert_eq!(asked, ["2"]);
        let path = out.path().join("report.pdf");
        assert_eq!(saved, path);
        assert_eq!(std::fs::read(&path).unwrap(), b"%PDF-1.4");
    }

    #[tokio::test]
    async fn a_part_already_here_is_not_downloaded_again() {
        let (_db, store) = store().await;
        let id = with_attachment(&store, "report.pdf", b"held").await;
        let out = tempfile::tempdir().unwrap();
        attach::fetch_and_save(
            &store,
            id,
            0,
            out.path(),
            async |_| -> Result<(), CoreError> { panic!("a held part must not touch the network") },
        )
        .await
        .unwrap();
        assert_eq!(
            std::fs::read(out.path().join("report.pdf")).unwrap(),
            b"held"
        );
    }

    #[tokio::test]
    async fn a_failed_download_writes_nothing_and_says_why() {
        let (_db, store) = store().await;
        let id = with_remote_part(&store).await;
        let out = tempfile::tempdir().unwrap();
        let err = attach::fetch_and_save(&store, id, 0, out.path(), async |_| {
            Err(CoreError::Stream(std::io::Error::other(
                "connection refused",
            )))
        })
        .await
        .unwrap_err()
        .to_string();
        assert!(err.contains("connection refused"), "{err}");
        assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 0);
    }

    /// `save` alone never reaches for the network, so a remote part is a clear refusal from it.
    #[tokio::test]
    async fn plain_save_says_the_part_is_still_on_the_server() {
        let (_db, store) = store().await;
        let id = with_remote_part(&store).await;
        let out = tempfile::tempdir().unwrap();
        let err = attach::save(&store, id, 0, out.path())
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("still on the server"), "{err}");
    }
}

/// The whole message as a file: the bytes the server sent, for a message that draws wrongly to
/// be handed on as it is.
mod whole_message {
    use super::*;
    use mail_core::export;

    /// A message whose stored bytes are `raw`, line ends and all.
    async fn sent_as(store: &Store, raw: &[u8]) -> MessageId {
        ingested(store, "x.pdf", b"x", raw, Here::Whole).await
    }

    #[tokio::test]
    async fn the_bytes_are_the_stored_ones_exactly_and_never_replace_a_file() {
        let (_db, store) = store().await;
        let sent = b"Subject: here you go\r\n\r\n=E9t\xe9\r\nno newline at the end";
        let id = sent_as(&store, sent).await;
        assert_eq!(
            export::raw_message(&store, id).await.unwrap().as_deref(),
            Some(&sent[..])
        );
        let out = tempfile::tempdir().unwrap();
        let first = export::save_eml(&store, id, out.path())
            .await
            .unwrap()
            .unwrap();
        let second = export::save_eml(&store, id, out.path())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first, out.path().join("here you go.eml"));
        assert_eq!(second, out.path().join("here you go (2).eml"));
        assert_eq!(std::fs::read(&first).unwrap(), sent);
        assert_eq!(std::fs::read(&second).unwrap(), sent);
    }

    /// A view of the source takes the first bytes and the size, not the whole of a large
    /// message: a stored one of 40 MB gives the few bytes asked for.
    #[tokio::test]
    async fn the_head_of_a_large_message_is_the_first_bytes_and_its_size() {
        let (_db, store) = store().await;
        let mut sent = b"Subject: big\r\n\r\n".to_vec();
        sent.resize(40 * 1024 * 1024, b'a');
        let id = sent_as(&store, &sent).await;
        let head = export::raw_head(&store, id, 1000).await.unwrap().unwrap();
        assert_eq!(head.bytes, &sent[..1000]);
        assert_eq!(head.whole, sent.len() as u64);
        let little = b"Subject: s\r\n\r\nbody";
        let small = sent_as(&store, little).await;
        let head = export::raw_head(&store, small, 1000)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(head.bytes, &little[..]);
        assert_eq!(head.whole, little.len() as u64);
        let bare = ingested(&store, "x.pdf", b"x", b"raw", Here::HeadersOnly).await;
        assert_eq!(export::raw_head(&store, bare, 1000).await.unwrap(), None);
    }

    #[tokio::test]
    async fn a_message_with_only_its_headers_here_has_none_and_writes_nothing() {
        let (_db, store) = store().await;
        let id = ingested(&store, "x.pdf", b"x", b"raw", Here::HeadersOnly).await;
        assert_eq!(export::raw_message(&store, id).await.unwrap(), None);
        let out = tempfile::tempdir().unwrap();
        assert_eq!(
            export::save_eml(&store, id, out.path()).await.unwrap(),
            None
        );
        assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 0);
    }
}

/// A part kept only inside the message's own bytes, decoded when it is opened.
mod inside {
    use super::*;
    use base64::Engine;

    const PAYLOAD: &[u8] =
        b"%PDF-1.4 not really a pdf, but bytes that must come back as they went in \x00\xff\xfe";

    /// A message that carries `PAYLOAD` as base64, in the form a server sends it.
    fn wire(content_type: &str, name: &str) -> Vec<u8> {
        let b64 = base64::engine::general_purpose::STANDARD.encode(PAYLOAD);
        format!(
            "From: a@b.test\r\nSubject: s\r\nMIME-Version: 1.0\r\n\
             Content-Type: multipart/mixed; boundary=\"b\"\r\n\r\n\
             --b\r\nContent-Type: text/plain\r\n\r\nhi\r\n\
             --b\r\nContent-Type: {content_type}\r\nContent-Transfer-Encoding: base64\r\n\
             Content-Disposition: attachment; filename=\"{name}\"\r\n\r\n{b64}\r\n--b--\r\n"
        )
        .into_bytes()
    }

    /// The fixture's message with its one attachment kept inside `sent` and nowhere else.
    async fn kept_inside(store: &Store, sent: &[u8], name: &str) -> MessageId {
        let id = ingested(store, name, PAYLOAD, sent, Here::Whole).await;
        edit_messages(store, |message| {
            let ours = message.id == id;
            if ours {
                message.parts[0].content = stored::Content::InRaw(0);
            }
            ours
        })
        .await;
        id
    }

    #[tokio::test]
    async fn a_part_inside_its_message_saves_the_same_bytes_as_one_stored_apart() {
        let (_db, store) = store().await;
        let dir = tempfile::tempdir().unwrap();
        let sent = wire("application/pdf", "doc.pdf");
        let apart = ingested(&store, "doc.pdf", PAYLOAD, &sent, Here::Whole).await;
        let inside = kept_inside(&store, &sent, "doc.pdf").await;

        let old = attach::save(&store, apart, 0, dir.path()).await.unwrap();
        let new = attach::save(&store, inside, 0, dir.path()).await.unwrap();
        assert_eq!(std::fs::read(old).unwrap(), PAYLOAD);
        assert_eq!(std::fs::read(new).unwrap(), PAYLOAD);
        // Opened again, from what was remembered.
        let again = attach::save(&store, inside, 0, dir.path()).await.unwrap();
        assert_eq!(std::fs::read(again).unwrap(), PAYLOAD);
    }

    #[tokio::test]
    async fn a_picture_preview_reads_a_part_inside_its_message() {
        let (_db, store) = store().await;
        let sent = wire("application/pdf", "doc.pdf");
        let inside = kept_inside(&store, &sent, "doc.pdf").await;
        let (kind, bytes) = mail_core::attachment_image::load(&store, inside, 0)
            .await
            .unwrap();
        assert_eq!(kind, mail_logic::attachment_image::Kind::Pdf);
        assert_eq!(bytes, PAYLOAD);
    }

    #[tokio::test]
    async fn a_message_whose_bytes_are_gone_says_so_and_does_not_panic() {
        let (_db, store) = store().await;
        let dir = tempfile::tempdir().unwrap();
        let sent = wire("application/pdf", "doc.pdf");

        // No raw bytes held at all.
        let headers_only = ingested(&store, "doc.pdf", PAYLOAD, &sent, Here::HeadersOnly).await;
        // Raw bytes named, and not in the store.
        let lost = kept_inside(&store, &sent, "lost.pdf").await;
        edit_messages(&store, |message| {
            let ours = message.id == lost;
            if ours {
                message.body = stored::Body::Whole {
                    text: None,
                    raw: BlobHash::of(b"raw message"),
                };
            }
            ours
        })
        .await;
        edit_messages(&store, |message| {
            let ours = message.id == headers_only;
            if ours {
                message.parts[0].content = stored::Content::InRaw(0);
            }
            ours
        })
        .await;

        for id in [headers_only, lost] {
            let error = attach::save(&store, id, 0, dir.path()).await.unwrap_err();
            assert!(
                matches!(
                    error,
                    CoreError::Attachment(mail_core::attach::AttachError::Unreadable { .. })
                ),
                "{error:?}"
            );
            assert!(error.to_string().contains("could not be read"), "{error}");
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn a_part_that_is_no_longer_where_it_was_is_not_replaced_by_another() {
        let (_db, store) = store().await;
        let dir = tempfile::tempdir().unwrap();
        // The bytes held are another message's: a part of another name and size at that place.
        let sent = wire("application/pdf", "other.pdf");
        let id = kept_inside(&store, &sent, "doc.pdf").await;
        edit_messages(&store, |message| {
            if message.id == id {
                message.parts[0].size += 1;
            }
            message.id == id
        })
        .await;
        let error = attach::save(&store, id, 0, dir.path()).await.unwrap_err();
        assert!(
            matches!(
                error,
                CoreError::Attachment(mail_core::attach::AttachError::Unreadable { .. })
            ),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn an_encrypted_message_opens_its_stored_parts_as_it_always_did() {
        // The stored parts of an encrypted message are its ciphertext, by either route; the
        // decrypted ones are never stored (`opened_attachment`).
        let (_db, store) = store().await;
        let dir = tempfile::tempdir().unwrap();
        let armor = b"-----BEGIN PGP MESSAGE-----\r\n\r\nwcBMA0000000000000000\r\n-----END PGP MESSAGE-----";
        let mut sent = b"From: a@b.test\r\nSubject: s\r\nMIME-Version: 1.0\r\n\
            Content-Type: multipart/encrypted; protocol=\"application/pgp-encrypted\"; boundary=\"e\"\r\n\r\n\
            --e\r\nContent-Type: application/pgp-encrypted\r\n\r\nVersion: 1\r\n\
            --e\r\nContent-Type: application/octet-stream; name=\"encrypted.asc\"\r\n\
            Content-Disposition: inline; filename=\"encrypted.asc\"\r\n\r\n"
            .to_vec();
        sent.extend_from_slice(armor);
        sent.extend_from_slice(b"\r\n--e--\r\n");
        let parsed = mail_domain::mime::parse(&sent).unwrap();
        let part = parsed
            .attachments
            .first()
            .expect("the ciphertext is a part");

        let id = ingested(&store, &part.name, &part.bytes, &sent, Here::Whole).await;
        edit_messages(&store, |message| {
            if message.id == id {
                message.parts[0].content = stored::Content::InRaw(0);
            }
            message.id == id
        })
        .await;
        let path = attach::save(&store, id, 0, dir.path()).await.unwrap();
        assert_eq!(std::fs::read(path).unwrap(), part.bytes);
    }
}
