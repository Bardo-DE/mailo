//! A draft's copy in the Drafts folder over IMAP, as bytes on the wire.
//!
//! The second place this client sets `\Deleted`, so the traces pin what it may send: an upload
//! marks nothing, a removal is `UID STORE +FLAGS.SILENT (\Deleted)` and `UID EXPUNGE` of exactly
//! the one copy's UID, or of those a search for the draft's `Message-ID` found, in a folder the
//! server lists as Drafts. Without `UIDPLUS` the copies are marked and left; a bare `EXPUNGE`
//! never appears.
//!
//! SYNTHETIC traces, written from RFC 3501 §6.4.4 (`HEADER`), §6.3.11 (`APPEND`) and RFC 4315
//! §2.1 (`UID EXPUNGE`).

use crate::common;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use common::{Driven, Ended, password_backend, replay};
use mail_domain::testing::account;
use mail_domain::*;
use mail_proto::backend::{Ask, Told};
use mail_proto::{Progress, ProtoError};

const RAW: &[u8] = b"Subject: hi\r\n\r\nbody\r\n";
const ID: &str = "0b5e7c1a-0000-4000-8000-00000000d1a7@example.test";

fn caps() -> AccountCaps {
    AccountCaps {
        folders: FolderRoles(vec![
            ("Drafts".to_owned(), MailboxRole::Drafts),
            ("Trash".to_owned(), MailboxRole::Trash),
        ]),
        ..common::caps()
    }
}

fn drafts(path: &str) -> MailboxRef {
    MailboxRef {
        account: account(),
        path: path.to_owned(),
    }
}

fn keep() -> Driven {
    Driven::new(
        password_backend(caps()),
        Ask::KeepDraft {
            mailbox: drafts("Drafts"),
            message_id: ID.to_owned(),
            raw: RAW.to_vec(),
        },
    )
}

fn drop_draft() -> Driven {
    Driven::new(
        password_backend(caps()),
        Ask::DropDraft {
            mailbox: drafts("Drafts"),
            message_id: ID.to_owned(),
        },
    )
}

/// Signed in, asked what the server offers (`capabilities`), Drafts selected, and `search`.
fn prelude_to(capabilities: &str, search: &str) -> String {
    format!(
        "S: * OK ready\n\
         C: a001 LOGIN \"ada@example.test\" \"hunter2\"\n\
         S: a001 OK logged in\n\
         C: a002 CAPABILITY\n\
         S: * CAPABILITY {capabilities}\n\
         S: a002 OK done\n\
         C: a003 SELECT \"Drafts\"\n\
         S: * 3 EXISTS\n\
         S: * OK [UIDVALIDITY 900] ok\n\
         S: a003 OK [READ-WRITE] done\n\
         C: a004 {search}\n"
    )
}

fn prelude(capabilities: &str) -> String {
    prelude_to(
        capabilities,
        &format!("UID SEARCH DRAFT HEADER Message-ID \"<{ID}>\""),
    )
}

/// The upload, as command `tag`: the line, the server's `+`, the literal, and `done`.
fn append(tag: &str, done: &str) -> String {
    let mut literal = RAW.to_vec();
    literal.extend_from_slice(b"\r\n");
    format!(
        "C: {tag} APPEND \"Drafts\" (\\Draft \\Seen) {{21}}\n\
         S: + Ready for literal data\n\
         C64: {}\n\
         S: * 4 EXISTS\n\
         S: {tag} OK {done}APPEND completed\n",
        STANDARD.encode(&literal)
    )
}

fn at(uid: u32) -> Told {
    Told::Appended {
        remote: Some(RemoteRef::Imap {
            mailbox: "Drafts".to_owned(),
            uidvalidity: 900,
            uid,
        }),
    }
}

#[test]
fn an_upload_takes_the_address_the_server_gives_and_marks_nothing() {
    let search = format!("UID SEARCH UNDELETED DRAFT HEADER Message-ID \"<{ID}>\"");
    let trace = format!(
        "{}\
         S: * SEARCH 4\n\
         S: a004 OK done\n\
         {}\
         C: a006 {search}\n\
         S: * SEARCH 4 9\n\
         S: a006 OK done\n\
         DONE\n",
        prelude_to("IMAP4rev1 UIDPLUS", &search),
        append("a005", "[APPENDUID 900 9] "),
    );
    assert_eq!(replay(&mut keep(), &trace).unwrap(), at(9));
}

#[test]
fn without_appenduid_the_one_new_copy_the_search_finds_is_the_upload() {
    // (found after the upload, what it says of where it landed)
    let cases = [
        ("4 9", at(9)),
        ("4", Told::Appended { remote: None }),
        ("4 9 10", Told::Appended { remote: None }),
    ];
    let search = format!("UID SEARCH UNDELETED DRAFT HEADER Message-ID \"<{ID}>\"");
    for (after, want) in cases {
        let trace = format!(
            "{}\
             S: * SEARCH 4\n\
             S: a004 OK done\n\
             {}\
             C: a006 {search}\n\
             S: * SEARCH {after}\n\
             S: a006 OK done\n\
             DONE\n",
            prelude_to("IMAP4rev1", &search),
            append("a005", ""),
        );
        assert_eq!(replay(&mut keep(), &trace).unwrap(), want, "{after}");
    }
}

fn remove() -> Driven {
    Driven::new(
        password_backend(caps()),
        Ask::RemoveDraft {
            remote: RemoteRef::Imap {
                mailbox: "Drafts".to_owned(),
                uidvalidity: 900,
                uid: 4,
            },
        },
    )
}

#[test]
fn removing_a_copy_marks_and_expunges_that_uid_alone() {
    let trace = format!(
        "{}\
         S: * SEARCH 4\n\
         S: a004 OK done\n\
         C: a005 UID STORE 4 +FLAGS.SILENT (\\Deleted)\n\
         S: a005 OK done\n\
         C: a006 UID EXPUNGE 4\n\
         S: * 3 EXPUNGE\n\
         S: a006 OK done\n\
         DONE\n",
        prelude_to("IMAP4rev1 UIDPLUS", "UID SEARCH UID 4 DRAFT"),
    );
    assert_eq!(replay(&mut remove(), &trace).unwrap(), Told::Applied);
}

#[test]
fn without_uidplus_a_removed_copy_is_marked_and_left_unexpunged() {
    let trace = format!(
        "# No UIDPLUS: only a bare EXPUNGE could remove it, and it would take every other\n\
         # \\Deleted message in Drafts with it.\n\
         {}\
         S: * SEARCH 4\n\
         S: a004 OK done\n\
         C: a005 UID STORE 4 +FLAGS.SILENT (\\Deleted)\n\
         S: a005 OK done\n\
         DONE\n",
        prelude_to("IMAP4rev1", "UID SEARCH UID 4 DRAFT"),
    );
    assert_eq!(replay(&mut remove(), &trace).unwrap(), Told::Applied);
}

const EXAMINED: &str = "S: * OK ready\n\
     C: a001 LOGIN \"ada@example.test\" \"hunter2\"\n\
     S: a001 OK logged in\n\
     C: a002 EXAMINE \"Drafts\"\n\
     S: * OK [UIDVALIDITY 900] ok\n\
     S: a002 OK [READ-ONLY] done\n";

fn copy_at(uid: u32) -> RemoteRef {
    RemoteRef::Imap {
        mailbox: "Drafts".to_owned(),
        uidvalidity: 900,
        uid,
    }
}

#[test]
fn a_listing_of_drafts_is_one_search_and_asks_for_no_header() {
    let trace = format!(
        "{EXAMINED}\
         C: a003 UID SEARCH UNDELETED DRAFT\n\
         S: * SEARCH 4 9\n\
         S: a003 OK done\n\
         DONE\n"
    );
    let mut list = Driven::new(
        password_backend(caps()),
        Ask::ListDrafts {
            mailbox: drafts("Drafts"),
        },
    );
    assert_eq!(
        replay(&mut list, &trace).unwrap(),
        Told::Drafts {
            uidvalidity: 900,
            listed: vec![copy_at(4), copy_at(9)],
        }
    );
}

#[test]
fn a_draft_asked_about_and_not_described_is_refused() {
    let trace = format!(
        "{EXAMINED}\
         C: a003 UID FETCH 4 (UID BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)])\n\
         S: a003 OK done\n\
         FAIL Malformed\n"
    );
    let mut describe = Driven::new(
        password_backend(caps()),
        Ask::DescribeDrafts {
            remotes: vec![copy_at(4)],
        },
    );
    assert!(matches!(
        replay(&mut describe, &trace),
        Ended::Failed(ProtoError::Malformed(_))
    ));
}

#[test]
fn dropping_a_draft_marks_and_expunges_every_copy_found_and_uploads_nothing() {
    let trace = format!(
        "# Sent, or discarded: every copy goes.\n\
         {}\
         S: * SEARCH 9\n\
         S: a004 OK done\n\
         C: a005 UID STORE 9 +FLAGS.SILENT (\\Deleted)\n\
         S: a005 OK done\n\
         C: a006 UID EXPUNGE 9\n\
         S: * 3 EXPUNGE\n\
         S: a006 OK done\n\
         DONE\n",
        prelude("IMAP4rev1 UIDPLUS"),
    );
    assert_eq!(replay(&mut drop_draft(), &trace).unwrap(), Told::Applied);
}

#[test]
fn dropping_a_draft_with_no_copy_there_sends_nothing_after_the_search() {
    let trace = format!(
        "{}\
         S: * SEARCH\n\
         S: a004 OK done\n\
         DONE\n",
        prelude("IMAP4rev1 UIDPLUS"),
    );
    assert_eq!(replay(&mut drop_draft(), &trace).unwrap(), Told::Applied);
}

#[test]
fn only_the_search_s_own_answer_names_what_is_marked() {
    let trace = format!(
        "# A SEARCH line during SELECT, which no server sends but a broken one might: not the\n\
         # search's answer, so nothing it names is touched.\n\
         S: * OK ready\n\
         C: a001 LOGIN \"ada@example.test\" \"hunter2\"\n\
         S: a001 OK logged in\n\
         C: a002 CAPABILITY\n\
         S: * CAPABILITY IMAP4rev1 UIDPLUS\n\
         S: a002 OK done\n\
         C: a003 SELECT \"Drafts\"\n\
         S: * SEARCH 1 2 3\n\
         S: * OK [UIDVALIDITY 900] ok\n\
         S: a003 OK [READ-WRITE] done\n\
         C: a004 UID SEARCH DRAFT HEADER Message-ID \"<{ID}>\"\n\
         S: * SEARCH\n\
         S: a004 OK done\n\
         DONE\n",
    );
    assert_eq!(replay(&mut drop_draft(), &trace).unwrap(), Told::Applied);
}

#[test]
fn outside_the_drafts_folder_nothing_is_sent() {
    // (folder, why it is not Drafts)
    const CASES: &[(&str, &str)] = &[
        ("INBOX", "the inbox"),
        ("Trash", "a role, but not Drafts"),
        ("Projects/2026", "a folder of the user's own"),
    ];
    for (folder, why) in CASES {
        for op in [
            Ask::KeepDraft {
                mailbox: drafts(folder),
                message_id: ID.to_owned(),
                raw: RAW.to_vec(),
            },
            Ask::DropDraft {
                mailbox: drafts(folder),
                message_id: ID.to_owned(),
            },
        ] {
            let mut backend = password_backend(caps());
            match backend.begin(op) {
                Progress::Failed(ProtoError::Unsupported(text)) => {
                    assert!(text.contains(folder), "{folder} ({why}): {text}")
                }
                other => panic!("{folder} ({why}): {other:?}"),
            }
        }
    }
}

#[test]
fn a_message_id_that_could_break_out_of_the_search_is_refused() {
    for id in [
        "",
        "no-at-sign",
        "a\"@example.test",
        "a@b@example.test",
        "a@example.test\r\nA1 DELETE INBOX",
        "a>@example.test",
    ] {
        let mut backend = password_backend(caps());
        let outcome = backend.begin(Ask::DropDraft {
            mailbox: drafts("Drafts"),
            message_id: id.to_owned(),
        });
        assert!(
            matches!(outcome, Progress::Failed(ProtoError::Malformed(_))),
            "{id:?}: {outcome:?}"
        );
    }
}
