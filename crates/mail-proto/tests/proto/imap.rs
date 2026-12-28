//! `ImapSession` against transcripts, several derived from a real Gmail capture.

use crate::common;

use common::replay;
use mail_domain::SaslMech;
use mail_proto::Credential;
use mail_proto::{Access, ImapAuth, ImapCommand, ImapSession, ProtoError, Refusal};

fn oauth() -> ImapAuth {
    ImapAuth {
        username: "ada@example.test".to_owned(),
        credential: Credential::oauth("ya29.token".to_owned()),
        sasl: vec![SaslMech::XOauth2],
    }
}

fn session(commands: Vec<ImapCommand>) -> ImapSession {
    ImapSession::new(oauth(), commands).expect("credentials are clean")
}

/// The same server answers CAPABILITY differently once authenticated, and the
/// later answer must win. Believing the first is how a CONDSTORE server looks like it has none.
#[test]
fn a_later_capability_list_replaces_an_earlier_one() {
    let out = replay(
        &mut session(vec![
            ImapCommand::Capability,
            ImapCommand::AuthenticateXoauth2,
            ImapCommand::Capability,
        ]),
        include_str!("../traces/imap/capability_grows_after_auth.trace"),
    )
    .unwrap();
    let caps = format!("{:?}", out.capabilities);
    assert!(
        caps.to_uppercase().contains("CONDSTORE"),
        "the post-auth list must win: {caps}"
    );
}

/// The reason imap-codec was rejected: Gmail's extension attributes must survive.
#[test]
fn gmail_fetch_attributes_reach_the_caller() {
    let out = replay(
        &mut session(vec![ImapCommand::UidFetch {
            set: "30048:30052".to_owned(),
            items: "(UID FLAGS X-GM-MSGID X-GM-THRID X-GM-LABELS)".to_owned(),
        }]),
        include_str!("../traces/imap/gmail_fetch.trace"),
    )
    .unwrap();
    let all = out
        .untagged
        .iter()
        .map(|u| u.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    for needed in ["1876965017123110734", "travel", "32460"] {
        assert!(all.contains(needed), "lost {needed} in:\n{all}");
    }
}

/// RFC 3501 7.4.1 permits an untagged EXPUNGE during a UID command. It must be accepted where
/// it lands, and no sequence number may reach the caller as an identity.
#[test]
fn an_unsolicited_expunge_mid_command_is_absorbed() {
    let out = replay(
        &mut session(vec![ImapCommand::UidFetch {
            set: "1:*".to_owned(),
            items: "(UID FLAGS)".to_owned(),
        }]),
        include_str!("../traces/imap/unsolicited_expunge.trace"),
    )
    .unwrap();
    let texts: Vec<&str> = out.untagged.iter().map(|u| u.text.as_str()).collect();
    assert!(
        texts.iter().any(|t| t.contains("EXPUNGE")),
        "the expunge must be recorded, not discarded: {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t.contains("UID 103")),
        "and the command must continue afterwards: {texts:?}"
    );
}

/// A socket often delivers `+ idling` and the untagged news in one read. The session has to
/// send DONE from that read: asking for more bytes parks it, and the server is waiting for DONE.
#[test]
fn idle_news_in_the_same_read_as_the_continuation_sends_done() {
    use mail_proto::machine::{IoNeed, IoReady, Machine, Progress};

    let mut session = session(vec![ImapCommand::Idle]);
    let Progress::Need(_) = session.start() else {
        panic!("IDLE starts by reading the greeting");
    };
    let Progress::Need(needs) = session.feed(IoReady::Bytes(b"* OK ready\r\n".to_vec())) else {
        panic!("the greeting should be followed by the IDLE command");
    };
    assert!(
        needs
            .iter()
            .any(|need| matches!(need, IoNeed::Write(bytes) if bytes.ends_with(b"IDLE\r\n"))),
        "IDLE was not sent: {needs:?}"
    );

    let progress = session.feed(IoReady::Bytes(b"+ idling\r\n* 3 EXISTS\r\n".to_vec()));
    let Progress::Need(needs) = progress else {
        panic!("news in the continuation's read did not end the idle: {progress:?}");
    };
    assert!(
        needs
            .iter()
            .any(|need| matches!(need, IoNeed::Write(bytes) if bytes == b"DONE\r\n")),
        "DONE was not sent: {needs:?}"
    );

    // The EXISTS line was consumed, so the tagged completion is the next response.
    let progress = session.feed(IoReady::Bytes(b"a001 OK idle done\r\n".to_vec()));
    assert!(
        matches!(progress, Progress::Done(_)),
        "the completion after DONE did not finish the idle: {progress:?}"
    );
}

/// The cancellation path the Progress design exists for.
#[test]
fn idle_is_interrupted_in_protocol_rather_than_dropped() {
    replay(
        &mut session(vec![ImapCommand::Idle]),
        include_str!("../traces/imap/idle_interrupted.trace"),
    )
    .unwrap();
}

/// Mail that landed between the last sync pass and this watch is in SELECT's `UIDNEXT`, and
/// the walk ends there: `IDLE` would only have announced what arrived after it began.
#[test]
fn a_watch_that_selects_past_what_was_synced_does_not_idle() {
    let watch = |uidnext| {
        session(vec![
            ImapCommand::Select {
                mailbox: "INBOX".to_owned(),
                access: Access::ReadOnly,
                qresync: None,
            },
            ImapCommand::IdleAfter { uidnext },
        ])
    };
    replay(
        &mut watch(5),
        include_str!("../traces/imap/idle_after_new_mail.trace"),
    )
    .unwrap();
    replay(
        &mut watch(5),
        include_str!("../traces/imap/idle_after_nothing_new.trace"),
    )
    .unwrap();
}

/// Mozilla 344205: a server advertising IDLE and answering NO wedged Thunderbird for years,
/// because it assumed the continuation and sent DONE anyway.
#[test]
fn idle_refused_does_not_send_done() {
    let err = replay(
        &mut session(vec![ImapCommand::Idle]),
        include_str!("../traces/imap/idle_refused.trace"),
    )
    .unwrap_err();
    assert!(
        matches!(
            err,
            ProtoError::Refused {
                kind: Refusal::Permanent,
                ..
            }
        ),
        "{err:?}"
    );
}

/// A rate limit must back off, not discard the user's work.
#[test]
fn a_limit_response_is_throttled_not_refused() {
    let err = replay(
        &mut session(vec![ImapCommand::UidFetch {
            set: "1:*".to_owned(),
            items: "(UID)".to_owned(),
        }]),
        include_str!("../traces/imap/rate_limited.trace"),
    )
    .unwrap_err();
    assert!(matches!(err, ProtoError::Throttled { .. }), "{err:?}");
}

/// Real sockets deliver a FETCH across many reads.
#[test]
fn a_fetch_split_one_byte_at_a_time_is_reassembled() {
    let out = replay(
        &mut session(vec![ImapCommand::UidFetch {
            set: "1".to_owned(),
            items: "(UID FLAGS)".to_owned(),
        }]),
        include_str!("../traces/imap/fetch_split.trace"),
    )
    .unwrap();
    assert!(out.untagged.iter().any(|u| u.text.contains("UID 101")));
}

// --- things that must be refused ------------------------------------------------------

/// A credential containing CR or LF would split a command. That is IMAP injection.
#[test]
fn a_credential_with_a_newline_is_refused_at_construction() {
    let auth = ImapAuth {
        username: "ada@example.test".to_owned(),
        credential: Credential::password("pass\r\na001 DELETE INBOX".to_owned()),
        sasl: vec![SaslMech::Plain],
    };
    assert!(ImapSession::new(auth, vec![ImapCommand::Login]).is_err());
}

/// What a command is built from is checked: a stored value or a free-text field must not be
/// able to end the command and start another.
#[test]
fn a_value_that_could_add_to_a_command_is_refused() {
    let fetch = |set: &str| ImapCommand::UidFetch {
        set: set.to_owned(),
        items: "(UID)".to_owned(),
    };
    let append = |flag: &str| ImapCommand::Append {
        mailbox: "Drafts".to_owned(),
        flags: vec![flag.to_owned()],
        date: None,
        raw: b"Subject: x\r\n\r\nbody\r\n".to_vec(),
    };
    let cases = [
        ("an empty UID set", fetch("")),
        (
            "a UID set with a command",
            fetch("1:* (UID)\r\na002 DELETE INBOX"),
        ),
        ("a UID set of letters", fetch("abc")),
        ("a UID set with a space", fetch("1 2")),
        (
            "a line break in free text",
            ImapCommand::Enable("CONDSTORE\r\na002 DELETE INBOX".to_owned()),
        ),
        ("a flag that closes its list", append("a) (b")),
        ("an empty flag", append("")),
        ("a lone backslash", append("\\")),
        ("a flag of two words", append("two words")),
        ("a quoted flag", append("\"q\"")),
    ];
    for (case, command) in cases {
        let ended = replay(
            &mut session(vec![command]),
            concat!("S: * OK Gimap ready\n", "FAIL Malformed\n"),
        );
        assert!(
            matches!(ended, common::Ended::Failed(_)),
            "{case} should have been refused"
        );
    }
}

/// The UIDVALIDITY a destructive walk checks is the one in SELECT's response code, never a
/// match somewhere in the text of another response, which a message's sender can write.
#[test]
fn a_uidvalidity_written_in_a_message_is_not_the_mailbox_s() {
    let walk = || {
        session(vec![
            ImapCommand::Select {
                mailbox: "INBOX".to_owned(),
                access: Access::ReadOnly,
                qresync: None,
            },
            ImapCommand::UidFetch {
                set: "1".to_owned(),
                items: "(BODY[HEADER.FIELDS (SUBJECT)])".to_owned(),
            },
            ImapCommand::RequireUidValidity(1),
        ])
    };
    let trace = concat!(
        "S: * OK ready\n",
        "C: a001 EXAMINE \"INBOX\"\n",
        "S: * OK [UIDVALIDITY 7] valid\n",
        "S: a001 OK [READ-ONLY] done\n",
        "C: a002 UID FETCH 1 (BODY[HEADER.FIELDS (SUBJECT)])\n",
        "S: * 1 FETCH (UID 1 BODY[HEADER.FIELDS (SUBJECT)] \"* OK [UIDVALIDITY 1]\")\n",
        "S: a002 OK done\n",
        "FAIL Refused\n",
    );
    let err = replay(&mut walk(), trace).unwrap_err();
    assert!(
        matches!(
            err,
            ProtoError::Refused {
                kind: Refusal::Permanent,
                ..
            }
        ),
        "{err:?}"
    );
}

/// A response that never ends is refused once it passes the limit, rather than kept growing
/// until the client is out of memory.
#[test]
fn a_response_past_the_limit_is_refused() {
    let mut endless = session(vec![ImapCommand::UidFetch {
        set: "1".to_owned(),
        items: "(BODY[])".to_owned(),
    }])
    .with_max_response(64);
    let filler = "x".repeat(80);
    let trace = format!(
        "S: * OK ready\nC: a001 UID FETCH 1 (BODY[])\nS: * 1 FETCH (UID 1 BODY[] {{999}}\nS: {filler}\nFAIL Malformed\n"
    );
    let err = replay(&mut endless, &trace).unwrap_err();
    assert!(err.to_string().contains("64 bytes"), "{err}");
}

/// Responses each well under the limit, but without end before the command completes, are
/// refused once together they pass the session's limit for one command.
#[test]
fn answers_to_one_command_past_the_limit_are_refused() {
    let mut endless = session(vec![ImapCommand::Noop, ImapCommand::Noop]).with_max_transcript(200);
    // The first command's answers count for it alone.
    let mut trace = "S: * OK ready\nC: a001 NOOP\n".to_owned();
    for _ in 0..8 {
        trace.push_str("S: * 1 EXISTS\n");
    }
    trace.push_str("S: a001 OK done\nC: a002 NOOP\n");
    // 22 bytes kept for each: the tenth passes 200.
    for _ in 0..10 {
        trace.push_str("S: * 1 EXISTS\n");
    }
    trace.push_str("FAIL Malformed\n");
    let err = replay(&mut endless, &trace).unwrap_err();
    assert!(err.to_string().contains("200 bytes"), "{err}");
}

/// XOAUTH2 with a password credential is a configuration error, not something to attempt.
#[test]
fn xoauth2_without_an_oauth_credential_is_unsupported() {
    let auth = ImapAuth {
        username: "ada@example.test".to_owned(),
        credential: Credential::password("hunter2".to_owned()),
        sasl: vec![SaslMech::XOauth2],
    };
    let mut s = ImapSession::new(auth, vec![ImapCommand::AuthenticateXoauth2]).unwrap();
    let outcome = replay(
        &mut s,
        concat!("S: * OK Gimap ready\n", "FAIL Unsupported\n"),
    );
    assert!(matches!(outcome, common::Ended::Failed(_)));
}

/// Nothing may print a token.
#[test]
fn debug_does_not_leak_the_bearer_token() {
    let s = session(vec![ImapCommand::Capability]);
    let rendered = format!("{s:?} {:?}", oauth());
    assert!(!rendered.contains("ya29.token"), "{rendered}");
    assert!(rendered.contains("redacted"));
}

/// What a response that does not parse tells the person reading the error.
mod unreadable_responses {
    use super::*;
    use mail_proto::machine::{IoReady, Machine, Progress};

    fn started(commands: Vec<ImapCommand>) -> ImapSession {
        let mut s = session(commands);
        let _ = s.start();
        let _ = s.feed(IoReady::Bytes(b"* OK ready\r\n".to_vec()));
        s
    }

    #[test]
    fn a_malformed_response_is_quoted_as_text_not_as_numbers() {
        // It used to print `nom`'s `Error { input: [42, 32, 49, ...] }` — five hundred decimal
        // integers where the answer is one line of IMAP. That is the only diagnostic the field
        // ever sees, and nobody can read it.
        let mut session = started(vec![ImapCommand::Capability]);
        let progress = session.feed(IoReady::Bytes(
            b"* 1 FETCH (BODYSTRUCTURE ((\"text\" \"plain\") (\"text\" \"html\") \"alternative\"))\r\n".to_vec(),
        ));

        let text = match progress {
            Progress::Failed(e) => format!("{e}"),
            other => panic!("that response should not parse: {other:?}"),
        };
        assert!(text.contains("BODYSTRUCTURE"), "{text}");
        assert!(text.contains("alternative"), "{text}");
        assert!(
            !text.contains("[42,") && !text.contains("input:"),
            "still printing nom's byte array: {text}"
        );
        // Line breaks are escaped rather than printed, so one error stays one line.
        assert!(!text.contains('\n'), "{text}");
    }

    #[test]
    fn a_whole_line_the_parser_cannot_finish_fails_rather_than_waits() {
        // The line has ended and announces no literal, so no byte the server sends can finish
        // it: the parser asking for more is a response it could not read.
        let mut session = started(vec![ImapCommand::Capability]);
        let progress = session.feed(IoReady::Bytes(b"* 1 FETCH (BODYSTRUCTURE xyz\r\n".to_vec()));
        assert!(matches!(progress, Progress::Failed(_)), "{progress:?}");
    }

    #[test]
    fn a_very_long_response_is_cut_rather_than_dumped() {
        let mut session = started(vec![ImapCommand::Capability]);
        let mut junk = b"* 1 FETCH (BODYSTRUCTURE ".to_vec();
        junk.extend(std::iter::repeat_n(b'x', 5000));
        junk.extend_from_slice(b"\r\n");
        let progress = session.feed(IoReady::Bytes(junk));

        let text = match progress {
            Progress::Failed(e) => format!("{e}"),
            other => panic!("{other:?}"),
        };
        assert!(text.len() < 600, "the error is {} characters", text.len());
        assert!(
            text.contains("bytes)"),
            "it says how much was left out: {text}"
        );
    }
}

/// A server may describe a message nested as deeply as it likes, and the parser recurses once a
/// level.
mod deeply_nested_responses {
    use super::*;
    use mail_proto::ImapTranscript;
    use mail_proto::machine::{IoReady, Machine, Progress};

    fn fetching() -> ImapSession {
        let mut s = session(vec![ImapCommand::UidFetch {
            set: "7:8".to_owned(),
            items: "(UID BODYSTRUCTURE)".to_owned(),
        }]);
        let _ = s.start();
        let _ = s.feed(IoReady::Bytes(b"* PREAUTH ready\r\n".to_vec()));
        s
    }

    fn finished(progress: Progress<ImapTranscript>) -> ImapTranscript {
        match progress {
            Progress::Done(transcript) => transcript,
            other => panic!("the session should have finished: {other:?}"),
        }
    }

    /// One response is passed over, in one read or in many, and the rest of the answer stands.
    #[test]
    fn one_nested_too_deeply_is_passed_over_and_the_others_are_kept() {
        let deep = format!("* 1 FETCH (UID 7 BODYSTRUCTURE {}", "(".repeat(100_000));
        let answer = format!(
            "* 3 FETCH (UID 9 FLAGS ())\r\n{deep}\r\n* 2 FETCH (UID 8 FLAGS ())\r\na001 OK done\r\n"
        );
        for chunk in [answer.len(), 4096] {
            let mut session = fetching();
            let mut progress = Progress::Need(Vec::new());
            for bytes in answer.as_bytes().chunks(chunk) {
                progress = session.feed(IoReady::Bytes(bytes.to_vec()));
            }
            let out = finished(progress);
            let texts: Vec<&str> = out.untagged.iter().map(|u| u.text.as_str()).collect();
            assert_eq!(
                texts,
                [
                    "* PREAUTH ready",
                    "* 3 FETCH (UID 9 FLAGS ())",
                    "* 2 FETCH (UID 8 FLAGS ())"
                ],
                "in reads of {chunk}"
            );
        }
    }

    /// The deepest response let through is one the parser reads on a thread's ordinary stack.
    #[test]
    fn the_deepest_allowed_is_parsed() {
        // 48 levels: the list, the message's structure and 46 multiparts around one part.
        let around = 46;
        let structure = format!(
            "{}(\"TEXT\" \"PLAIN\" NIL NIL NIL \"7BIT\" 1 1){}",
            "(".repeat(around),
            " \"MIXED\")".repeat(around)
        );
        let answer = format!("* 1 FETCH (UID 7 BODYSTRUCTURE {structure})\r\na001 OK done\r\n");
        let out = finished(fetching().feed(IoReady::Bytes(answer.into_bytes())));
        assert_eq!(out.untagged.len(), 2, "the greeting and the structure");
    }
}

/// How a `NO` to a login is classified, across servers that word it differently.
///
/// This decides whether the client keeps trying. `Retry::NeedsReauth` stops the poll loop and
/// asks the user to fix the credential; anything else is retried on a timer. A wrong password
/// retried every five minutes is 288 failed logins a day against the user's own mail server,
/// which is how an account gets locked out — so the classification has to hold for servers that
/// never learned Dovecot's vocabulary, not just for the two whose wording was to hand.
mod a_refused_login {
    use super::*;

    fn refusing_with(text: &str) -> ProtoError {
        let auth = ImapAuth {
            username: "ada@example.test".to_owned(),
            credential: Credential::password("wrong".to_owned()),
            sasl: vec![SaslMech::Plain],
        };
        let mut s = ImapSession::new(auth, vec![ImapCommand::Login]).unwrap();
        match replay(
            &mut s,
            &format!(
                "S: * OK ready\n\
                 C: a001 LOGIN \"ada@example.test\" \"wrong\"\n\
                 S: {text}\n\
                 FAIL\n"
            ),
        ) {
            common::Ended::Failed(e) => e,
            other => panic!("{text:?} should have failed the session: {other:?}"),
        }
    }

    #[test]
    fn every_servers_wording_means_the_credential_must_be_fixed() {
        // Left to right: Dovecot, Gmail, Exchange/Office 365, Courier and UW-imapd, Zimbra,
        // Cyrus. Only the first two say anything a substring search for "AUTHENTICATIONFAILED"
        // or "invalid credentials" would find.
        for text in [
            "a001 NO [AUTHENTICATIONFAILED] Authentication failed.",
            "a001 NO [AUTHENTICATIONFAILED] Invalid credentials (Failure)",
            "a001 NO LOGIN failed.",
            "a001 NO Login failed.",
            "a001 NO LOGIN failed",
            "a001 NO Login incorrect",
        ] {
            let err = refusing_with(text);
            assert!(
                matches!(err, ProtoError::AuthRejected(_)),
                "{text:?} was classified {err:?}, so the client would keep trying the same \
                 password on a timer"
            );
        }
    }

    #[test]
    fn a_server_that_cannot_sign_anyone_in_now_says_nothing_of_the_credential() {
        for text in [
            "a001 NO [UNAVAILABLE] User's backend is down",
            "a001 NO [INUSE] Mailbox in use",
        ] {
            let err = refusing_with(text);
            assert!(
                matches!(
                    err,
                    ProtoError::Refused {
                        kind: mail_proto::Refusal::Transient,
                        ..
                    }
                ),
                "{text:?}: {err:?}"
            );
        }
    }

    /// The other direction, which is what keeps the rule honest: a refusal that is not about the
    /// credential must not be reported as one, or every ordinary rejection sends the user off to
    /// re-run `account add` for nothing.
    #[test]
    fn a_refusal_that_is_not_about_the_credential_is_not_one() {
        let auth = ImapAuth {
            username: "ada@example.test".to_owned(),
            credential: Credential::password("right".to_owned()),
            sasl: vec![SaslMech::Plain],
        };
        let mut s = ImapSession::new(
            auth,
            vec![
                ImapCommand::Login,
                ImapCommand::Select {
                    mailbox: "Archive".to_owned(),
                    access: Access::ReadWrite,
                    qresync: None,
                },
            ],
        )
        .unwrap();
        let err = match replay(
            &mut s,
            concat!(
                "S: * OK ready\n",
                "C: a001 LOGIN \"ada@example.test\" \"right\"\n",
                "S: a001 OK LOGIN completed\n",
                "C: a002 SELECT \"Archive\"\n",
                "S: a002 NO Mailbox does not exist\n",
                "FAIL Refused\n",
            ),
        ) {
            common::Ended::Failed(e) => e,
            other => panic!("{other:?}"),
        };
        assert!(
            !matches!(err, ProtoError::AuthRejected(_)),
            "a missing mailbox was blamed on the password: {err:?}"
        );
    }
}

/// A session told to upgrade with STARTTLS does so before it signs in, asks for the capabilities
/// again under TLS, and writes no credential to a server that will not upgrade.
#[test]
fn starttls_comes_before_the_password_or_nothing_does() {
    let password = || ImapAuth {
        username: "ada@example.test".to_owned(),
        credential: Credential::password("hunter2".to_owned()),
        sasl: vec![SaslMech::Plain],
    };
    let cases: &[(&str, &str)] = &[
        (
            "upgraded, then signed in",
            "S: * OK [CAPABILITY IMAP4rev1 STARTTLS LOGINDISABLED] ready\n\
             C: a001 STARTTLS\n\
             S: a001 OK Begin TLS negotiation now\n\
             TLS\n\
             C: a002 CAPABILITY\n\
             S: * CAPABILITY IMAP4rev1 AUTH=PLAIN\n\
             S: a002 OK done\n\
             C: a003 LOGIN \"ada@example.test\" \"hunter2\"\n\
             S: a003 OK signed in\n\
             DONE\n",
        ),
        (
            "refused",
            "S: * OK ready\n\
             C: a001 STARTTLS\n\
             S: a001 BAD unknown command\n\
             FAIL Unsupported\n",
        ),
        (
            "greeted signed in already",
            "S: * PREAUTH ready\n\
             FAIL Unsupported\n",
        ),
        (
            "more said after the go-ahead",
            "S: * OK ready\n\
             C: a001 STARTTLS\n\
             S64: YTAwMSBPSyBnbw0KKiBPSyBpbmplY3RlZA0K\n\
             FAIL Malformed\n",
        ),
    ];
    for (case, trace) in cases {
        let mut s = ImapSession::new(password(), vec![ImapCommand::Login])
            .unwrap()
            .with_starttls("imap.example.test", 143);
        let ended = replay(&mut s, trace);
        assert_eq!(
            matches!(ended, common::Ended::Done(_)),
            *case == "upgraded, then signed in",
            "{case}"
        );
    }
}

/// The capabilities heard before TLS are forgotten: a man in the middle could have written them.
#[test]
fn the_capabilities_said_before_starttls_are_forgotten() {
    let mut s = session(vec![]).with_starttls("imap.example.test", 143);
    let out = replay(
        &mut s,
        "S: * OK [CAPABILITY IMAP4rev1 STARTTLS AUTH=XOAUTH2 IDLE] ready\n\
         C: a001 STARTTLS\n\
         S: a001 OK go ahead\n\
         TLS\n\
         C: a002 CAPABILITY\n\
         S: * CAPABILITY IMAP4rev1 AUTH=XOAUTH2\n\
         S: a002 OK done\n\
         DONE\n",
    )
    .unwrap();
    assert!(!mail_proto::has_capability(&out.capabilities, "IDLE"));
    assert!(!mail_proto::has_capability(&out.capabilities, "STARTTLS"));
}

/// A session resumed on a connection already open goes straight to its command: that connection
/// was upgraded when it was opened, and a second `STARTTLS` on it is refused.
#[test]
fn a_resumed_session_does_not_upgrade_again() {
    let mut s = session(vec![ImapCommand::Noop])
        .with_starttls("imap.example.test", 143)
        .resuming(mail_proto::Resume {
            tags: 3,
            ..mail_proto::Resume::default()
        });
    replay(&mut s, "C: a004 NOOP\nS: a004 OK done\nDONE\n").unwrap();
}

/// A server offering SASL PLAIN with an initial response is signed in to with it, and the
/// password, accents and all, goes base64-encoded; one that does not is sent `LOGIN`.
#[test]
fn a_password_goes_by_sasl_plain_where_the_server_offers_it() {
    let with = |password: &str| ImapAuth {
        username: "ada@example.test".to_owned(),
        credential: Credential::password(password.to_owned()),
        sasl: vec![SaslMech::Plain],
    };
    let cases: &[(&str, &str)] = &[
        (
            "héllo",
            "S: * OK [CAPABILITY IMAP4rev1 SASL-IR AUTH=PLAIN] ready\n\
             C: a001 AUTHENTICATE PLAIN AGFkYUBleGFtcGxlLnRlc3QAaMOpbGxv\n\
             S: a001 OK signed in\n\
             DONE\n",
        ),
        // IMAP4rev2 implies SASL-IR.
        (
            "hunter2",
            "S: * OK [CAPABILITY IMAP4rev2 AUTH=PLAIN] ready\n\
             C: a001 AUTHENTICATE PLAIN AGFkYUBleGFtcGxlLnRlc3QAaHVudGVyMg==\n\
             S: a001 OK signed in\n\
             DONE\n",
        ),
        (
            "hunter2",
            "S: * OK [CAPABILITY IMAP4rev1 AUTH=PLAIN] ready\n\
             C: a001 LOGIN \"ada@example.test\" \"hunter2\"\n\
             S: a001 OK signed in\n\
             DONE\n",
        ),
    ];
    for (password, trace) in cases {
        let mut s = ImapSession::new(with(password), vec![ImapCommand::Login]).unwrap();
        replay(&mut s, trace).unwrap();
    }
}

/// A `NO` to `AUTHENTICATE PLAIN` is a refused password, as one to `LOGIN` is, whatever words
/// the server gives it.
#[test]
fn a_refused_sasl_plain_is_a_refused_password() {
    let auth = ImapAuth {
        username: "ada@example.test".to_owned(),
        credential: Credential::password("hunter2".to_owned()),
        sasl: vec![SaslMech::Plain],
    };
    let mut s = ImapSession::new(auth, vec![ImapCommand::Login]).unwrap();
    match replay(
        &mut s,
        "S: * OK [CAPABILITY IMAP4rev1 SASL-IR AUTH=PLAIN] ready\n\
         C: a001 AUTHENTICATE PLAIN AGFkYUBleGFtcGxlLnRlc3QAaHVudGVyMg==\n\
         S: a001 NO Login failed\n\
         FAIL\n",
    ) {
        common::Ended::Failed(ProtoError::AuthRejected(_)) => {}
        other => panic!("should be a refused password: {other:?}"),
    }
}

/// The writes in a list of needs, as text.
fn written(needs: &[mail_proto::IoNeed]) -> Vec<String> {
    needs
        .iter()
        .filter_map(|need| match need {
            mail_proto::IoNeed::Write(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
            _ => None,
        })
        .collect()
}

/// Feed `bytes`, expecting the session to want more.
fn fed(session: &mut ImapSession, bytes: &str) -> Vec<mail_proto::IoNeed> {
    use mail_proto::machine::{IoReady, Machine, Progress};
    match session.feed(IoReady::Bytes(bytes.as_bytes().to_vec())) {
        Progress::Need(needs) => needs,
        other => panic!("{other:?}"),
    }
}

/// With `NOTIFY` (RFC 5465) a watch hears of other mailboxes on its own connection: they are
/// named once, after the inbox is selected, and a `STATUS` the server sends while idling ends
/// the idle like mail in the inbox does.
#[test]
fn notify_names_the_other_mailboxes_and_their_news_ends_the_idle() {
    let mut session = session(vec![
        ImapCommand::RequireCapability(vec!["NOTIFY".to_owned()]),
        ImapCommand::Select {
            mailbox: "INBOX".to_owned(),
            access: Access::ReadOnly,
            qresync: None,
        },
        ImapCommand::Notify {
            mailboxes: vec!["Lists".to_owned(), "Archiv/Ärzte".to_owned()],
        },
        ImapCommand::Idle,
    ]);
    use mail_proto::machine::{Machine, Progress};
    let Progress::Need(_) = session.start() else {
        panic!("the greeting is read first");
    };
    let needs = fed(
        &mut session,
        "* OK [CAPABILITY IMAP4rev1 IDLE NOTIFY] ready\r\n",
    );
    assert_eq!(written(&needs), ["a001 EXAMINE \"INBOX\"\r\n"]);
    let needs = fed(&mut session, "a001 OK [READ-ONLY] done\r\n");
    assert_eq!(
        written(&needs),
        [
            "a002 NOTIFY SET (selected (MessageNew MessageExpunge FlagChange)) \
             (mailboxes (\"Lists\" \"Archiv/&AMQ-rzte\") (MessageNew MessageExpunge))\r\n"
        ]
    );
    let needs = fed(&mut session, "a002 OK done\r\n");
    assert_eq!(written(&needs), ["a003 IDLE\r\n"]);
    let needs = fed(
        &mut session,
        "+ idling\r\n* STATUS \"Lists\" (UIDNEXT 9)\r\n",
    );
    assert_eq!(written(&needs), ["DONE\r\n"]);
}

/// One mailbox is named bare and several as a list (RFC 5465 `mailboxes`), which is the grammar.
#[test]
fn notify_names_one_mailbox_bare() {
    let mut session = session(vec![
        ImapCommand::Notify {
            mailboxes: vec!["Lists".to_owned()],
        },
        ImapCommand::Noop,
    ]);
    use mail_proto::machine::{Machine, Progress};
    let Progress::Need(_) = session.start() else {
        panic!("the greeting is read first");
    };
    let needs = fed(&mut session, "* OK ready\r\n");
    assert_eq!(
        written(&needs),
        [
            "a001 NOTIFY SET (selected (MessageNew MessageExpunge FlagChange)) \
          (mailboxes \"Lists\" (MessageNew MessageExpunge))\r\n"
        ]
    );
}

/// A server that refuses `COMPRESS` with NO goes on uncompressed instead of failing the session.
#[test]
fn a_refused_compress_is_skipped() {
    let mut session = session(vec![ImapCommand::Compress, ImapCommand::Noop]);
    use mail_proto::machine::{Machine, Progress};
    let Progress::Need(_) = session.start() else {
        panic!("the greeting is read first");
    };
    let needs = fed(
        &mut session,
        "* OK [CAPABILITY IMAP4rev1 COMPRESS=DEFLATE] ready\r\n",
    );
    assert_eq!(written(&needs), ["a001 COMPRESS DEFLATE\r\n"]);
    let needs = fed(&mut session, "a001 NO [COMPRESSIONACTIVE] already\r\n");
    assert_eq!(written(&needs), ["a002 NOOP\r\n"]);
}

/// A server without `NOTIFY` is refused before anything is sent, which is how a watch learns to
/// hear of the other mailboxes another way.
#[test]
fn notify_is_not_sent_to_a_server_without_it() {
    use mail_proto::machine::{IoReady, Machine, Progress};
    let mut session = session(vec![
        ImapCommand::RequireCapability(vec!["NOTIFY".to_owned()]),
        ImapCommand::Notify {
            mailboxes: vec!["Lists".to_owned()],
        },
    ]);
    let Progress::Need(_) = session.start() else {
        panic!("the greeting is read first");
    };
    let progress = session.feed(IoReady::Bytes(
        b"* OK [CAPABILITY IMAP4rev1 IDLE] ready\r\n".to_vec(),
    ));
    assert!(
        matches!(progress, Progress::Failed(ProtoError::Unsupported(_))),
        "{progress:?}"
    );
    let Progress::Failed(error) = progress else {
        unreachable!()
    };
    assert!(mail_proto::lacks_capability(&error, "NOTIFY"));
    // Some other thing missing is not a server without NOTIFY.
    assert!(!mail_proto::lacks_capability(
        &ProtoError::Unsupported("STARTTLS".to_owned()),
        "NOTIFY"
    ));
}

/// `COMPRESS DEFLATE` (RFC 4978) goes only to a server that offers it, and once it is accepted
/// the session asks for the connection to be compressed before it sends anything else.
#[test]
fn compress_is_asked_for_when_offered_and_the_connection_follows() {
    use mail_proto::machine::{IoNeed, Machine, Progress};

    let commands = || vec![ImapCommand::Compress, ImapCommand::Noop];
    let mut offered = session(commands());
    let Progress::Need(_) = offered.start() else {
        panic!("the greeting is read first");
    };
    let needs = fed(
        &mut offered,
        "* OK [CAPABILITY IMAP4rev1 COMPRESS=DEFLATE] ready\r\n",
    );
    assert_eq!(written(&needs), ["a001 COMPRESS DEFLATE\r\n"]);
    let needs = fed(&mut offered, "a001 OK DEFLATE active\r\n");
    assert_eq!(
        needs.first(),
        Some(&IoNeed::Deflate {
            leftover: Vec::new()
        }),
        "{needs:?}"
    );
    assert_eq!(written(&needs), ["a002 NOOP\r\n"]);

    let mut absent = session(commands());
    let Progress::Need(_) = absent.start() else {
        panic!("the greeting is read first");
    };
    let needs = fed(&mut absent, "* OK [CAPABILITY IMAP4rev1] ready\r\n");
    assert_eq!(written(&needs), ["a001 NOOP\r\n"]);
    assert!(
        !needs
            .iter()
            .any(|need| matches!(need, IoNeed::Deflate { .. }))
    );

    // Bytes read in the same chunk as the `OK` are the inflater's, and the session keeps none.
    let mut early = session(commands());
    let Progress::Need(_) = early.start() else {
        panic!("the greeting is read first");
    };
    fed(
        &mut early,
        "* OK [CAPABILITY IMAP4rev1 COMPRESS=DEFLATE] ready\r\n",
    );
    let needs = fed(&mut early, "a001 OK DEFLATE active\r\n\x01\x02\x03");
    assert_eq!(
        needs.first(),
        Some(&IoNeed::Deflate {
            leftover: vec![1, 2, 3]
        }),
        "{needs:?}"
    );
}

/// A session whose last command is `COMPRESS` still switches the connection: the next session on
/// it would otherwise write plain bytes to a server that now reads compressed ones.
#[test]
fn a_compress_that_ends_the_session_still_switches_the_connection() {
    use mail_proto::IoNeed;
    use mail_proto::machine::{IoReady, Machine, Progress};

    let mut session = session(vec![ImapCommand::Compress]);
    let Progress::Need(_) = session.start() else {
        panic!("the greeting is read first");
    };
    fed(
        &mut session,
        "* OK [CAPABILITY IMAP4rev1 COMPRESS=DEFLATE] ready\r\n",
    );
    let needs = fed(&mut session, "a001 OK DEFLATE active\r\n\x01\x02");
    assert_eq!(
        needs,
        [IoNeed::Deflate {
            leftover: vec![1, 2]
        }]
    );
    let Progress::Done(transcript) = session.feed(IoReady::Woke) else {
        panic!("the session ends once the connection is switched");
    };
    assert_eq!(transcript.completed.len(), 1);
}

/// The idle that `NOTIFY` set up is followed by `NOTIFY NONE`, so a connection the next operation
/// goes on with hears of nothing it will not read; a server that refuses it does not fail the
/// session.
#[test]
fn notify_is_taken_down_when_the_idle_is_over() {
    use mail_proto::machine::{IoReady, Machine, Progress};
    let mut session = session(vec![
        ImapCommand::Notify {
            mailboxes: vec!["Lists".to_owned()],
        },
        ImapCommand::Idle,
        ImapCommand::NotifyNone,
    ]);
    let Progress::Need(_) = session.start() else {
        panic!("the greeting is read first");
    };
    fed(&mut session, "* OK ready\r\n");
    let needs = fed(&mut session, "a001 OK done\r\n");
    assert_eq!(written(&needs), ["a002 IDLE\r\n"]);
    let needs = fed(
        &mut session,
        "+ idling\r\n* STATUS \"Lists\" (UIDNEXT 9)\r\n",
    );
    assert_eq!(written(&needs), ["DONE\r\n"]);
    let needs = fed(&mut session, "a002 OK idle ended\r\n");
    assert_eq!(written(&needs), ["a003 NOTIFY NONE\r\n"]);
    let progress = session.feed(IoReady::Bytes(b"a003 NO not now\r\n".to_vec()));
    assert!(matches!(progress, Progress::Done(_)), "{progress:?}");
}

/// An idle skipped because mail has already come still takes down what was set up for it.
#[test]
fn an_idle_skipped_for_news_still_takes_notify_down() {
    use mail_proto::machine::{Machine, Progress};
    let mut session = session(vec![
        ImapCommand::Select {
            mailbox: "INBOX".to_owned(),
            access: Access::ReadOnly,
            qresync: None,
        },
        ImapCommand::Notify {
            mailboxes: vec!["Lists".to_owned()],
        },
        ImapCommand::IdleAfter { uidnext: 5 },
        ImapCommand::NotifyNone,
    ]);
    let Progress::Need(_) = session.start() else {
        panic!("the greeting is read first");
    };
    fed(&mut session, "* OK ready\r\n");
    fed(
        &mut session,
        "* OK [UIDNEXT 9] next\r\na001 OK [READ-ONLY] done\r\n",
    );
    let needs = fed(&mut session, "a002 OK done\r\n");
    assert_eq!(written(&needs), ["a003 NOTIFY NONE\r\n"]);
}
