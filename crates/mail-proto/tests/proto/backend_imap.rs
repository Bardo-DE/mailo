//! `ImapBackend`: the product decisions, checked as bytes on the wire.
//!
//! What matters here is not that a command was sent but *which* — `BODY.PEEK` rather than
//! `BODY`, a label change rather than a delete, no `EXPUNGE` at all.

use crate::common;

use common::{Driven, password_backend, replay};
use mail_domain::testing::account;
use mail_domain::*;
use mail_proto::Credential;
use mail_proto::backend::{Ask, Authenticate, FetchSince, ImapBackend, Moved, Resync, Told};
use mail_proto::{ImapAuth, ImapCommand, ImapSession, IoReady, Progress, ProtoError};

fn caps(labels: ServerLabels, archive: ArchiveMeans) -> AccountCaps {
    AccountCaps {
        labels,
        threads: match labels {
            ServerLabels::Supported => ServerThreads::ProviderId,
            ServerLabels::LocalOnly | ServerLabels::Keywords => ServerThreads::Jwz,
        },
        archive,
        condstore: Condstore::Supported,
        move_ext: MoveExt::Supported,
        connections: ConnectionBudget { max: 5 },
        ..common::caps()
    }
}

fn backend(caps: AccountCaps) -> ImapBackend {
    ImapBackend::new(
        account(),
        caps,
        // The factory owns authentication, which is why it and not the backend decides that
        // this account uses XOAUTH2.
        Box::new(|auth: Authenticate, commands: Vec<ImapCommand>| {
            let mut all = Vec::new();
            if auth == Authenticate::First {
                all.push(ImapCommand::AuthenticateXoauth2);
            }
            all.extend(commands);
            ImapSession::new(
                ImapAuth {
                    username: "ada@example.test".to_owned(),
                    credential: Credential::oauth("ya29.token".to_owned()),
                    sasl: vec![SaslMech::XOauth2],
                },
                all,
            )
        }),
    )
}

fn inbox() -> MailboxRef {
    MailboxRef {
        account: account(),
        path: "INBOX".to_owned(),
    }
}

fn imap_ref(mailbox: &str, uid: u32) -> RemoteRef {
    RemoteRef::Imap {
        mailbox: mailbox.to_owned(),
        uidvalidity: 1,
        uid,
    }
}

/// An operation stopped before the server answered has no outcome: a listing would read as an
/// emptied mailbox, and a move as made.
#[test]
fn an_operation_interrupted_before_its_answer_is_not_done() {
    let ops = [
        Ask::FetchCaps {
            at: jiff::Timestamp::UNIX_EPOCH,
        },
        Ask::ListFolders,
        Ask::FetchEnvelopes {
            mailbox: inbox(),
            since: FetchSince::Beginning,
        },
        Ask::ListRemote {
            mailbox: inbox(),
            since: None,
        },
        Ask::SetMailbox {
            remotes: vec![imap_ref("INBOX", 42)],
            role: MailboxRole::Archive,
        },
    ];
    for op in ops {
        let archive = ArchiveMeans::MoveToFolder("Archive".to_owned());
        let mut backend = backend(caps(ServerLabels::LocalOnly, archive));
        backend.begin(op.clone());
        backend.feed(IoReady::Bytes(b"* OK ready\r\n".to_vec()));
        let left = backend.feed(IoReady::Interrupt);
        assert!(matches!(left, Progress::Need(_)), "{op:?}: {left:?}");
    }
}

/// Fetching headers must never mark the message read.
///
/// `BODY.PEEK[HEADER]` and not `BODY[HEADER]`: the peeking form is IMAP's equivalent of POP3's
/// TOP, and the non-peeking one sets \Seen as a side effect of populating a list view.
#[test]
fn fetching_headers_uses_body_peek() {
    let trace = concat!(
        "# SYNTHETIC. The assertion that matters is the C: line: BODY.PEEK, never BODY.\n",
        "S: * OK Gimap ready\n",
        "C: a001 AUTHENTICATE XOAUTH2 dXNlcj1hZGFAZXhhbXBsZS50ZXN0AWF1dGg9QmVhcmVyIHlhMjkudG9rZW4BAQ==\n",
        "S: a001 OK authenticated\n",
        "C: a002 EXAMINE \"INBOX\"\n",
        "S: * OK [UIDVALIDITY 1] UIDs valid.\n",
        "S: a002 OK [READ-ONLY] EXAMINE completed\n",
        "C: a003 UID FETCH 42 (UID FLAGS BODY.PEEK[HEADER])\n",
        "S: * 1 FETCH (UID 42 FLAGS (\\Seen))\n",
        "S: a003 OK Success\n",
        "DONE\n"
    );
    let mut driven = Driven::new(
        backend(caps(ServerLabels::Supported, ArchiveMeans::DropInbox)),
        Ask::FetchHeaders {
            remotes: vec![imap_ref("INBOX", 42)],
        },
    );
    let outcome = replay(&mut driven, trace).unwrap();
    // And the flags it asked for are kept.
    //
    // This trace has said `FLAGS (\Seen)` since the day it was written and the assertion was
    // `matches!(outcome, Fetched { .. })` — true whatever happened to them, and they were
    // dropped. Every message was therefore built unread, and only a later flag sweep could
    // correct it; on a CONDSTORE server that sweep asks `CHANGEDSINCE` and never revisits old
    // mail, so anything found by backfill stayed unread for ever. See `CONTRIBUTING.md`, "An
    // assertion that was already true proves nothing".
    match outcome {
        Told::Fetched { flags, .. } => assert_eq!(
            flags,
            vec![(
                imap_ref("INBOX", 42),
                mail_domain::ReadState::Read,
                mail_domain::Star::Unstarred
            )],
            "the server said \\Seen and the fetch discarded it"
        ),
        other => panic!("{other:?}"),
    }
}

/// Bodies are paired with messages by the UID in each response, not by position.
///
/// A server answers a `UID FETCH` in mailbox order, whatever order the set was written in, and
/// says nothing about a UID that has gone. Pairing the n-th reply with the n-th request gives
/// messages each other's bodies as soon as a set is asked for newest first.
#[test]
fn bodies_are_matched_by_uid_not_by_order() {
    let trace = concat!(
        "# SYNTHETIC. Asked newest first, answered in mailbox order; 5 has been expunged. UID 9's\n",
        "# response puts UID after the literal, and its body says `UID 3`, which must not count.\n",
        "S: * OK Gimap ready\n",
        "C: a001 AUTHENTICATE XOAUTH2 dXNlcj1hZGFAZXhhbXBsZS50ZXN0AWF1dGg9QmVhcmVyIHlhMjkudG9rZW4BAQ==\n",
        "S: a001 OK authenticated\n",
        "C: a002 EXAMINE \"INBOX\"\n",
        "S: * OK [UIDVALIDITY 1] UIDs valid.\n",
        "S: a002 OK [READ-ONLY] EXAMINE completed\n",
        "C: a003 UID FETCH 9,5,3 (UID BODY.PEEK[])\n",
        "S: * 1 FETCH (UID 3 BODY[] {18}\n",
        "S: Subject: three\n",
        "S: \n",
        "S: )\n",
        "S: * 2 FETCH (BODY[] {24}\n",
        "S: Subject: nine\n",
        "S: \n",
        "S: UID 3\n",
        "S:  UID 9)\n",
        "S: a003 OK Success\n",
        "DONE\n"
    );
    let mut driven = Driven::new(
        backend(caps(ServerLabels::Supported, ArchiveMeans::DropInbox)),
        Ask::FetchBody {
            remotes: vec![
                imap_ref("INBOX", 9),
                imap_ref("INBOX", 5),
                imap_ref("INBOX", 3),
            ],
        },
    );
    let Told::Fetched { items, .. } = replay(&mut driven, trace).unwrap() else {
        panic!("not a fetch");
    };
    let got: Vec<(u32, String)> = items
        .into_iter()
        .map(|(remote, raw)| {
            let RemoteRef::Imap { uid, .. } = remote else {
                panic!("{remote:?}")
            };
            let subject = String::from_utf8(raw)
                .unwrap()
                .lines()
                .next()
                .unwrap()
                .to_owned();
            (uid, subject)
        })
        .collect();
    assert_eq!(
        got,
        [
            (9, "Subject: nine".to_owned()),
            (3, "Subject: three".to_owned())
        ],
        "each UID has its own body, and the expunged one has none"
    );
}

/// Archiving on Gmail is a label change. Nothing is deleted, and no EXPUNGE is issued.
#[test]
fn archiving_on_gmail_removes_the_inbox_label() {
    let trace = concat!(
        "# SYNTHETIC. Gmail files by label: removing \\Inbox archives, and nothing is added.\n",
        "# \\All is no label of Gmail's: storing it made a user label named \\All.\n",
        "# There is deliberately no \\Deleted and no EXPUNGE anywhere in this transcript.\n",
        "S: * OK Gimap ready\n",
        "C: a001 AUTHENTICATE XOAUTH2 dXNlcj1hZGFAZXhhbXBsZS50ZXN0AWF1dGg9QmVhcmVyIHlhMjkudG9rZW4BAQ==\n",
        "S: a001 OK authenticated\n",
        "C: a002 SELECT \"INBOX\"\n",
        "S: * OK [UIDVALIDITY 1] UIDs valid.\n",
        "S: a002 OK [READ-WRITE] SELECT completed\n",
        "C: a003 UID STORE 42 -X-GM-LABELS (\\Inbox)\n",
        "S: a003 OK Success\n",
        "DONE\n"
    );
    let mut driven = Driven::new(
        backend(caps(ServerLabels::Supported, ArchiveMeans::DropInbox)),
        Ask::SetMailbox {
            remotes: vec![imap_ref("INBOX", 42)],
            role: MailboxRole::Archive,
        },
    );
    assert!(matches!(replay(&mut driven, trace).unwrap(), Told::Applied));
}

/// Filing into a folder on Gmail is the folder's label added and the inbox's taken away.
#[test]
fn filing_on_gmail_adds_the_folders_label_and_drops_the_inbox() {
    let trace = concat!(
        "# SYNTHETIC. Gmail's own \"Move to\": the label in, \\Inbox out, nothing deleted.\n",
        "S: * OK Gimap ready\n",
        "C: a001 AUTHENTICATE XOAUTH2 dXNlcj1hZGFAZXhhbXBsZS50ZXN0AWF1dGg9QmVhcmVyIHlhMjkudG9rZW4BAQ==\n",
        "S: a001 OK authenticated\n",
        "C: a002 SELECT \"INBOX\"\n",
        "S: a002 OK [READ-WRITE] SELECT completed\n",
        "C: a003 UID STORE 42 +X-GM-LABELS (\"Money/Bills\")\n",
        "S: a003 OK Success\n",
        "C: a004 UID STORE 42 -X-GM-LABELS (\\Inbox)\n",
        "S: a004 OK Success\n",
        "DONE\n"
    );
    let mut driven = Driven::new(
        backend(caps(ServerLabels::Supported, ArchiveMeans::DropInbox)),
        Ask::File {
            remotes: vec![imap_ref("INBOX", 42)],
            folder: "Money/Bills".to_owned(),
        },
    );
    assert!(matches!(replay(&mut driven, trace).unwrap(), Told::Applied));
}

/// Elsewhere it is a `MOVE` into the folder, its name in modified UTF-7.
#[test]
fn filing_elsewhere_moves_into_the_folder() {
    let trace = concat!(
        "# SYNTHETIC. RFC 6851 MOVE into a folder with a non-ASCII name.\n",
        "S: * OK ready\n",
        "C: a001 LOGIN \"ada@example.test\" \"hunter2\"\n",
        "S: a001 OK logged in\n",
        "C: a002 SELECT \"INBOX\"\n",
        "S: a002 OK [READ-WRITE] SELECT completed\n",
        "C: a003 UID MOVE 7,9 \"&UXZO1mWHTvY-\"\n",
        "S: a003 OK moved\n",
        "DONE\n"
    );
    let mut driven = Driven::new(
        password_backend(caps(
            ServerLabels::LocalOnly,
            ArchiveMeans::MoveToFolder("Archive".to_owned()),
        )),
        Ask::File {
            remotes: vec![imap_ref("INBOX", 7), imap_ref("INBOX", 9)],
            folder: "其他文件".to_owned(),
        },
    );
    // No `COPYUID`: moved, and where to is for a sync to find.
    assert_eq!(
        replay(&mut driven, trace).unwrap(),
        Told::Moved {
            moved: vec![
                Moved {
                    from: imap_ref("INBOX", 7),
                    to: None,
                },
                Moved {
                    from: imap_ref("INBOX", 9),
                    to: None,
                },
            ],
            into: "其他文件".to_owned()
        }
    );
}

/// A server with UIDPLUS says where each moved message landed, before the tagged `OK`
/// (RFC 6851 §4.3), and the answer pairs each UID with its new one in order.
#[test]
fn a_move_answered_with_copyuid_says_where_each_message_went() {
    let trace = concat!(
        "# SYNTHETIC. RFC 6851 MOVE with RFC 4315 COPYUID in an untagged OK, a range included.\n",
        "S: * OK ready\n",
        "C: a001 LOGIN \"ada@example.test\" \"hunter2\"\n",
        "S: a001 OK logged in\n",
        "C: a002 SELECT \"INBOX\"\n",
        "S: a002 OK [READ-WRITE] SELECT completed\n",
        "C: a003 UID MOVE 9,7,8 \"Archive\"\n",
        "S: * OK [COPYUID 432 7:9 1203,1201:1202] moved\n",
        "S: * 1 EXPUNGE\n",
        "S: * 1 EXPUNGE\n",
        "S: * 1 EXPUNGE\n",
        "S: a003 OK moved\n",
        "DONE\n"
    );
    let mut driven = Driven::new(
        password_backend(caps(
            ServerLabels::LocalOnly,
            ArchiveMeans::MoveToFolder("Archive".to_owned()),
        )),
        Ask::SetMailbox {
            remotes: vec![
                imap_ref("INBOX", 9),
                imap_ref("INBOX", 7),
                imap_ref("INBOX", 8),
            ],
            role: MailboxRole::Archive,
        },
    );
    let landed = |uid| {
        Some(RemoteRef::Imap {
            mailbox: "Archive".to_owned(),
            uidvalidity: 432,
            uid,
        })
    };
    assert_eq!(
        replay(&mut driven, trace).unwrap(),
        Told::Moved {
            moved: vec![
                Moved {
                    from: imap_ref("INBOX", 9),
                    to: landed(1202),
                },
                Moved {
                    from: imap_ref("INBOX", 7),
                    to: landed(1203),
                },
                Moved {
                    from: imap_ref("INBOX", 8),
                    to: landed(1201),
                },
            ],
            into: "Archive".to_owned()
        }
    );
}

/// Without MOVE, `UID COPY` carries `COPYUID` in its tagged `OK` (RFC 4315 §3). Without `UIDPLUS`
/// either, nothing is marked to be deleted.
#[test]
fn a_copy_answered_with_copyuid_in_its_completion_says_where_it_went() {
    let mut roles = caps(
        ServerLabels::LocalOnly,
        ArchiveMeans::MoveToFolder("Archive".to_owned()),
    );
    roles.move_ext = MoveExt::Absent;
    let trace = concat!(
        "# SYNTHETIC. RFC 4315 COPYUID on the tagged completion of UID COPY.\n",
        "S: * OK ready\n",
        "C: a001 LOGIN \"ada@example.test\" \"hunter2\"\n",
        "S: a001 OK logged in\n",
        "C: a002 CAPABILITY\n",
        "S: * CAPABILITY IMAP4rev1\n",
        "S: a002 OK done\n",
        "C: a003 SELECT \"INBOX\"\n",
        "S: * OK [UIDVALIDITY 1] ok\n",
        "S: a003 OK [READ-WRITE] SELECT completed\n",
        "C: a004 UID STORE 42 -FLAGS.SILENT (\\Deleted)\n",
        "S: a004 OK done\n",
        "C: a005 UID COPY 42 \"Archive\"\n",
        "S: a005 OK [COPYUID 9 42 5] copied\n",
        "DONE\n"
    );
    let mut driven = Driven::new(
        password_backend(roles),
        Ask::SetMailbox {
            remotes: vec![imap_ref("INBOX", 42)],
            role: MailboxRole::Archive,
        },
    );
    assert_eq!(
        replay(&mut driven, trace).unwrap(),
        Told::Moved {
            moved: vec![Moved {
                from: imap_ref("INBOX", 42),
                to: Some(RemoteRef::Imap {
                    mailbox: "Archive".to_owned(),
                    uidvalidity: 9,
                    uid: 5,
                }),
            }],
            into: "Archive".to_owned()
        }
    );
}

/// Without MOVE, as on iCloud, the original leaves the folder it was moved out of once it is copied.
#[test]
fn a_move_without_the_extension_copies_and_then_removes_the_original() {
    let mut roles = caps(
        ServerLabels::LocalOnly,
        ArchiveMeans::MoveToFolder("Archive".to_owned()),
    );
    roles.move_ext = MoveExt::Absent;
    let trace = concat!(
        "# SYNTHETIC. RFC 4315 COPYUID on the tagged completion of UID COPY.\n",
        "S: * OK ready\n",
        "C: a001 LOGIN \"ada@example.test\" \"hunter2\"\n",
        "S: a001 OK logged in\n",
        "C: a002 CAPABILITY\n",
        "S: * CAPABILITY IMAP4rev1 UIDPLUS\n",
        "S: a002 OK done\n",
        "C: a003 SELECT \"INBOX\"\n",
        "S: * OK [UIDVALIDITY 1] ok\n",
        "S: a003 OK [READ-WRITE] SELECT completed\n",
        "C: a004 UID STORE 42 -FLAGS.SILENT (\\Deleted)\n",
        "S: a004 OK done\n",
        "C: a005 UID COPY 42 \"Archive\"\n",
        "S: a005 OK [COPYUID 9 42 5] copied\n",
        "C: a006 UID STORE 42 +FLAGS.SILENT (\\Deleted)\n",
        "S: a006 OK done\n",
        "C: a007 UID EXPUNGE 42\n",
        "S: * 1 EXPUNGE\n",
        "S: a007 OK done\n",
        "DONE\n"
    );
    let mut driven = Driven::new(
        password_backend(roles),
        Ask::SetMailbox {
            remotes: vec![imap_ref("INBOX", 42)],
            role: MailboxRole::Archive,
        },
    );
    assert_eq!(
        replay(&mut driven, trace).unwrap(),
        Told::Moved {
            moved: vec![Moved {
                from: imap_ref("INBOX", 42),
                to: Some(RemoteRef::Imap {
                    mailbox: "Archive".to_owned(),
                    uidvalidity: 9,
                    uid: 5,
                }),
            }],
            into: "Archive".to_owned()
        }
    );
}

/// A copy the server refuses leaves the original as it was.
#[test]
fn a_move_whose_copy_is_refused_removes_nothing() {
    let mut roles = caps(
        ServerLabels::LocalOnly,
        ArchiveMeans::MoveToFolder("Archive".to_owned()),
    );
    roles.move_ext = MoveExt::Absent;
    let trace = concat!(
        "# SYNTHETIC. A UID COPY over quota (RFC 9208).\n",
        "S: * OK ready\n",
        "C: a001 LOGIN \"ada@example.test\" \"hunter2\"\n",
        "S: a001 OK logged in\n",
        "C: a002 CAPABILITY\n",
        "S: * CAPABILITY IMAP4rev1 UIDPLUS\n",
        "S: a002 OK done\n",
        "C: a003 SELECT \"INBOX\"\n",
        "S: * OK [UIDVALIDITY 1] ok\n",
        "S: a003 OK [READ-WRITE] SELECT completed\n",
        "C: a004 UID STORE 42 -FLAGS.SILENT (\\Deleted)\n",
        "S: a004 OK done\n",
        "C: a005 UID COPY 42 \"Archive\"\n",
        "S: a005 NO [OVERQUOTA] no room\n",
        "FAIL\n"
    );
    let mut driven = Driven::new(
        password_backend(roles),
        Ask::SetMailbox {
            remotes: vec![imap_ref("INBOX", 42)],
            role: MailboxRole::Archive,
        },
    );
    replay(&mut driven, trace).unwrap_err();
}

/// A folder renumbered since the UIDs were given is not touched: they name other messages now.
#[test]
fn a_move_out_of_a_renumbered_folder_sends_nothing() {
    let mut roles = caps(
        ServerLabels::LocalOnly,
        ArchiveMeans::MoveToFolder("Archive".to_owned()),
    );
    roles.move_ext = MoveExt::Absent;
    let trace = concat!(
        "# SYNTHETIC. INBOX was made again since.\n",
        "S: * OK ready\n",
        "C: a001 LOGIN \"ada@example.test\" \"hunter2\"\n",
        "S: a001 OK logged in\n",
        "C: a002 CAPABILITY\n",
        "S: * CAPABILITY IMAP4rev1 UIDPLUS\n",
        "S: a002 OK done\n",
        "C: a003 SELECT \"INBOX\"\n",
        "S: * OK [UIDVALIDITY 2] ok\n",
        "S: a003 OK [READ-WRITE] SELECT completed\n",
        "FAIL\n"
    );
    let mut driven = Driven::new(
        password_backend(roles),
        Ask::SetMailbox {
            remotes: vec![imap_ref("INBOX", 42)],
            role: MailboxRole::Archive,
        },
    );
    replay(&mut driven, trace).unwrap_err();
}

/// A `COPYUID` whose sets do not pair up is no answer: an address guessed wrong would send the
/// next operation to another message.
#[test]
fn a_copyuid_that_does_not_pair_up_says_nothing() {
    let trace = concat!(
        "# SYNTHETIC. Two source UIDs, one destination UID.\n",
        "S: * OK ready\n",
        "C: a001 LOGIN \"ada@example.test\" \"hunter2\"\n",
        "S: a001 OK logged in\n",
        "C: a002 SELECT \"INBOX\"\n",
        "S: a002 OK [READ-WRITE] SELECT completed\n",
        "C: a003 UID MOVE 7,9 \"Archive\"\n",
        "S: * OK [COPYUID 432 7,9 1203] moved\n",
        "S: a003 OK moved\n",
        "DONE\n"
    );
    let mut driven = Driven::new(
        password_backend(caps(
            ServerLabels::LocalOnly,
            ArchiveMeans::MoveToFolder("Archive".to_owned()),
        )),
        Ask::SetMailbox {
            remotes: vec![imap_ref("INBOX", 7), imap_ref("INBOX", 9)],
            role: MailboxRole::Archive,
        },
    );
    let Told::Moved { moved, .. } = replay(&mut driven, trace).unwrap() else {
        panic!("a move answers Moved");
    };
    assert!(moved.iter().all(|m| m.to.is_none()), "{moved:?}");
}

/// Back to the inbox on Gmail is `\Inbox` added, and nothing taken away after it.
#[test]
fn moving_back_to_the_inbox_on_gmail_only_adds_the_inbox_label() {
    let trace = concat!(
        "# SYNTHETIC. Restoring from All Mail: one STORE, no -X-GM-LABELS (\\Inbox) after it.\n",
        "S: * OK Gimap ready\n",
        "C: a001 AUTHENTICATE XOAUTH2 dXNlcj1hZGFAZXhhbXBsZS50ZXN0AWF1dGg9QmVhcmVyIHlhMjkudG9rZW4BAQ==\n",
        "S: a001 OK authenticated\n",
        "C: a002 SELECT \"[Gmail]/All Mail\"\n",
        "S: a002 OK [READ-WRITE] SELECT completed\n",
        "C: a003 UID STORE 42 +X-GM-LABELS (\\Inbox)\n",
        "S: a003 OK Success\n",
        "DONE\n"
    );
    let mut driven = Driven::new(
        backend(caps(ServerLabels::Supported, ArchiveMeans::DropInbox)),
        Ask::SetMailbox {
            remotes: vec![imap_ref("[Gmail]/All Mail", 42)],
            role: MailboxRole::Inbox,
        },
    );
    assert_eq!(replay(&mut driven, trace).unwrap(), Told::Applied);
}

/// Out of Gmail's Trash or Spam into Sent or the archive is a move to All Mail: archived is no
/// label, and `\\Sent` is Gmail's own to give. From anywhere else it is labels alone.
#[test]
fn back_to_sent_on_gmail_is_a_move_out_of_trash() {
    let mut roles = caps(ServerLabels::Supported, ArchiveMeans::DropInbox);
    roles.folders = FolderRoles(vec![
        ("[Gmail]/All Mail".to_owned(), MailboxRole::Archive),
        ("[Gmail]/Trash".to_owned(), MailboxRole::Trash),
        ("[Gmail]/Spam".to_owned(), MailboxRole::Spam),
    ]);
    let hello = concat!(
        "S: * OK Gimap ready\n",
        "C: a001 AUTHENTICATE XOAUTH2 dXNlcj1hZGFAZXhhbXBsZS50ZXN0AWF1dGg9QmVhcmVyIHlhMjkudG9rZW4BAQ==\n",
        "S: a001 OK authenticated\n",
    );
    for from in ["[Gmail]/Trash", "[Gmail]/Spam"] {
        for role in [MailboxRole::Sent, MailboxRole::Archive] {
            let walk = format!(
                "# SYNTHETIC.\n{hello}C: a002 SELECT \"{from}\"\n\
                 S: a002 OK [READ-WRITE] SELECT completed\n\
                 C: a003 UID MOVE 42 \"[Gmail]/All Mail\"\n\
                 S: * OK [COPYUID 1 42 99] Done\n\
                 S: a003 OK Success\n\
                 DONE\n"
            );
            let mut driven = Driven::new(
                backend(roles.clone()),
                Ask::SetMailbox {
                    remotes: vec![imap_ref(from, 42)],
                    role,
                },
            );
            let told = replay(&mut driven, &walk).unwrap();
            let Told::Moved { moved, into } = told else {
                panic!("{from} to {role:?}: {told:?}");
            };
            assert_eq!((into.as_str(), moved.len()), ("[Gmail]/All Mail", 1));
        }
    }
}

/// On a server with folders, each role goes to its own folder. Trash went to the archive
/// folder, because the archive folder was the only one this arm knew.
#[test]
fn trash_and_spam_go_to_their_own_folders_not_the_archive() {
    let mut roles = caps(
        ServerLabels::LocalOnly,
        ArchiveMeans::MoveToFolder("Archive".to_owned()),
    );
    roles.folders = FolderRoles(vec![
        ("Deleted Items".to_owned(), MailboxRole::Trash),
        ("Junk".to_owned(), MailboxRole::Spam),
        ("Archive".to_owned(), MailboxRole::Archive),
    ]);
    for (role, folder) in [
        (MailboxRole::Trash, "Deleted Items"),
        (MailboxRole::Spam, "Junk"),
        (MailboxRole::Archive, "Archive"),
        (MailboxRole::Inbox, "INBOX"),
    ] {
        // One rule both ways: where a role is sent is where a message held there is filed.
        assert_eq!(roles.folders.filed_as(folder), role, "{folder}");
        // Into Junk, the filter is told first (`junk_marks_travel_with_a_move_into_and_out_of_junk`).
        let (marks, tag) = match role {
            MailboxRole::Spam => (
                "C: a003 UID STORE 5 +FLAGS ($Junk)\n\
                 S: a003 OK stored\n\
                 C: a004 UID STORE 5 -FLAGS ($NotJunk)\n\
                 S: a004 OK stored\n",
                "a005",
            ),
            _ => ("", "a003"),
        };
        let trace = format!(
            "S: * OK ready\n\
             C: a001 LOGIN \"ada@example.test\" \"hunter2\"\n\
             S: a001 OK logged in\n\
             C: a002 SELECT \"Work\"\n\
             S: a002 OK [READ-WRITE] SELECT completed\n\
             {marks}\
             C: {tag} UID MOVE 5 \"{folder}\"\n\
             S: {tag} OK moved\n\
             DONE\n"
        );
        let mut driven = Driven::new(
            password_backend(roles.clone()),
            Ask::SetMailbox {
                remotes: vec![imap_ref("Work", 5)],
                role,
            },
        );
        assert!(
            matches!(replay(&mut driven, &trace).unwrap(), Told::Moved { .. }),
            "{role:?}"
        );
    }

    // A role the server named no folder for is refused, not filed into a guess.
    let mut driven = Driven::new(
        password_backend(caps(
            ServerLabels::LocalOnly,
            ArchiveMeans::MoveToFolder("Archive".to_owned()),
        )),
        Ask::SetMailbox {
            remotes: vec![imap_ref("INBOX", 5)],
            role: MailboxRole::Trash,
        },
    );
    let err = replay(&mut driven, "FAIL Unsupported\n").unwrap_err();
    assert!(matches!(err, ProtoError::Unsupported(_)), "{err}");
}

/// A move into the folder its messages are already in sends nothing, with `MOVE` or
/// without it.
///
/// The retry of a move split per mailbox, interrupted after its first part, finds that part's
/// messages already in the destination. RFC 6851 and RFC 9051 do not say what a `MOVE` whose
/// source is its destination does, so a server may refuse it or give the message a new UID;
/// the `COPY` that stands in where `MOVE` is absent would put a second copy beside it.
#[test]
fn a_move_into_the_folder_the_message_is_already_in_sends_nothing() {
    for move_ext in [MoveExt::Supported, MoveExt::Absent] {
        let mut roles = caps(
            ServerLabels::LocalOnly,
            ArchiveMeans::MoveToFolder("Archive".to_owned()),
        );
        roles.move_ext = move_ext;
        roles.folders = FolderRoles(vec![("Trash".to_owned(), MailboxRole::Trash)]);
        for op in [
            Ask::SetMailbox {
                remotes: vec![imap_ref("Archive", 5)],
                role: MailboxRole::Archive,
            },
            Ask::SetMailbox {
                remotes: vec![imap_ref("Trash", 5)],
                role: MailboxRole::Trash,
            },
            // `INBOX` is one mailbox in any case (RFC 9051 §5.1).
            Ask::SetMailbox {
                remotes: vec![imap_ref("inbox", 5)],
                role: MailboxRole::Inbox,
            },
            Ask::File {
                remotes: vec![imap_ref("Projects", 5)],
                folder: "Projects".to_owned(),
            },
        ] {
            let mut driven = Driven::new(password_backend(roles.clone()), op.clone());
            assert_eq!(
                replay(&mut driven, "DONE\n").unwrap(),
                Told::Applied,
                "{move_ext:?} {op:?}"
            );
        }
    }
}

#[test]
fn the_folder_a_move_files_into_is_the_one_it_is_sent_to() {
    let mut roles = caps(
        ServerLabels::LocalOnly,
        ArchiveMeans::MoveToFolder("Archive".to_owned()),
    );
    roles.folders = FolderRoles(vec![("Deleted Items".to_owned(), MailboxRole::Trash)]);
    let target = |op: ProtoOp| mail_proto::backend::imap::move_target(&roles, &op);
    let moved = |role| ProtoOp::SetMailbox {
        remotes: vec![imap_ref("INBOX", 5)],
        role,
    };
    assert_eq!(
        target(moved(MailboxRole::Archive)).as_deref(),
        Some("Archive")
    );
    assert_eq!(
        target(moved(MailboxRole::Trash)).as_deref(),
        Some("Deleted Items")
    );
    assert_eq!(target(moved(MailboxRole::Spam)), None, "no folder named");
    assert_eq!(
        target(ProtoOp::File {
            remotes: vec![imap_ref("INBOX", 5)],
            folder: "Projects".to_owned(),
        })
        .as_deref(),
        Some("Projects")
    );
    let flags = ProtoOp::SetFlags {
        remotes: vec![imap_ref("INBOX", 5)],
        read: Some(ReadState::Read),
        star: None,
    };
    assert_eq!(target(flags), None);
    // Gmail files by label, and moves nothing.
    let gmail = caps(ServerLabels::Supported, ArchiveMeans::DropInbox);
    assert_eq!(
        mail_proto::backend::imap::move_target(&gmail, &moved(MailboxRole::Trash)),
        None
    );
}

/// A receipt answered or declined is `$MDNSent` on the server (RFC 3503), so every other
/// client knows not to ask again.
#[test]
fn a_receipt_answered_sets_mdnsent() {
    let trace = concat!(
        "# SYNTHETIC. One STORE of the registered keyword, and nothing removed.\n",
        "S: * OK Gimap ready\n",
        "C: a001 AUTHENTICATE XOAUTH2 dXNlcj1hZGFAZXhhbXBsZS50ZXN0AWF1dGg9QmVhcmVyIHlhMjkudG9rZW4BAQ==\n",
        "S: a001 OK authenticated\n",
        "C: a002 SELECT \"INBOX\"\n",
        "S: * FLAGS (\\Answered \\Flagged \\Draft \\Deleted \\Seen $MDNSent)\n",
        "S: * OK [PERMANENTFLAGS (\\Answered \\Flagged \\Draft \\Deleted \\Seen $MDNSent \\*)] Flags permitted.\n",
        "S: * OK [UIDVALIDITY 1] UIDs valid.\n",
        "S: a002 OK [READ-WRITE] SELECT completed\n",
        "C: a003 UID STORE 42 +FLAGS ($MDNSent)\n",
        "S: a003 OK Success\n",
        "DONE\n"
    );
    let mut driven = Driven::new(
        backend(caps(ServerLabels::Supported, ArchiveMeans::DropInbox)),
        Ask::Keyword {
            remotes: vec![imap_ref("INBOX", 42)],
            keyword: Keyword::MdnSent,
            membership: mail_domain::Membership::In,
        },
    );
    assert!(matches!(replay(&mut driven, trace).unwrap(), Told::Applied));
}

/// A report withdrawn takes `$Phishing` off, and a server that refuses the keyword has still
/// done what was asked: the move is its own command.
#[test]
fn a_phishing_report_is_a_keyword_a_server_may_refuse() {
    let trace = concat!(
        "# SYNTHETIC. A STORE of $Phishing refused, as a server that keeps no such keyword does.\n",
        "S: * OK Gimap ready\n",
        "C: a001 AUTHENTICATE XOAUTH2 dXNlcj1hZGFAZXhhbXBsZS50ZXN0AWF1dGg9QmVhcmVyIHlhMjkudG9rZW4BAQ==\n",
        "S: a001 OK authenticated\n",
        "C: a002 SELECT \"INBOX\"\n",
        "S: * FLAGS (\\Answered \\Flagged \\Draft \\Deleted \\Seen)\n",
        "S: * OK [PERMANENTFLAGS (\\Answered \\Flagged \\Draft \\Deleted \\Seen)] Flags permitted.\n",
        "S: * OK [UIDVALIDITY 1] UIDs valid.\n",
        "S: a002 OK [READ-WRITE] SELECT completed\n",
        "C: a003 UID STORE 42 -FLAGS ($Phishing)\n",
        "S: a003 BAD Invalid flag\n",
        "DONE\n"
    );
    let mut driven = Driven::new(
        backend(caps(ServerLabels::Supported, ArchiveMeans::DropInbox)),
        Ask::Keyword {
            remotes: vec![imap_ref("INBOX", 42)],
            keyword: Keyword::Phishing,
            membership: mail_domain::Membership::Out,
        },
    );
    assert!(matches!(replay(&mut driven, trace).unwrap(), Told::Applied));
}

/// A reply mark's wire name: the system flag for a reply, the registered keyword for a forward,
/// and no forward's keyword at all on a server that keeps none.
#[test]
fn a_reply_mark_is_stored_as_its_flag() {
    let cases = [
        (
            Keyword::Answered,
            ServerLabels::Keywords,
            Some("\\Answered"),
        ),
        (
            Keyword::Answered,
            ServerLabels::LocalOnly,
            Some("\\Answered"),
        ),
        (
            Keyword::Forwarded,
            ServerLabels::Keywords,
            Some("$Forwarded"),
        ),
        (Keyword::Forwarded, ServerLabels::LocalOnly, None),
    ];
    for (keyword, labels, atom) in cases {
        let Some(atom) = atom else {
            let outcome = backend(caps(labels, ArchiveMeans::DropInbox)).begin(Ask::Keyword {
                remotes: vec![imap_ref("INBOX", 42)],
                keyword,
                membership: mail_domain::Membership::In,
            });
            assert!(
                matches!(outcome, Progress::Done(Told::Applied)),
                "{keyword:?} on {labels:?}: {outcome:?}"
            );
            continue;
        };
        let trace = [
            "# SYNTHETIC. One STORE of the flag, and nothing removed.",
            "S: * OK Gimap ready",
            "C: a001 AUTHENTICATE XOAUTH2 dXNlcj1hZGFAZXhhbXBsZS50ZXN0AWF1dGg9QmVhcmVyIHlhMjkudG9rZW4BAQ==",
            "S: a001 OK authenticated",
            "C: a002 SELECT \"INBOX\"",
            "S: a002 OK [READ-WRITE] SELECT completed",
            &format!("C: a003 UID STORE 42 +FLAGS ({atom})"),
            "S: a003 OK Success",
            "DONE",
            "",
        ]
        .join("\n");
        let mut driven = Driven::new(
            backend(caps(labels, ArchiveMeans::DropInbox)),
            Ask::Keyword {
                remotes: vec![imap_ref("INBOX", 42)],
                keyword,
                membership: mail_domain::Membership::In,
            },
        );
        assert!(
            matches!(replay(&mut driven, &trace).unwrap(), Told::Applied),
            "{keyword:?} on {labels:?}"
        );
    }
}

/// `\Answered` is said either way; `$Forwarded` missing says nothing where no keyword is kept.
#[test]
fn a_fetch_says_each_reply_mark_the_server_can_speak_to() {
    use Membership::{In, Out};
    use ReplyMark::{Forwarded, Replied};
    type Said = &'static [(ReplyMark, Membership)];
    let cases: [(ServerLabels, &str, Said); 4] = [
        (
            ServerLabels::Keywords,
            "\\Answered $Forwarded",
            &[(Replied, In), (Forwarded, In)],
        ),
        (
            ServerLabels::Keywords,
            "\\Seen",
            &[(Replied, Out), (Forwarded, Out)],
        ),
        (ServerLabels::LocalOnly, "\\Seen", &[(Replied, Out)]),
        (
            ServerLabels::LocalOnly,
            "$forwarded",
            &[(Replied, Out), (Forwarded, In)],
        ),
    ];
    for (labels, flags, want) in cases {
        let trace = [
            "# SYNTHETIC. A full flag fetch of one message.",
            "S: * OK Gimap ready",
            "C: a001 AUTHENTICATE XOAUTH2 dXNlcj1hZGFAZXhhbXBsZS50ZXN0AWF1dGg9QmVhcmVyIHlhMjkudG9rZW4BAQ==",
            "S: a001 OK authenticated",
            "C: a002 EXAMINE \"INBOX\"",
            "S: a002 OK [READ-ONLY] EXAMINE completed",
            "C: a003 UID FETCH 1:* (UID FLAGS)",
            &format!("S: * 1 FETCH (UID 42 FLAGS ({flags}))"),
            "S: a003 OK Success",
            "DONE",
            "",
        ]
        .join("\n");
        let mut driven = Driven::new(
            backend(caps(labels, ArchiveMeans::DropInbox)),
            Ask::FetchFlags {
                mailbox: MailboxRef {
                    account: account(),
                    path: "INBOX".to_owned(),
                },
                since_modseq: None,
            },
        );
        let Told::Ingested(ingest) = replay(&mut driven, &trace).unwrap() else {
            panic!("{flags} on {labels:?}: not a listing");
        };
        let said: Vec<_> = ingest
            .reply_marks
            .iter()
            .map(|(_, mark, said)| (*mark, *said))
            .collect();
        assert_eq!(said, want, "{flags} on {labels:?}");
    }
}

/// Expunging is refused outright, not gated on a capability.
#[test]
fn expunge_is_refused_because_the_setting_cannot_be_read() {
    let mut backend = backend(caps(ServerLabels::Supported, ArchiveMeans::DropInbox));
    let outcome = backend.begin(Ask::Expunge {
        remotes: vec![imap_ref("INBOX", 42)],
    });
    // Gmail may be configured to delete permanently and IMAP cannot report that, so there is
    // nothing to gate on — the command does not exist.
    assert!(matches!(outcome, Progress::Failed(_)), "{outcome:?}");
}

/// Without CONDSTORE, or without a trusted modseq, the sweep fetches every flag.
#[test]
fn a_flag_sweep_without_a_modseq_fetches_everything() {
    let trace = concat!(
        "# SYNTHETIC. No modseq means a full flag fetch: slow and correct, which is the right\n",
        "# way round to be wrong. Dovecot 2.0.18 froze HIGHESTMODSEQ while EXISTS climbed.\n",
        "S: * OK Gimap ready\n",
        "C: a001 AUTHENTICATE XOAUTH2 dXNlcj1hZGFAZXhhbXBsZS50ZXN0AWF1dGg9QmVhcmVyIHlhMjkudG9rZW4BAQ==\n",
        "S: a001 OK authenticated\n",
        "C: a002 EXAMINE \"INBOX\"\n",
        "S: a002 OK [READ-ONLY] EXAMINE completed\n",
        "C: a003 UID FETCH 1:* (UID FLAGS)\n",
        "S: * 1 FETCH (UID 42 FLAGS (\\Seen))\n",
        "S: a003 OK Success\n",
        "DONE\n"
    );
    let mut driven = Driven::new(
        backend(caps(ServerLabels::Supported, ArchiveMeans::DropInbox)),
        Ask::FetchFlags {
            mailbox: MailboxRef {
                account: account(),
                path: "INBOX".to_owned(),
            },
            since_modseq: None,
        },
    );
    assert!(matches!(
        replay(&mut driven, trace).unwrap(),
        Told::Ingested(_)
    ));
}

/// With CONDSTORE and a modseq, the sweep is one CHANGEDSINCE fetch.
#[test]
fn a_flag_sweep_with_a_modseq_uses_changedsince() {
    let trace = concat!(
        "S: * OK Gimap ready\n",
        "C: a001 AUTHENTICATE XOAUTH2 dXNlcj1hZGFAZXhhbXBsZS50ZXN0AWF1dGg9QmVhcmVyIHlhMjkudG9rZW4BAQ==\n",
        "S: a001 OK authenticated\n",
        "C: a002 EXAMINE \"INBOX\"\n",
        "S: a002 OK [READ-ONLY] EXAMINE completed\n",
        "C: a003 UID FETCH 1:* (UID FLAGS) (CHANGEDSINCE 3737642)\n",
        "S: a003 OK Success\n",
        "DONE\n"
    );
    let mut driven = Driven::new(
        backend(caps(ServerLabels::Supported, ArchiveMeans::DropInbox)),
        Ask::FetchFlags {
            mailbox: MailboxRef {
                account: account(),
                path: "INBOX".to_owned(),
            },
            since_modseq: Some(3_737_642),
        },
    );
    assert!(matches!(
        replay(&mut driven, trace).unwrap(),
        Told::Ingested(_)
    ));
}

/// A fetched body is the literal's bytes, and nothing else.
mod literal_bodies {
    use mail_proto::Untagged;

    fn untagged(raw: &[u8]) -> Untagged {
        Untagged {
            during: 0,
            text: String::from_utf8_lossy(raw).trim_end().to_owned(),
            raw: raw.to_vec(),
        }
    }

    /// `(name, the FETCH line before the literal, the literal's bytes)`. Each row is a bug the
    /// literal reader had.
    const CASES: &[(&str, &str, &[u8])] = &[
        (
            // Found by reading what the CLI printed: every message fetched over IMAP carried a
            // trailing `)`. The end-to-end tests asserted `contains`, so none of them saw it.
            // Equality also proves the FETCH header is not part of the message either.
            "the closing paren of the response is not part of the message",
            "* 2 FETCH (UID 102 BODY[]",
            b"Subject: s\r\n\r\nand a closing paren )\r\n",
        ),
        (
            // `Untagged::text` goes through `from_utf8_lossy`, which turns every 8-bit byte into
            // U+FFFD. A Latin-1 message fetched that way is silently mangled — the reader shows
            // replacement characters where the sender wrote accents, and the stored blob is
            // wrong for ever after.
            "a body that is not utf-8 survives intact",
            "* 1 FETCH (UID 1 BODY[]",
            b"Subject: caf\xe9\r\n\r\n\xe9\xfc\xff\x00\x41",
        ),
        (
            // `text` is trimmed, which is right for protocol vocabulary and wrong for mail: a
            // message legitimately ends with blank lines.
            "trailing whitespace in a message is not trimmed",
            "* 1 FETCH (UID 1 BODY[]",
            b"Subject: s\r\n\r\nbody\r\n\r\n   \r\n",
        ),
        (
            // A stylesheet, and something shaped like a literal marker. The marker is the first
            // `{n}` in the response; searching from the end found these instead and gave up.
            "a body with braces in it is still a body",
            "* 1 FETCH (UID 1 BODY[]",
            b"Subject: s\r\n\r\n<style>p {color: red}</style> {12}\r\nx\r\n",
        ),
    ];

    #[test]
    fn a_literal_is_exactly_the_body() {
        for (name, fetch, body) in CASES {
            let mut raw = format!("{fetch} {{{}}}\r\n", body.len()).into_bytes();
            raw.extend_from_slice(body);
            raw.extend_from_slice(b")\r\n");
            assert_eq!(untagged(&raw).literal(), Some(*body), "{name}");
        }
    }

    #[test]
    fn a_response_with_no_literal_offers_no_body() {
        // A FLAGS-only FETCH has nothing to hand up, and inventing something from its text is
        // how the response header became a message in the first place.
        assert!(
            untagged(b"* 1 FETCH (UID 1 FLAGS (\\Seen))\r\n")
                .literal()
                .is_none()
        );
        assert!(untagged(b"* SEARCH 1 2 3\r\n").literal().is_none());
        assert!(untagged(b"").literal().is_none());
        // A truncated literal — the count promises more than arrived — is not a body.
        assert!(
            untagged(b"* 1 FETCH (UID 1 BODY[] {99}\r\nshort")
                .literal()
                .is_none()
        );
    }
}

/// Gmail's labels, asked for and discarded for the life of the project.
///
/// The response bytes below are the shape `traces/imap/gmail_fetch.trace` records from a real
/// capture, which is why this can be checked at all without an account on a server that has
/// labels.
mod gmail_labels {
    use super::*;

    fn surveyed(fetch_lines: &str) -> Ingest {
        let trace = format!(
            concat!(
                "S: * OK Gimap ready\n",
                "C: a001 AUTHENTICATE XOAUTH2 dXNlcj1hZGFAZXhhbXBsZS50ZXN0AWF1dGg9QmVhcmVyIHlhMjkudG9rZW4BAQ==\n",
                "S: a001 OK authenticated\n",
                "C: a002 EXAMINE \"INBOX\"\n",
                "S: * OK [UIDVALIDITY 1] UIDs valid.\n",
                "S: * OK [UIDNEXT 43] Predicted next UID.\n",
                "S: a002 OK [READ-ONLY] EXAMINE completed\n",
                "C: a003 UID FETCH 1:* (UID FLAGS RFC822.SIZE X-GM-LABELS X-GM-THRID)\n",
                "{}",
                "S: a003 OK Success\n",
                "DONE\n"
            ),
            fetch_lines
        );
        let mut driven = Driven::new(
            backend(caps(ServerLabels::Supported, ArchiveMeans::DropInbox)),
            Ask::FetchEnvelopes {
                mailbox: inbox(),
                since: FetchSince::Beginning,
            },
        );
        match replay(&mut driven, &trace).unwrap() {
            Told::Ingested(ingest) => *ingest,
            other => panic!("{other:?}"),
        }
    }

    /// `(name, the FETCH lines, the labels the survey carries)`.
    #[test]
    fn x_gm_labels_become_user_labels() {
        type Row = (&'static str, &'static str, Vec<(RemoteRef, Vec<String>)>);
        let cases: Vec<Row> = vec![
            (
                // The capture's own shape: one message with a system label and a user label,
                // one with an empty list. The user label, and only messages that have one.
                "a survey carries what the server says each message is labelled",
                concat!(
                    "S: * 1 FETCH (UID 42 FLAGS (\\Seen) RFC822.SIZE 100 X-GM-LABELS (\\Inbox \"travel\"))\n",
                    "S: * 2 FETCH (UID 43 FLAGS () RFC822.SIZE 200 X-GM-LABELS ())\n",
                ),
                vec![(imap_ref("INBOX", 42), vec!["travel".to_owned()])],
            ),
            (
                // `\Inbox` is `mailbox`, `\Starred` is `star`, `\Unread` is `read`. Carried
                // through as labels they would appear on every row, and the user could not
                // remove them.
                "gmail's names for mailboxes and flags are not labels",
                "S: * 1 FETCH (UID 42 FLAGS (\\Seen) RFC822.SIZE 100 X-GM-LABELS (\\Inbox \\Sent \\Draft \\Spam \\Trash \\Important \\Starred \\Muted))\n",
                vec![],
            ),
            (
                "a quoted label may contain spaces, quotes and backslashes",
                "S: * 1 FETCH (UID 42 FLAGS () RFC822.SIZE 100 X-GM-LABELS (\"two words\" \"with \\\"quotes\\\"\" plain))\n",
                vec![(
                    imap_ref("INBOX", 42),
                    vec![
                        "two words".to_owned(),
                        "with \"quotes\"".to_owned(),
                        "plain".to_owned(),
                    ],
                )],
            ),
            (
                // Gmail sends modified UTF-7. A Chinese label arriving as `&Ux1Tgg-` and being
                // shown that way is wire bytes leaking into the window, as with mailbox names.
                "a non-ascii label is decoded rather than shown as wire bytes",
                "S: * 1 FETCH (UID 42 FLAGS () RFC822.SIZE 100 X-GM-LABELS (\"&Ux1Tgg-\"))\n",
                vec![(imap_ref("INBOX", 42), vec!["\u{531d}\u{5382}".to_owned()])],
            ),
        ];
        for (name, fetch_lines, want) in cases {
            assert_eq!(surveyed(fetch_lines).label_names, want, "{name}");
        }
    }

    /// Gmail's thread id rides in the same survey, and is read wherever the server gives one.
    #[test]
    fn x_gm_thrid_is_carried_for_threading() {
        let ingest = surveyed(concat!(
            "S: * 1 FETCH (UID 42 FLAGS (\\Seen) RFC822.SIZE 100 X-GM-LABELS () X-GM-THRID 1876965017123110734)\n",
            "S: * 2 FETCH (UID 43 FLAGS () RFC822.SIZE 200 X-GM-THRID 1876965017123110734 X-GM-LABELS ())\n",
            "S: * 3 FETCH (UID 44 FLAGS () RFC822.SIZE 200 X-GM-LABELS ())\n",
        ));
        assert_eq!(
            ingest.provider_threads,
            vec![
                (imap_ref("INBOX", 42), "1876965017123110734".to_owned()),
                (imap_ref("INBOX", 43), "1876965017123110734".to_owned()),
            ]
        );
    }
}

fn qresync_caps() -> AccountCaps {
    AccountCaps {
        condstore: Condstore::Qresync,
        ..caps(ServerLabels::LocalOnly, ArchiveMeans::LocalOnly)
    }
}

fn resync(uidvalidity: u32, modseq: u64) -> Ask {
    Ask::ListRemote {
        mailbox: inbox(),
        since: Some(Resync {
            uidvalidity,
            modseq,
        }),
    }
}

/// With QRESYNC, one `SELECT` says what was expunged, and nothing is listed.
///
/// The server half is RFC 7162 §3.2.5.2's own example, plus a range written backwards, which is
/// legal and means the same range.
#[test]
fn a_qresync_sweep_asks_the_server_what_vanished() {
    let trace = concat!(
        "S: * OK Dovecot ready\n",
        "C: a001 AUTHENTICATE XOAUTH2 dXNlcj1hZGFAZXhhbXBsZS50ZXN0AWF1dGg9QmVhcmVyIHlhMjkudG9rZW4BAQ==\n",
        "S: a001 OK authenticated\n",
        "C: a002 ENABLE QRESYNC\n",
        "S: * ENABLED QRESYNC\n",
        "S: a002 OK Enabled\n",
        "C: a003 EXAMINE \"INBOX\" (QRESYNC (67890007 20050715194045000))\n",
        "S: * 314 EXISTS\n",
        "S: * OK [UIDVALIDITY 67890007] UIDVALIDITY\n",
        "S: * OK [UIDNEXT 567] Predicted next UID\n",
        "S: * OK [HIGHESTMODSEQ 20050715194045319] Highest\n",
        "S: * VANISHED (EARLIER) 41,43:116,118,120:211,540:214\n",
        "S: * 49 FETCH (UID 117 FLAGS (\\Seen \\Answered) MODSEQ (20050715194045301))\n",
        "S: a003 OK [READ-ONLY] Examine completed\n",
        "DONE\n"
    );
    let mut driven = Driven::new(
        backend(qresync_caps()),
        resync(67_890_007, 20_050_715_194_045_000),
    );
    let Told::Resynced { ingest, vanished } = replay(&mut driven, trace).unwrap() else {
        panic!("a QRESYNC select is not a listing, and must not come back as one");
    };
    assert_eq!(
        vanished,
        [(41, 41), (43, 116), (118, 118), (120, 211), (214, 540)]
    );
    assert!(
        ingest.gone.is_empty(),
        "the caller fills this, from what it holds"
    );
    assert_eq!(
        ingest.cursor,
        Some(SyncCursor::Imap {
            uidvalidity: 67_890_007,
            uidnext: 567,
            modseq: Some(20_050_715_194_045_319),
        })
    );
    assert_eq!(
        ingest.flags,
        [(
            RemoteRef::Imap {
                mailbox: "INBOX".to_owned(),
                uidvalidity: 67_890_007,
                uid: 117,
            },
            ReadState::Read,
            Star::Unstarred,
        )]
    );
}

/// A renumbered mailbox: the server ignores QRESYNC, so nothing it says is about our UIDs.
#[test]
fn a_qresync_sweep_after_a_renumbering_reports_nothing() {
    let trace = concat!(
        "S: * OK Dovecot ready\n",
        "C: a001 AUTHENTICATE XOAUTH2 dXNlcj1hZGFAZXhhbXBsZS50ZXN0AWF1dGg9QmVhcmVyIHlhMjkudG9rZW4BAQ==\n",
        "S: a001 OK authenticated\n",
        "C: a002 ENABLE QRESYNC\n",
        "S: * ENABLED QRESYNC\n",
        "S: a002 OK Enabled\n",
        "C: a003 EXAMINE \"INBOX\" (QRESYNC (67890007 20050715194045000))\n",
        "S: * OK [UIDVALIDITY 99] UIDVALIDITY\n",
        "S: * OK [HIGHESTMODSEQ 5] Highest\n",
        "S: * VANISHED (EARLIER) 1:4294967295\n",
        "S: a003 OK [READ-ONLY] Examine completed\n",
        "DONE\n"
    );
    let mut driven = Driven::new(
        backend(qresync_caps()),
        resync(67_890_007, 20_050_715_194_045_000),
    );
    let Told::Resynced { ingest, vanished } = replay(&mut driven, trace).unwrap() else {
        panic!("expected a resync");
    };
    assert!(vanished.is_empty());
    assert_eq!(
        ingest.cursor, None,
        "the cursor stays on the mailbox we know"
    );
}

/// Gmail offers CONDSTORE without QRESYNC: a `since` changes nothing, and the sweep lists.
#[test]
fn without_qresync_the_sweep_still_lists_every_uid() {
    let trace = concat!(
        "S: * OK Gimap ready\n",
        "C: a001 AUTHENTICATE XOAUTH2 dXNlcj1hZGFAZXhhbXBsZS50ZXN0AWF1dGg9QmVhcmVyIHlhMjkudG9rZW4BAQ==\n",
        "S: a001 OK authenticated\n",
        "C: a002 EXAMINE \"INBOX\"\n",
        "S: * OK [UIDVALIDITY 1] UIDs valid\n",
        "S: a002 OK [READ-ONLY] EXAMINE completed\n",
        "C: a003 UID SEARCH ALL\n",
        "S: * SEARCH 7 9\n",
        "S: a003 OK Success\n",
        "DONE\n"
    );
    let mut driven = Driven::new(
        backend(caps(ServerLabels::Supported, ArchiveMeans::DropInbox)),
        resync(1, 3_737_642),
    );
    assert!(matches!(
        replay(&mut driven, trace).unwrap(),
        Told::Ingested(_)
    ));
}

/// New mail is waited for where the server says it can push, and asked for where it does not.
#[test]
fn a_server_that_offers_idle_is_waited_on() {
    for (advertised, waits) in [("IMAP4rev1 IDLE", true), ("IMAP4rev1", false)] {
        let trace = format!(
            "S: * OK [CAPABILITY {advertised}] ready\n\
             C: a001 LOGIN \"ada@example.test\" \"hunter2\"\n\
             S: a001 OK logged in\n\
             C: a002 CAPABILITY\n\
             S: * CAPABILITY {advertised}\n\
             S: a002 OK done\n\
             C: a003 CAPABILITY\n\
             S: * CAPABILITY {advertised}\n\
             S: a003 OK done\n\
             C: a004 SELECT \"INBOX\"\n\
             S: a004 OK [READ-WRITE] done\n\
             DONE\n"
        );
        let mut driven = Driven::new(
            password_backend(caps(ServerLabels::LocalOnly, ArchiveMeans::LocalOnly)),
            Ask::FetchCaps {
                at: jiff::Timestamp::UNIX_EPOCH,
            },
        );
        let Told::Caps(found) = replay(&mut driven, &trace).unwrap() else {
            panic!("expected caps");
        };
        assert_eq!(found.watch == WatchMode::Idle, waits, "{advertised}");
    }
}

/// Believed only together: QRESYNC without CONDSTORE is a misconfigured server.
#[test]
fn qresync_is_believed_only_alongside_condstore() {
    for (advertised, expected) in [
        ("IMAP4rev1 CONDSTORE QRESYNC", Condstore::Qresync),
        ("IMAP4rev1 CONDSTORE", Condstore::Supported),
        ("IMAP4rev1 QRESYNC", Condstore::Absent),
    ] {
        let trace = format!(
            "S: * OK ready\n\
             C: a001 AUTHENTICATE XOAUTH2 dXNlcj1hZGFAZXhhbXBsZS50ZXN0AWF1dGg9QmVhcmVyIHlhMjkudG9rZW4BAQ==\n\
             S: a001 OK authenticated\n\
             C: a002 CAPABILITY\n\
             S: * CAPABILITY {advertised}\n\
             S: a002 OK done\n\
             C: a003 CAPABILITY\n\
             S: * CAPABILITY {advertised}\n\
             S: a003 OK done\n\
             C: a004 SELECT \"INBOX\"\n\
             S: a004 OK [READ-WRITE] done\n\
             DONE\n"
        );
        let mut driven = Driven::new(
            backend(caps(ServerLabels::LocalOnly, ArchiveMeans::LocalOnly)),
            Ask::FetchCaps {
                at: jiff::Timestamp::UNIX_EPOCH,
            },
        );
        let Told::Caps(found) = replay(&mut driven, &trace).unwrap() else {
            panic!("expected caps");
        };
        assert_eq!(found.condstore, expected, "{advertised}");
    }
}

/// Large-message fetching: the structure first, then only the sections worth downloading.
mod parts {
    use super::*;

    const AUTH: &str = "C: a001 AUTHENTICATE XOAUTH2 dXNlcj1hZGFAZXhhbXBsZS50ZXN0AWF1dGg9QmVhcmVyIHlhMjkudG9rZW4BAQ==\n";

    /// A report with a plain and an HTML body, and a nine-megabyte PDF beside them.
    #[test]
    fn a_structure_becomes_a_tree_with_sections_and_sizes() {
        let trace = format!(
            "S: * OK ready\n\
             {AUTH}\
             S: a001 OK authenticated\n\
             C: a002 EXAMINE \"INBOX\"\n\
             S: a002 OK [READ-ONLY] done\n\
             C: a003 UID FETCH 7 (UID BODYSTRUCTURE)\n\
             S: * 1 FETCH (UID 7 BODYSTRUCTURE (((\"TEXT\" \"PLAIN\" (\"CHARSET\" \"utf-8\") NIL NIL \"7BIT\" 120 4 NIL NIL NIL)(\"TEXT\" \"HTML\" (\"CHARSET\" \"utf-8\") NIL NIL \"QUOTED-PRINTABLE\" 900 20 NIL NIL NIL) \"ALTERNATIVE\" (\"BOUNDARY\" \"alt-b\") NIL NIL)(\"APPLICATION\" \"PDF\" (\"NAME\" \"report.pdf\") NIL NIL \"BASE64\" 9437184 NIL (\"ATTACHMENT\" (\"FILENAME\" \"report.pdf\")) NIL) \"MIXED\" (\"BOUNDARY\" \"mix-b\") NIL NIL))\n\
             S: a003 OK done\n\
             DONE\n"
        );
        let mut driven = Driven::new(
            backend(caps(ServerLabels::LocalOnly, ArchiveMeans::LocalOnly)),
            Ask::FetchStructure {
                remotes: vec![imap_ref("INBOX", 7)],
            },
        );
        let Told::Structures(found) = replay(&mut driven, &trace).unwrap() else {
            panic!("expected structures");
        };
        let leaf = |section: &str, mime: &str, octets: u64, attachment: bool| PartTree::Leaf {
            section: section.parse().unwrap(),
            mime: mail_domain::media_type::parse(mime),
            octets,
            attachment,
        };
        assert_eq!(
            found,
            [(
                imap_ref("INBOX", 7),
                PartTree::Multipart {
                    section: mail_domain::Section::root(),
                    subtype: "mixed".to_owned(),
                    boundary: "mix-b".to_owned(),
                    parts: vec![
                        PartTree::Multipart {
                            section: "1".parse().unwrap(),
                            subtype: "alternative".to_owned(),
                            boundary: "alt-b".to_owned(),
                            parts: vec![
                                leaf("1.1", "text/plain", 120, false),
                                leaf("1.2", "text/html", 900, false),
                            ],
                        },
                        leaf("2", "application/pdf", 9_437_184, true),
                    ],
                }
            )]
        );
    }

    /// Several literals in one response, each paired with the section it answers.
    #[test]
    fn sections_come_back_by_name() {
        let trace = format!(
            "S: * OK ready\n\
             {AUTH}\
             S: a001 OK authenticated\n\
             C: a002 EXAMINE \"INBOX\"\n\
             S: a002 OK [READ-ONLY] done\n\
             C: a003 UID FETCH 7 (UID BODY.PEEK[HEADER] BODY.PEEK[2.MIME] BODY.PEEK[1.1])\n\
             S: * 1 FETCH (UID 7 BODY[HEADER] {{12}}\n\
             S: Subject: x\n\
             S:  BODY[2.MIME] {{7}}\n\
             S: X: yy\n\
             S:  BODY[1.1] NIL)\n\
             S: a003 OK done\n\
             DONE\n"
        );
        let mut driven = Driven::new(
            backend(caps(ServerLabels::LocalOnly, ArchiveMeans::LocalOnly)),
            Ask::FetchSections {
                remote: imap_ref("INBOX", 7),
                sections: vec![
                    "HEADER".parse().unwrap(),
                    "2.MIME".parse().unwrap(),
                    "1.1".parse().unwrap(),
                ],
            },
        );
        let Told::Sections { parts, .. } = replay(&mut driven, &trace).unwrap() else {
            panic!("expected sections");
        };
        assert_eq!(
            parts,
            [
                ("HEADER".to_owned(), b"Subject: x\r\n".to_vec()),
                ("2.MIME".to_owned(), b"X: yy\r\n".to_vec()),
                ("1.1".to_owned(), Vec::new()),
            ]
        );
    }

    /// A section name is checked before it reaches the command line, not escaped after.
    #[test]
    fn a_section_that_is_not_one_is_refused_before_anything_is_sent() {
        // Text that is no section at all cannot be made into one; these are sections that
        // exist but that this client never asks for.
        for bad in ["1] BODY[", "0", "1..2", "1.MIME.MIME", "2 FLAGS"] {
            assert!(bad.parse::<Section>().is_err(), "{bad:?}");
        }
        for bad in ["TEXT", "", "1.TEXT", "1.HEADER"] {
            let mut b = backend(caps(ServerLabels::LocalOnly, ArchiveMeans::LocalOnly));
            let progress = b.begin(Ask::FetchSections {
                remote: imap_ref("INBOX", 7),
                sections: vec![bad.parse().unwrap()],
            });
            assert!(
                matches!(progress, Progress::Failed(ProtoError::Malformed(_))),
                "{bad:?} was not refused: {progress:?}"
            );
        }
    }
}

fn flags_of(path: &str) -> Ask {
    Ask::FetchFlags {
        mailbox: MailboxRef {
            account: account(),
            path: path.to_owned(),
        },
        since_modseq: None,
    }
}

/// The inbox's flags, on a server that offers `UNSELECT` when `unselect`, saying so in its
/// sign-in's completion as Dovecot does; the tagged `OK` that ends it arrives with news of the
/// inbox after it, the last line cut short.
fn flags_of_the_inbox(unselect: bool) -> ImapBackend {
    let offered = if unselect { " UNSELECT" } else { "" };
    let ending = "a003 OK done\r\n* 1 FETCH (UID 2 FLAGS (\\Flagged))\r\n* 1 EXPUN";
    let trace = format!(
        "S: * OK ready\n\
         C: a001 LOGIN \"ada@example.test\" \"hunter2\"\n\
         S: a001 OK [CAPABILITY IMAP4rev1{offered}] logged in\n\
         C: a002 EXAMINE \"INBOX\"\n\
         S: * 1 EXISTS\n\
         S: * OK [UIDVALIDITY 1] valid\n\
         S: a002 OK [READ-ONLY] done\n\
         C: a003 UID FETCH 1:* (UID FLAGS)\n\
         S: * 1 FETCH (UID 1 FLAGS (\\Seen))\n\
         S64: {}\n\
         DONE\n",
        base64::Engine::encode(&base64::engine::general_purpose::STANDARD, ending)
    );
    let mut driven = Driven::new(password_backend(common::caps()), flags_of("INBOX"));
    replay(&mut driven, &trace).unwrap();
    driven.backend
}

/// An operation resumed on the connection an earlier one finished on leaves that one's mailbox
/// first. What the server says of it until `UNSELECT` completes (a `FETCH` read with the
/// earlier operation's last answer, an `EXPUNGE` cut in two across the reads, another `FETCH`
/// after) is the old mailbox's, and none of it is taken for the one selected next.
#[test]
fn a_resumed_operation_takes_no_news_of_the_mailbox_before_it() {
    let mut backend = flags_of_the_inbox(true);
    let op = flags_of("Archive");
    assert!(backend.resume(&op));
    let trace = "C: a004 UNSELECT\n\
                 S: GE\n\
                 S: * 2 FETCH (UID 9 FLAGS (\\Deleted))\n\
                 S: a004 OK unselected\n\
                 C: a005 EXAMINE \"Archive\"\n\
                 S: * 1 EXISTS\n\
                 S: * OK [UIDVALIDITY 1] valid\n\
                 S: a005 OK [READ-ONLY] done\n\
                 C: a006 UID FETCH 1:* (UID FLAGS)\n\
                 S: * 1 FETCH (UID 1 FLAGS ())\n\
                 S: a006 OK done\n\
                 DONE\n";
    let mut driven = Driven::new(backend, op);
    let outcome = replay(&mut driven, trace).unwrap();
    let Told::Ingested(ingest) = outcome else {
        panic!("{outcome:?}");
    };
    let flagged: Vec<RemoteRef> = ingest.flags.iter().map(|(at, ..)| at.clone()).collect();
    assert_eq!(flagged, vec![imap_ref("Archive", 1)]);
    // And the pass that ends says goodbye on it, tagged after its last command.
    assert_eq!(driven.backend.farewell(), Some(b"a007 LOGOUT\r\n".to_vec()));
    assert_eq!(driven.backend.farewell(), None);
}

/// A server with no `UNSELECT` cannot leave a mailbox without `CLOSE`, which expunges a selected
/// one, so the next operation has a connection of its own.
#[test]
fn without_unselect_a_connection_with_a_mailbox_selected_is_not_resumed() {
    let mut backend = flags_of_the_inbox(false);
    assert!(!backend.resume(&flags_of("Archive")));
}

/// A move into Junk sets `$Junk` and takes `$NotJunk` off before the move, so the keywords travel
/// with the message; one out of Junk does the reverse; any other move sends neither.
#[test]
fn junk_marks_travel_with_a_move_into_and_out_of_junk() {
    let mut roles = caps(
        ServerLabels::LocalOnly,
        ArchiveMeans::MoveToFolder("Archive".to_owned()),
    );
    roles.folders = FolderRoles(vec![
        ("Junk".to_owned(), MailboxRole::Spam),
        ("Archive".to_owned(), MailboxRole::Archive),
        ("Trash".to_owned(), MailboxRole::Trash),
    ]);
    let cases: &[(&str, &str, MailboxRole, &str, &str)] = &[
        (
            "not junk",
            "Junk",
            MailboxRole::Inbox,
            "INBOX",
            "$NotJunk/$Junk",
        ),
        ("junk", "INBOX", MailboxRole::Spam, "Junk", "$Junk/$NotJunk"),
        ("archived", "INBOX", MailboxRole::Archive, "Archive", ""),
        // Out of Junk but not to the inbox: no word on whether it was junk.
        (
            "archived out of junk",
            "Junk",
            MailboxRole::Archive,
            "Archive",
            "",
        ),
        (
            "trashed out of junk",
            "Junk",
            MailboxRole::Trash,
            "Trash",
            "",
        ),
    ];
    for (name, from, role, to, marks) in cases {
        let mut trace = format!(
            "S: * OK ready\n\
             C: a001 LOGIN \"ada@example.test\" \"hunter2\"\n\
             S: a001 OK logged in\n\
             C: a002 SELECT \"{from}\"\n\
             S: a002 OK [READ-WRITE] SELECT completed\n"
        );
        let mut tag = 3;
        if let Some((on, off)) = marks.split_once('/') {
            trace.push_str(&format!(
                "C: a00{tag} UID STORE 5 +FLAGS ({on})\nS: a00{tag} OK stored\n\
                 C: a00{} UID STORE 5 -FLAGS ({off})\nS: a00{} OK stored\n",
                tag + 1,
                tag + 1
            ));
            tag += 2;
        }
        trace.push_str(&format!(
            "C: a00{tag} UID MOVE 5 \"{to}\"\nS: a00{tag} OK moved\nDONE\n"
        ));
        let mut driven = Driven::new(
            password_backend(roles.clone()),
            Ask::SetMailbox {
                remotes: vec![imap_ref(from, 5)],
                role: *role,
            },
        );
        assert!(
            matches!(replay(&mut driven, &trace).unwrap(), Told::Moved { .. }),
            "{name}"
        );
    }
}

/// A server that refuses the junk keywords (Exchange answers `BAD` to `$Junk`) still has the
/// message moved: the STOREs only inform, and their refusal is passed over.
#[test]
fn a_refused_junk_mark_does_not_cancel_the_move() {
    let mut roles = caps(
        ServerLabels::LocalOnly,
        ArchiveMeans::MoveToFolder("Archive".to_owned()),
    );
    roles.folders = FolderRoles(vec![("Junk".to_owned(), MailboxRole::Spam)]);
    let trace = "S: * OK ready\n\
         C: a001 LOGIN \"ada@example.test\" \"hunter2\"\n\
         S: a001 OK logged in\n\
         C: a002 SELECT \"INBOX\"\n\
         S: a002 OK [READ-WRITE] SELECT completed\n\
         C: a003 UID STORE 5 +FLAGS ($Junk)\n\
         S: a003 BAD Command Argument Error. 11\n\
         C: a004 UID STORE 5 -FLAGS ($NotJunk)\n\
         S: a004 NO keywords are not kept here\n\
         C: a005 UID MOVE 5 \"Junk\"\n\
         S: a005 OK moved\n\
         DONE\n";
    let mut driven = Driven::new(
        password_backend(roles),
        Ask::SetMailbox {
            remotes: vec![imap_ref("INBOX", 5)],
            role: MailboxRole::Spam,
        },
    );
    assert!(matches!(
        replay(&mut driven, trace).unwrap(),
        Told::Moved { .. }
    ));
}
