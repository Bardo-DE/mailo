//! An IMAP server small enough to read, standing in for a real one on a loopback port.
//!
//! It holds one mailbox, the inbox, and speaks what the client uses to read it and no more:
//! signing in, `LIST`, selecting, `UID FETCH` and `IDLE`. What it says of the messages it is
//! asked for is the test's ([`Inbox::answer`]); what it lists, and its flags, are its own.

use mail_domain::*;
use mail_proto::backend::{Authenticate, ImapBackend};
use mail_proto::{Credential, ImapAuth, ImapCommand, ImapSession};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

/// The inbox's `UIDVALIDITY`.
const UIDVALIDITY: u32 = 1;

/// What a fetch asks of each message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Want {
    Header,
    Whole,
    Structure,
    /// Named sections, as asked: `HEADER`, `1.MIME`, `2`.
    Sections(Vec<String>),
}

/// The value of each data item asked for, in the order asked: a literal, or a `BODYSTRUCTURE`.
pub type Said = Vec<String>;

/// What one message holds of what is wanted, or `None` for a server that fails to say.
pub type Answer = Arc<dyn Fn(&[u32], &Want) -> Option<Vec<Said>> + Send + Sync>;

/// The inbox the server holds.
#[derive(Clone)]
pub struct Inbox {
    /// Each message's UID and size, in the order it arrived.
    pub held: Vec<(u32, u64)>,
    /// What it says, message by message, of the UIDs asked for.
    pub answer: Answer,
}

/// Every line the server was sent, without its tag and without what `LOGIN` carries.
pub type Heard = Arc<Mutex<Vec<String>>>;

/// Serve `inbox` until the runtime ends.
pub async fn serve(inbox: Inbox) -> (u16, Heard) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let heard = Heard::default();
    let hearing = heard.clone();
    tokio::spawn(async move {
        while let Ok((sock, _)) = listener.accept().await {
            tokio::spawn(session(sock, inbox.clone(), hearing.clone()));
        }
    });
    (port, heard)
}

/// One connection, until either side hangs up.
async fn session(sock: TcpStream, inbox: Inbox, heard: Heard) {
    let (read, mut write) = sock.into_split();
    let mut lines = BufReader::new(read).lines();
    let mut idling = None;
    let mut reply = "* OK [CAPABILITY IMAP4rev1 IDLE] ready\r\n".to_owned();
    loop {
        if write.write_all(reply.as_bytes()).await.is_err() {
            return;
        }
        let Ok(Some(line)) = lines.next_line().await else {
            return;
        };
        // `DONE` has no tag of its own: it ends the `IDLE`, whose tag is answered.
        if line == "DONE" {
            heard.lock().unwrap().push(line);
            let tag = idling.take().expect("DONE ends an IDLE");
            reply = format!("{tag} OK done\r\n");
            continue;
        }
        let (tag, command) = line.split_once(' ').expect("a command has a tag");
        let said = match command.split_once(' ') {
            Some(("LOGIN", _)) => "LOGIN",
            _ => command,
        };
        heard.lock().unwrap().push(said.to_owned());
        reply = match said {
            "IDLE" => {
                idling = Some(tag.to_owned());
                "+ idling\r\n".to_owned()
            }
            _ => match untagged(said, &inbox) {
                Some(lines) => format!("{lines}{tag} OK done\r\n"),
                None => format!("{tag} NO the server failed\r\n"),
            },
        };
    }
}

/// What the server says of `command` before it says the command is done, or `None` if it failed.
fn untagged(command: &str, inbox: &Inbox) -> Option<String> {
    let mut words = command.splitn(4, ' ');
    let said = match (words.next()?, words.next()) {
        ("LOGIN" | "LOGOUT" | "UNSELECT", _) => String::new(),
        ("CAPABILITY", _) => "* CAPABILITY IMAP4rev1 IDLE UNSELECT\r\n".to_owned(),
        (list @ ("LIST" | "LSUB"), _) => {
            format!("* {list} (\\HasNoChildren) \"/\" \"INBOX\"\r\n")
        }
        ("SELECT" | "EXAMINE", _) => format!(
            "* {} EXISTS\r\n* OK [UIDVALIDITY {UIDVALIDITY}] ok\r\n* OK [UIDNEXT {}] ok\r\n",
            inbox.held.len(),
            inbox.held.last().map_or(1, |(uid, _)| uid + 1),
        ),
        ("UID", Some("FETCH")) => {
            return fetch(words.next()?, words.next()?, inbox);
        }
        other => panic!("not a command this server has: {other:?} in {command:?}"),
    };
    Some(said)
}

/// Answer `UID FETCH set (UID …items)`.
fn fetch(set: &str, items: &str, inbox: &Inbox) -> Option<String> {
    let uids = uids(set, inbox);
    let items: Vec<&str> = items
        .trim_matches(['(', ')'])
        .split(' ')
        .filter(|item| *item != "UID")
        .collect();
    let peeked: Vec<String> = items
        .iter()
        .filter_map(|item| item.strip_prefix("BODY.PEEK[")?.strip_suffix(']'))
        .map(str::to_owned)
        .collect();
    let want = match peeked.as_slice() {
        [] if items.contains(&"BODYSTRUCTURE") => Want::Structure,
        [] => return Some(listing(&uids, inbox)),
        [name] if name.is_empty() => Want::Whole,
        // A header beside the flags fills a list; one among sections is part of a message.
        [name] if name == "HEADER" && items.contains(&"FLAGS") => Want::Header,
        names => Want::Sections(names.to_vec()),
    };
    let answers = (inbox.answer)(&uids, &want)?;
    assert_eq!(answers.len(), uids.len(), "one answer a message");
    let said = |values: &Said| match want {
        Want::Structure => format!("BODYSTRUCTURE {}", values[0]),
        _ => peeked
            .iter()
            .zip(values)
            .map(|(name, value)| format!("BODY[{name}] {{{}}}\r\n{value}", value.len()))
            .collect::<Vec<_>>()
            .join(" "),
    };
    Some(
        uids.iter()
            .zip(&answers)
            .map(|(uid, values)| {
                let seq = inbox.held.iter().position(|(u, _)| u == uid).unwrap_or(0) + 1;
                format!("* {seq} FETCH (UID {uid} {})\r\n", said(values))
            })
            .collect(),
    )
}

/// Every message's flags and size: nothing here is read or starred.
fn listing(uids: &[u32], inbox: &Inbox) -> String {
    inbox
        .held
        .iter()
        .enumerate()
        .filter(|(_, (uid, _))| uids.contains(uid))
        .map(|(n, (uid, size))| {
            format!(
                "* {} FETCH (UID {uid} FLAGS () RFC822.SIZE {size})\r\n",
                n + 1
            )
        })
        .collect()
}

/// The UIDs of `set` (`7`, `3:5,9`, `1:*`) the inbox holds, in the order it holds them.
fn uids(set: &str, inbox: &Inbox) -> Vec<u32> {
    let end = |text: &str| match text {
        "*" => u32::MAX,
        uid => uid.parse().unwrap(),
    };
    let ranges: Vec<_> = set
        .split(',')
        .map(|range| {
            let (from, to) = range.split_once(':').unwrap_or((range, range));
            end(from)..=end(to)
        })
        .collect();
    inbox
        .held
        .iter()
        .map(|(uid, _)| *uid)
        .filter(|uid| ranges.iter().any(|range| range.contains(uid)))
        .collect()
}

/// An account on the server at `port`, with nowhere to send through.
pub fn plan(port: u16) -> AccountPlan {
    AccountPlan {
        address: "me@example.test".to_owned(),
        incoming: Incoming::Imap(Endpoint {
            host: "127.0.0.1".to_owned(),
            port,
            tls: Tls::Plaintext,
        }),
        outgoing: Outgoing::Nowhere,
        auth: AuthPlan::Password {
            username: Username::SameAsAddress,
            sasl: vec![SaslMech::Plain],
        },
        identities: Vec::new(),
    }
}

/// The account's session, which signs in with `LOGIN`.
pub fn backend(account: AccountId, caps: AccountCaps) -> ImapBackend {
    ImapBackend::new(
        account,
        caps,
        Box::new(|authenticate, commands| {
            let login = (authenticate == Authenticate::First).then_some(ImapCommand::Login);
            ImapSession::new(
                ImapAuth {
                    username: "me@example.test".to_owned(),
                    credential: Credential::password("s3cr3t".to_owned()),
                    sasl: vec![SaslMech::Plain],
                },
                login.into_iter().chain(commands).collect(),
            )
        }),
    )
}
