use super::*;
use crate::secrets::{Held, SecretText};
use mail_domain::{
    ArchiveMeans, AuthPlan, Condstore, ConnectionBudget, ExpungeMeans, FolderRoles, Incoming,
    LeaveOnServer, MailboxRole, MoveExt, Outgoing, ReadState, ServerLabels, ServerThreads,
    Username, WatchMode,
};
use mail_proto::Refusal;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

/// A POP3 server on loopback, and what it was sent.
#[derive(Default)]
struct Server {
    /// The UIDLs in the maildrop, numbered from one.
    maildrop: Vec<&'static str>,
    /// What `CAPA` lists. `None` for a server that has no such command.
    capa: Option<&'static str>,
    /// A command after which the server hangs up instead of answering.
    hangs_up_at: Option<&'static str>,
    heard: Vec<String>,
}

type Shared = Arc<Mutex<Server>>;

async fn serve(server: Server) -> (Shared, u16) {
    let server = Arc::new(Mutex::new(server));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let shared = server.clone();
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            let (read, mut write) = sock.into_split();
            let mut lines = BufReader::new(read).lines();
            write.write_all(b"+OK ready\r\n").await.unwrap();
            while let Ok(Some(line)) = lines.next_line().await {
                let Some(reply) = answer(&mut shared.lock().unwrap(), &line) else {
                    break;
                };
                if write.write_all(reply.as_bytes()).await.is_err() {
                    break;
                }
            }
        }
    });
    (server, port)
}

fn answer(server: &mut Server, line: &str) -> Option<String> {
    server.heard.push(line.to_owned());
    let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
    if server.hangs_up_at == Some(verb) {
        return None;
    }
    let number = rest.split(' ').next().and_then(|n| n.parse::<usize>().ok()); // a command that names no message
    let named = number.and_then(|n| server.maildrop.get(n.wrapping_sub(1)).copied());
    let rows = |of: &dyn Fn(&str) -> String| -> String {
        let rows = server.maildrop.iter().enumerate();
        rows.map(|(i, uidl)| format!("{} {}\r\n", i + 1, of(uidl)))
            .collect()
    };
    Some(match (verb, number, named) {
        ("CAPA", ..) => match server.capa {
            Some(capa) => format!("+OK\r\n{capa}.\r\n"),
            None => "-ERR unknown command\r\n".to_owned(),
        },
        ("STAT", ..) => format!("+OK {} 1\r\n", server.maildrop.len()),
        ("UIDL", None, _) => format!("+OK\r\n{}.\r\n", rows(&|uidl| uidl.to_owned())),
        ("LIST", ..) => format!("+OK\r\n{}.\r\n", rows(&|uidl| uidl.len().to_string())),
        ("UIDL", Some(n), Some(uidl)) => format!("+OK {n} {uidl}\r\n"),
        ("TOP" | "RETR", _, Some(uidl)) => format!("+OK\r\nSubject: {uidl}\r\n\r\n.\r\n"),
        ("UIDL" | "TOP" | "RETR", ..) => "-ERR no such message\r\n".to_owned(),
        _ => "+OK\r\n".to_owned(),
    })
}

fn pop3(port: u16, copies: ServerCopies, top: Supported) -> Pop3 {
    let endpoint = |port| Endpoint {
        host: "127.0.0.1".to_owned(),
        port,
        tls: Tls::Plaintext,
    };
    let plan = AccountPlan {
        address: "me@example.test".to_owned(),
        incoming: Incoming::Pop3 {
            endpoint: endpoint(port),
            leave: LeaveOnServer::Keep,
        },
        outgoing: Outgoing::Smtp(endpoint(1)),
        auth: AuthPlan::Password {
            username: Username::SameAsAddress,
            sasl: vec![],
        },
        identities: Vec::new(),
    };
    let caps = AccountCaps {
        labels: ServerLabels::LocalOnly,
        threads: ServerThreads::Jwz,
        watch: WatchMode::Poll {
            every: std::time::Duration::from_secs(300),
        },
        archive: ArchiveMeans::LocalOnly,
        folders: FolderRoles::default(),
        condstore: Condstore::Absent,
        move_ext: MoveExt::Absent,
        expunge: ExpungeMeans::Forbidden,
        top,
        pipelining: Supported::Absent,
        connections: ConnectionBudget { max: 1 },
        observed_at: Timestamp::UNIX_EPOCH,
    };
    let password = Credential::Password(SecretText::new("s3cr3t".to_owned()));
    let tokens = Arc::new(Held::new(password));
    Pop3::new(&plan, caps, copies, tokens, Clock::system()).unwrap()
}

fn at(uidl: &str) -> RemoteRef {
    RemoteRef::Pop {
        uidl: uidl.to_owned(),
    }
}

/// What was sent after signing in.
fn heard(server: &Shared) -> Vec<String> {
    let heard = std::mem::take(&mut server.lock().unwrap().heard);
    let sign_in = |line: &String| line.starts_with("USER") || line.starts_with("PASS");
    heard.into_iter().filter(|line| !sign_in(line)).collect()
}

fn three() -> Server {
    Server {
        maildrop: vec!["a", "bb", "ccc"],
        ..Server::default()
    }
}

/// `CAPA` says whether `TOP` is real, which decides whether a first sync marks a mailbox read.
/// A server without `CAPA` leaves what was believed.
#[tokio::test]
async fn what_the_server_supports_is_asked_and_never_invented() {
    let cases = [
        (Some("TOP\r\nPIPELINING\r\n"), Supported::Yes),
        (Some("UIDL\r\n"), Supported::Absent),
        (None, Supported::Absent),
    ];
    for (capa, top) in cases {
        let (_, port) = serve(Server { capa, ..three() }).await;
        let pop3 = pop3(port, ServerCopies::Kept, Supported::Absent);
        let listing = pop3
            .folders(None, &CancellationToken::new(), Timestamp::UNIX_EPOCH)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(listing.caps.top, top, "{capa:?}");
        assert!(listing.folders.is_none());
    }
}

#[tokio::test]
async fn a_page_is_the_whole_maildrop_newest_first_with_sizes() {
    let (_, port) = serve(three()).await;
    let pop3 = pop3(port, ServerCopies::Kept, Supported::Yes);
    let cancel = CancellationToken::new();
    let page = pop3.page("INBOX", Start::Beginning, &cancel).await.unwrap();
    let named: Vec<_> = page.named.into_iter().map(|n| (n.remote, n.size)).collect();
    let expected = [("ccc", 3), ("bb", 2), ("a", 1)].map(|(uidl, size)| (at(uidl), Some(size)));
    assert_eq!(named, expected);
    assert!(matches!(page.next, Next::End { holds: Some(3), .. }));
}

/// A listing cut off is a failure and never an empty maildrop, which would read as every message
/// deleted.
#[tokio::test]
async fn a_listing_that_did_not_come_is_not_an_empty_maildrop() {
    let hangs_up_at = Some("UIDL");
    let (_, port) = serve(Server {
        hangs_up_at,
        ..three()
    })
    .await;
    let pop3 = pop3(port, ServerCopies::Kept, Supported::Yes);
    let cancel = CancellationToken::new();
    assert!(pop3.page("INBOX", Start::Beginning, &cancel).await.is_err());
    let stopped = [
        Pop3Reply::Greeting(String::new()),
        Pop3Reply::Quit(String::new()),
    ];
    assert!(matches!(numbers(&stopped), Err(Error::Cancelled)));
}

/// Headers come by `TOP`, whole messages by `RETR`; one that is not in the maildrop is left out.
#[tokio::test]
async fn messages_are_fetched_by_the_number_they_have() {
    for (depth, verb) in [
        (Depth::Headers { or_whole: true }, "TOP 2 0"),
        (Depth::Whole, "RETR 2"),
    ] {
        let (server, port) = serve(three()).await;
        let pop3 = pop3(port, ServerCopies::Kept, Supported::Yes);
        let cancel = CancellationToken::new();
        let Got { got, end } = pop3.fetch(&[at("gone"), at("bb")], depth, &cancel).await;
        end.unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].remote, at("bb"));
        let (Bytes::Headers(raw) | Bytes::Whole(raw)) = &got[0].bytes else {
            panic!("nothing came");
        };
        assert!(raw.starts_with(b"Subject: bb"));
        assert_eq!(heard(&server).last().unwrap(), verb);
    }
}

/// Another client deleted mail since the maildrop was listed, so number 2 is another message: it
/// is not taken for the one that was asked for.
#[tokio::test]
async fn a_number_that_names_another_message_now_brings_nothing() {
    let (server, port) = serve(three()).await;
    let pop3 = pop3(port, ServerCopies::Kept, Supported::Yes);
    let cancel = CancellationToken::new();
    pop3.list(&cancel).await.unwrap();
    server.lock().unwrap().maildrop = vec!["a", "ccc"];
    let Got { got, end } = pop3
        .fetch(&[at("a"), at("bb")], Depth::Whole, &cancel)
        .await;
    end.unwrap();
    let came: Vec<_> = got.into_iter().map(|message| message.remote).collect();
    assert_eq!(came, [at("a")]);
}

#[tokio::test]
async fn without_top_headers_are_refused_rather_than_marking_mail_read() {
    let (server, port) = serve(three()).await;
    let pop3 = pop3(port, ServerCopies::Kept, Supported::Absent);
    let depth = Depth::Headers { or_whole: true };
    let cancel = CancellationToken::new();
    let Got { got, end } = pop3.fetch(&[at("a")], depth, &cancel).await;
    assert!(got.is_empty());
    assert!(matches!(end, Err(Error::Proto(ProtoError::Unsupported(_)))));
    assert!(heard(&server).is_empty());
}

/// Each number is checked against its UIDL before it is marked, and `QUIT` is what makes the server
/// remove what was marked. One not listed is not there to remove.
#[tokio::test]
async fn removing_checks_each_number_then_deletes_and_quits() {
    let (server, port) = serve(three()).await;
    let pop3 = pop3(port, ServerCopies::Removable, Supported::Yes);
    let cancel = CancellationToken::new();
    pop3.list(&cancel).await.unwrap();
    heard(&server);
    let remotes = vec![at("bb"), at("gone"), at("ccc")];
    let destroy = Action::Destroy { remotes };
    pop3.carry_out(destroy, &cancel).await.end.unwrap();
    assert_eq!(
        heard(&server),
        ["UIDL 2", "DELE 2", "UIDL 3", "DELE 3", "QUIT"]
    );
}

/// The session fails before anything is marked or `QUIT` is sent, and may be tried again once the
/// maildrop is listed afresh.
#[tokio::test]
async fn a_number_that_names_another_message_now_removes_nothing() {
    let (server, port) = serve(three()).await;
    let pop3 = pop3(port, ServerCopies::Removable, Supported::Yes);
    let cancel = CancellationToken::new();
    pop3.list(&cancel).await.unwrap();
    heard(&server);
    server.lock().unwrap().maildrop = vec!["a", "ccc"];
    let remotes = vec![at("bb")];
    let end = pop3
        .carry_out(Action::Destroy { remotes }, &cancel)
        .await
        .end;
    let Err(Error::Proto(ProtoError::Refused { kind, .. })) = end else {
        panic!("{end:?}");
    };
    assert_eq!(kind, Refusal::Transient);
    assert_eq!(heard(&server), ["UIDL 2"]);
}

/// What a maildrop has no words for is done here alone, and needs no connection.
#[tokio::test]
async fn a_change_with_nothing_to_tell_the_server_never_connects() {
    let (server, port) = serve(three()).await;
    let cancel = CancellationToken::new();
    let remotes = || vec![at("bb")];
    let kept = pop3(port, ServerCopies::Kept, Supported::Yes);
    for action in [
        Action::Flags {
            remotes: remotes(),
            read: Some(ReadState::Read),
            star: None,
        },
        Action::Role {
            remotes: remotes(),
            role: MailboxRole::Archive,
        },
        Action::Destroy { remotes: remotes() },
    ] {
        kept.carry_out(action, &cancel).await.end.unwrap();
    }
    let append = Action::Append {
        folder: "Sent".to_owned(),
        flags: Vec::new(),
        date: None,
        raw: Vec::new(),
    };
    assert!(kept.carry_out(append, &cancel).await.end.is_err());
    assert!(heard(&server).is_empty());
}

#[test]
fn plain_is_preferred_and_user_and_pass_is_the_fallback() {
    assert_eq!(sign_in(&[SaslMech::Plain]), [Pop3Command::AuthPlain]);
    assert_eq!(sign_in(&[]), [Pop3Command::User, Pop3Command::Pass]);
}
