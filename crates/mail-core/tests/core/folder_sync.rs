//! Every followed folder of an IMAP account is fetched, not only the inbox and Sent, and one
//! folder can be fetched on demand.
//!
//! Against a server on a real socket that holds several mailboxes, including a nested one and one
//! whose name travels as modified UTF-7, because the parts most likely to be wrong are which
//! mailbox is selected when, and what a message held in two of them becomes.

use crate::support::{account, now};
use mail_auth::ClientRegistry;
use mail_auth::Credential;
use mail_auth::SecretText;
use mail_core::Store;
use mail_core::fixtures::{in_read, in_write, seed};
use mail_core::sync;
use mail_core::sync::report::{AccountReport, Hooks, PassEnd};
use mail_domain::*;
use mail_store::thread::{Place, Scope};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

const PROJECTS: &str = "Projects/2026";
const REPORTS: &str = "收件匣/報告";
const OLD: &str = "Old";

/// One message, with a date that orders it: `minute` minutes into a fixed hour.
fn message(id: &str, subject: &str, minute: u32) -> String {
    format!(
        "From: Ada <ada@example.test>\r\n\
         To: me@example.test\r\n\
         Subject: {subject}\r\n\
         Date: Tue, 14 Nov 2023 {:02}:{:02}:00 +0000\r\n\
         Message-ID: <{id}@example.test>\r\n\
         \r\n\
         the body of {subject}\r\n",
        10 + minute / 60,
        minute % 60
    )
}

/// What the server holds: each mailbox's messages by UID. The same bytes in two mailboxes are
/// the copies a server keeps, under different UIDs.
type Mailboxes = BTreeMap<String, Vec<(u32, String)>>;

fn mailboxes(projects: usize) -> Mailboxes {
    let shared = message("shared", "in both", 3);
    let mut out = Mailboxes::new();
    // UIDs are per mailbox, and these are also UIDs in `Projects/2026` once it is large: a
    // fetch that asked the wrong mailbox for them would get the wrong message back.
    out.insert(
        "INBOX".to_owned(),
        vec![
            (300, message("first", "first", 1)),
            (301, message("second", "second", 2)),
            (302, shared.clone()),
        ],
    );
    let mut filed = vec![(7, shared)];
    for n in 0..projects {
        filed.push((
            100 + n as u32,
            message(&format!("p{n}"), &format!("project {n}"), 4 + n as u32 % 50),
        ));
    }
    out.insert(PROJECTS.to_owned(), filed);
    out.insert(
        REPORTS.to_owned(),
        vec![(5, message("report", "quarterly", 5))],
    );
    out.insert(OLD.to_owned(), vec![(9, message("old", "from before", 6))]);
    out
}

/// Every command the server was sent, in order.
type Seen = Arc<Mutex<Vec<String>>>;

/// What the server holds, which a test can add mail to between passes.
type Held = Arc<Mutex<Mailboxes>>;

/// An IMAP server with several mailboxes, on a real socket.
fn serve(mailboxes: Mailboxes) -> (u16, Seen) {
    let (port, seen, _held) = serve_held(mailboxes);
    (port, seen)
}

fn serve_held(mailboxes: Mailboxes) -> (u16, Seen, Held) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen: Seen = Arc::new(Mutex::new(Vec::new()));
    let held: Held = Arc::new(Mutex::new(mailboxes));
    let (log, shared) = (seen.clone(), held.clone());
    std::thread::spawn(move || {
        for sock in listener.incoming() {
            let Ok(sock) = sock else { return };
            let (held, log) = (shared.clone(), log.clone());
            std::thread::spawn(move || session(sock, &held, &log));
        }
    });
    (port, seen, held)
}

fn session(sock: std::net::TcpStream, held: &Held, seen: &Seen) {
    let mut out = sock.try_clone().unwrap();
    let mut lines = BufReader::new(sock);
    if out
        .write_all(b"* OK [CAPABILITY IMAP4rev1] ready\r\n")
        .is_err()
    {
        return;
    }
    let mut selected: Option<Vec<(u32, String)>> = None;
    loop {
        let mut line = String::new();
        match lines.read_line(&mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let line = line.trim_end().to_owned();
        let (tag, rest) = line.split_once(' ').unwrap_or((line.as_str(), ""));
        let upper = rest.to_uppercase();
        seen.lock().unwrap().push(if upper.starts_with("LOGIN") {
            "LOGIN".to_owned()
        } else if upper.starts_with("AUTHENTICATE") {
            "AUTHENTICATE".to_owned()
        } else {
            rest.to_owned()
        });
        let reply = if upper.starts_with("CAPABILITY") {
            format!("* CAPABILITY IMAP4rev1\r\n{tag} OK done\r\n")
        } else if upper.starts_with("LOGIN")
            || upper.starts_with("AUTHENTICATE")
            || upper.starts_with("NOOP")
        {
            format!("{tag} OK done\r\n")
        } else if upper.starts_with("SELECT") || upper.starts_with("EXAMINE") {
            let name = rest
                .split_once(' ')
                .map(|(_, n)| n.trim_start_matches('"'))
                .and_then(|n| n.split('"').next())
                .map(mail_proto::mutf7::decode)
                .unwrap_or_default();
            selected = held.lock().unwrap().get(&name).cloned();
            match &selected {
                Some(mailbox) => {
                    let next = mailbox.iter().map(|(uid, _)| uid + 1).max().unwrap_or(1);
                    format!(
                        "* {} EXISTS\r\n* OK [UIDVALIDITY 42] valid\r\n\
                         * OK [UIDNEXT {next}] next\r\n{tag} OK [READ-ONLY] done\r\n",
                        mailbox.len()
                    )
                }
                None => format!("{tag} NO no such mailbox\r\n"),
            }
        } else if upper.starts_with("UID FETCH") {
            let mailbox = selected.as_deref().unwrap_or_default();
            fetch(mailbox, &upper, tag)
        } else if upper.starts_with("UID SEARCH") {
            let uids: Vec<String> = selected
                .as_deref()
                .unwrap_or_default()
                .iter()
                .map(|(uid, _)| uid.to_string())
                .collect();
            format!("* SEARCH {}\r\n{tag} OK done\r\n", uids.join(" "))
        } else if upper.starts_with("LOGOUT") {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "the fake server's client may have hung up first"
            )]
            let _ = out.write_all(format!("* BYE\r\n{tag} OK done\r\n").as_bytes());
            return;
        } else {
            format!("{tag} BAD unknown command\r\n")
        };
        if out.write_all(reply.as_bytes()).is_err() {
            return;
        }
    }
}

/// `UID FETCH <set> <items>`, answered in mailbox order whatever order the set was written in.
fn fetch(mailbox: &[(u32, String)], upper: &str, tag: &str) -> String {
    let set = upper
        .strip_prefix("UID FETCH ")
        .and_then(|rest| rest.split(' ').next())
        .unwrap_or("");
    let wanted = |uid: u32| {
        set.split(',').any(|part| match part.split_once(':') {
            Some((lo, hi)) => {
                let lo: u32 = lo.parse().unwrap_or(1);
                uid >= lo && (hi == "*" || hi.parse::<u32>().is_ok_and(|hi| uid <= hi))
            }
            None => part.parse::<u32>().is_ok_and(|n| n == uid),
        })
    };
    let mut out = String::new();
    for (seq, (uid, raw)) in mailbox.iter().enumerate() {
        if !wanted(*uid) {
            continue;
        }
        let seq = seq + 1;
        if upper.contains("BODY.PEEK[]") {
            out.push_str(&format!(
                "* {seq} FETCH (UID {uid} BODY[] {{{}}}\r\n{raw})\r\n",
                raw.len()
            ));
        } else if upper.contains("BODY.PEEK[HEADER]") {
            let head = raw.split("\r\n\r\n").next().unwrap_or("").to_owned() + "\r\n\r\n";
            out.push_str(&format!(
                "* {seq} FETCH (UID {uid} FLAGS () BODY[HEADER] {{{}}}\r\n{head})\r\n",
                head.len()
            ));
        } else {
            out.push_str(&format!(
                "* {seq} FETCH (UID {uid} FLAGS () RFC822.SIZE {})\r\n",
                raw.len()
            ));
        }
    }
    out.push_str(&format!("{tag} OK done\r\n"));
    out
}

/// A store with one IMAP account on `port`, its password held, and `folders` as its listing. Keep
/// the folder as long as the store.
async fn configured(
    port: u16,
    caps: AccountCaps,
    folders: Vec<Folder>,
) -> (TempDir, Arc<Store>, mail_auth::Vault) {
    let (dir, store) = seed::open().await;
    let store = Arc::new(store);
    let plan = AccountPlan {
        address: "ada@example.test".to_owned(),
        incoming: Incoming::Imap(Endpoint {
            host: "127.0.0.1".to_owned(),
            port,
            tls: Tls::Plaintext,
        }),
        outgoing: Outgoing::Smtp(Endpoint {
            host: "127.0.0.1".to_owned(),
            port: 1,
            tls: Tls::Plaintext,
        }),
        auth: AuthPlan::Password {
            username: Username::SameAsAddress,
            sasl: vec![SaslMech::Plain],
        },
        identities: Vec::new(),
    };
    let mut write = store.write().await.unwrap();
    mail_store::account::put(
        &mut write,
        &mail_store::account::NewAccount {
            id: &account(),
            plan: &plan,
            caps: Some(&caps),
            at: now(),
        },
    )
    .await
    .unwrap();
    for folder in &folders {
        mail_store::folder::put(&mut write, &account(), folder)
            .await
            .unwrap();
    }
    write.commit().await.unwrap();
    let secrets = mail_auth::Vault::in_memory();
    secrets
        .blocking_set(
            &mail_auth::Entry::new(&account(), mail_auth::Slot::IncomingPassword),
            &Credential::Password(SecretText::new("s3cr3t".to_owned())),
        )
        .unwrap();
    (dir, store, secrets)
}

fn folder(path: &str, subscription: Subscription) -> Folder {
    Folder {
        account: account(),
        path: path.to_owned(),
        delimiter: Some('/'),
        special: None,
        subscription,
        holds: Holds::Mail,
    }
}

/// INBOX, the two followed folders, and one nobody follows.
fn listing() -> Vec<Folder> {
    vec![
        folder("INBOX", Subscription::Subscribed),
        folder(PROJECTS, Subscription::Subscribed),
        folder(REPORTS, Subscription::Subscribed),
        folder(OLD, Subscription::Unsubscribed),
    ]
}

async fn pass(store: &Arc<Store>, secrets: &mail_auth::Vault) -> AccountReport {
    let ends = crate::blocking::run(
        store.clone(),
        secrets.clone(),
        &ClientRegistry::default(),
        now(),
        Hooks::default(),
    )
    .await
    .expect("a pass against a reachable server runs");
    finished(ends)
}

/// The one account's report, for a pass that ran to its end.
fn finished(ends: Vec<PassEnd>) -> AccountReport {
    let [PassEnd::Finished(report)] = <[PassEnd; 1]>::try_from(ends).expect("one account") else {
        panic!("the account's pass did not run to its end");
    };
    report
}

fn at(path: &str) -> MailboxRef {
    MailboxRef {
        account: account(),
        path: path.to_owned(),
    }
}

/// The subjects of the threads a filter lists, sorted.
async fn listed(store: &Store, filter: Filter) -> Vec<String> {
    let page = in_read!(store, |read| seed::listed(
        &mut read,
        &filter,
        &Scope {
            account: None,
            place: Place::Everywhere,
        },
        now(),
        &PageReq {
            after: None,
            limit: 1000,
        },
    )
    .await
    .unwrap());
    let mut subjects: Vec<String> = page.items.into_iter().map(|s| s.subject).collect();
    subjects.sort();
    subjects
}

/// Every stored message, in the order they arrived.
async fn stored_messages(store: &Store) -> Vec<Message> {
    let mut read = store.read().await.unwrap();
    let mut found = Vec::new();
    for id in seed::message_ids(store, &account()).await {
        found.push(
            mail_core::read::message(&mut read, id)
                .await
                .unwrap()
                .expect("a stored message reads"),
        );
    }
    found
}

async fn without_a_body(store: &Store) -> usize {
    stored_messages(store)
        .await
        .iter()
        .filter(|message| message.body.raw().is_none())
        .count()
}

/// The paths the server was asked to select, in order, decoded.
fn selected(seen: &Seen) -> Vec<String> {
    seen.lock()
        .unwrap()
        .iter()
        .filter(|c| c.starts_with("EXAMINE") || c.starts_with("SELECT"))
        .filter_map(|c| {
            c.split_once(' ')
                .map(|(_, n)| n.trim_matches('"').to_owned())
        })
        .map(|n| mail_proto::mutf7::decode(&n))
        .collect()
}

#[tokio::test]
async fn a_pass_fetches_every_followed_folder_and_lists_each_by_its_path() {
    let (port, seen) = serve(mailboxes(1));
    let (_dir, store, secrets) = configured(port, caps(ServerLabels::LocalOnly), listing()).await;

    let out = pass(&store, &secrets).await;
    assert!(out.trouble.is_empty(), "{out:?}");

    // Five messages: two only in the inbox, one in the inbox and a folder, one in each folder.
    // Not the one in the folder nobody follows.
    assert_eq!(
        seed::count(&store, seed::Table::Message).await,
        5,
        "{out:?}"
    );
    let paths = selected(&seen);
    assert!(paths.iter().any(|p| p == PROJECTS), "{paths:?}");
    assert!(paths.iter().any(|p| p == REPORTS), "{paths:?}");
    assert!(
        !paths.iter().any(|p| p == OLD),
        "an unfollowed folder was fetched: {paths:?}"
    );
    // The non-ASCII name went over the wire encoded, and came back to the store decoded.
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .any(|c| c.contains(&mail_proto::mutf7::encode(REPORTS))),
        "the folder was not selected by its modified UTF-7 name"
    );

    assert_eq!(
        listed(&store, Filter::InFolder(at(PROJECTS))).await,
        vec!["in both", "project 0"]
    );
    assert_eq!(
        listed(&store, Filter::InFolder(at(REPORTS))).await,
        vec!["quarterly"]
    );
    assert_eq!(
        listed(&store, Filter::InFolder(at("INBOX"))).await,
        vec!["first", "in both", "second"]
    );
    // On a settled mailbox the inbox by role and by path are the same list: mail from a folder
    // is not in the inbox, and the copy that is in both is.
    assert_eq!(
        listed(&store, Filter::InMailbox(MailboxRole::Inbox)).await,
        listed(&store, Filter::InFolder(at("INBOX"))).await
    );
    assert_eq!(
        listed(&store, Filter::InMailbox(MailboxRole::Archive)).await,
        vec!["project 0", "quarterly"],
        "a folder with no role files its mail as archived"
    );

    // And every body arrived, each fetched from the mailbox its UID belongs to.
    assert_eq!(without_a_body(&store).await, 0, "{out:?}");
}

#[tokio::test]
async fn a_message_held_in_two_folders_is_one_message_with_two_addresses() {
    let (port, _seen) = serve(mailboxes(1));
    let (_dir, store, secrets) = configured(port, caps(ServerLabels::LocalOnly), listing()).await;
    pass(&store, &secrets).await;

    let both: Vec<Message> = stored_messages(&store)
        .await
        .into_iter()
        .filter(|message| message.subject == "in both")
        .collect();
    assert_eq!(both.len(), 1, "the copy in the folder was stored again");
    let id = both[0].id;
    let mut remotes = in_read!(store, |read| mail_store::remote::addresses_of(
        &mut read, id
    )
    .await
    .unwrap());
    remotes.sort_by_key(|r| format!("{r:?}"));
    assert_eq!(
        remotes,
        vec![
            RemoteRef::Imap {
                mailbox: "INBOX".to_owned(),
                uidvalidity: 42,
                uid: 302
            },
            RemoteRef::Imap {
                mailbox: PROJECTS.to_owned(),
                uidvalidity: 42,
                uid: 7
            },
        ]
    );
    assert_eq!(both[0].mailbox, MailboxRole::Inbox);

    // A second pass fetches nothing again, in any folder.
    let again = pass(&store, &secrets).await;
    assert_eq!(
        (again.counts.headers_fetched, again.counts.bodies_fetched),
        (0, 0),
        "{again:?}"
    );
}

#[tokio::test]
async fn the_inbox_is_brought_up_to_date_before_a_large_folder() {
    // More than one pass's worth of headers in the folder, and the inbox is still whole after
    // the first pass — fetched first, and before any of the folder's.
    let (port, seen, server) = serve_held(mailboxes(260));
    let (_dir, store, secrets) = configured(port, caps(ServerLabels::LocalOnly), listing()).await;

    pass(&store, &secrets).await;
    assert_eq!(
        listed(&store, Filter::InFolder(at("INBOX"))).await,
        vec!["first", "in both", "second"]
    );
    let in_projects = listed(&store, Filter::InFolder(at(PROJECTS))).await.len();
    assert!(
        in_projects < 261,
        "the folder took more than one pass's budget: {in_projects}"
    );
    let paths = selected(&seen);
    let last_inbox = paths.iter().rposition(|p| p == "INBOX").unwrap();
    let first_folder = paths.iter().position(|p| p == PROJECTS).unwrap();
    assert!(
        last_inbox < first_folder,
        "the folder was fetched before the inbox was done: {paths:?}"
    );

    // New mail in the inbox, while the folder still has bodies outstanding under UIDs the inbox
    // also uses. The next pass finishes the folder's headers.
    server
        .lock()
        .unwrap()
        .get_mut("INBOX")
        .unwrap()
        .push((303, message("third", "third", 59)));
    pass(&store, &secrets).await;
    assert_eq!(
        listed(&store, Filter::InFolder(at(PROJECTS))).await.len(),
        261
    );

    // And every address names the message the server holds there. A body batch drawn from the
    // whole account put the new message and the folder's backlog in one fetch, selected the
    // inbox for all of it, and filed the inbox's messages under the folder's addresses.
    let server = server.lock().unwrap().clone();
    let mut rows: Vec<(String, i64, String)> = Vec::new();
    for message in stored_messages(&store).await {
        let remotes = in_read!(store, |read| mail_store::remote::addresses_of(
            &mut read, message.id
        )
        .await
        .unwrap());
        for remote in remotes {
            if let (RemoteRef::Imap { mailbox, uid, .. }, Some(rfc)) =
                (remote, message.rfc_message_id.clone())
            {
                rows.push((mailbox, i64::from(uid), rfc.to_string()));
            }
        }
    }
    let held = rows.len();
    for (mailbox, uid, id) in rows {
        let raw = &server[&mailbox]
            .iter()
            .find(|(u, _)| i64::from(*u) == uid)
            .unwrap()
            .1;
        assert!(
            raw.contains(&format!("<{id}>")),
            "{mailbox} {uid} is filed as {id}, which the server does not hold there"
        );
    }
    assert_eq!(
        held,
        4 + 261 + 1,
        "the inbox, the large folder, and the other one"
    );
    // A hundred bodies per folder per pass: a third pass holds all of them.
    pass(&store, &secrets).await;
    assert_eq!(without_a_body(&store).await, 0);
}

#[tokio::test]
async fn a_folder_nobody_follows_is_fetched_when_asked_for() {
    let (port, seen) = serve(mailboxes(1));
    let (_dir, store, secrets) = configured(port, caps(ServerLabels::LocalOnly), listing()).await;
    assert!(listed(&store, Filter::InFolder(at(OLD))).await.is_empty());

    let end = crate::blocking::folder_now(
        store.clone(),
        secrets.clone(),
        &ClientRegistry::default(),
        account(),
        OLD,
        now(),
    )
    .await
    .expect("a folder the server holds can be fetched");
    let ran = finished(vec![end]);
    assert_eq!(
        (ran.counts.headers_fetched, ran.counts.bodies_fetched),
        (1, 1),
        "{ran:?}"
    );
    assert_eq!(
        listed(&store, Filter::InFolder(at(OLD))).await,
        vec!["from before"]
    );
    // Only that folder: the inbox is the next pass's business.
    assert_eq!(selected(&seen).iter().filter(|p| *p != OLD).count(), 0);
    let message = stored_messages(&store).await.remove(0);
    assert_eq!(message.mailbox, MailboxRole::Archive);
}

#[tokio::test]
async fn a_folder_the_server_does_not_have_is_said_not_thrown() {
    let (port, _seen) = serve(mailboxes(1));
    let (_dir, store, secrets) = configured(port, caps(ServerLabels::LocalOnly), listing()).await;
    let end = crate::blocking::folder_now(
        store,
        secrets,
        &ClientRegistry::default(),
        account(),
        "Nowhere",
        now(),
    )
    .await
    .expect("reported, not returned as an error");
    let ran = finished(vec![end]);
    assert!(!ran.trouble.is_empty(), "{ran:?}");
}

#[tokio::test]
async fn an_account_whose_folders_are_labels_is_not_fetched_by_folder() {
    // Nothing listens on port 1: both refusals come before anything is sent.
    let (_dir, store, secrets) = configured(1, caps(ServerLabels::Supported), listing()).await;
    let refused = crate::blocking::folder_now(
        store.clone(),
        secrets,
        &ClientRegistry::default(),
        account(),
        PROJECTS,
        now(),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(refused.contains("labels"), "{refused}");
    let accounts = crate::support::accounts(&store).await;
    let paths = in_read!(store, |read| sync::mailboxes_by_account(
        &mut read, &accounts
    )
    .await
    .unwrap()
    .remove(0)
    .1);
    assert_eq!(
        paths,
        vec!["INBOX".to_owned()],
        "labels are not fetched as folders"
    );
}

/// Which mailboxes a pass fetches, asked through the same function the pass uses rather than a
/// copy of its rules, which would agree with itself whatever the pass did.
#[tokio::test]
async fn which_mailboxes_a_pass_fetches() {
    let role = |path: &str, role: MailboxRole| (path.to_owned(), role);
    let special = |path: &str, special: SpecialUse| Folder {
        special: Some(special),
        ..folder(path, Subscription::Subscribed)
    };
    let mut followed = listing();
    followed.extend([
        special("Drafts", SpecialUse::Drafts),
        special("Junk", SpecialUse::Junk),
        special("Trash", SpecialUse::Trash),
        special("All", SpecialUse::All),
        Folder {
            holds: Holds::FoldersOnly,
            ..folder("Projects", Subscription::Subscribed)
        },
    ]);
    // `(row, roles, listing, fetched first and in this order, then the rest in any order)`.
    type Row = (
        &'static str,
        Vec<(String, MailboxRole)>,
        Vec<Folder>,
        &'static [&'static str],
        Vec<&'static str>,
    );
    let cases: Vec<Row> = vec![
        // POP3, and any IMAP server that answered no `LIST (SPECIAL-USE)` flags. This is what
        // happened before more than one mailbox was ever fetched, and it must keep happening.
        (
            "no folder roles: the inbox alone",
            vec![],
            vec![],
            &["INBOX"][..],
            vec![],
        ),
        // Archive, Spam and Drafts are deliberately not fetched — see `to_sync`. The inbox is
        // fetched first and always.
        (
            "Sent where the server names one",
            vec![
                role("[Gmail]/Sent Mail", MailboxRole::Sent),
                role("[Gmail]/All Mail", MailboxRole::Archive),
                role("[Gmail]/Spam", MailboxRole::Spam),
                role("[Gmail]/Drafts", MailboxRole::Drafts),
            ],
            vec![],
            &["INBOX", "[Gmail]/Sent Mail"][..],
            vec![],
        ),
        // Defensive: a server is free to flag INBOX with a special use, and fetching the same
        // mailbox twice in one pass would double every count in the report.
        (
            "an inbox called Sent is not fetched twice",
            vec![role("INBOX", MailboxRole::Sent)],
            vec![],
            &["INBOX"][..],
            vec![],
        ),
        (
            "the inbox, then Sent, then every followed folder",
            vec![
                role("Sent", MailboxRole::Sent),
                role("Drafts", MailboxRole::Drafts),
                role("Junk", MailboxRole::Spam),
                role("Trash", MailboxRole::Trash),
            ],
            followed,
            &["INBOX", "Sent"][..],
            vec!["Junk", PROJECTS, "Trash", REPORTS],
        ),
    ];
    for (row, roles, mut listing, first, rest) in cases {
        // The roles are the folders': a folder a role names is held, and has the role. One the
        // row does not list is held unfollowed, so the row's followed folders stay its own.
        for (path, _) in &roles {
            if !listing.iter().any(|listed| &listed.path == path) {
                listing.push(folder(path, Subscription::Unsubscribed));
            }
        }
        let (_dir, store, _secrets) = configured(1, caps(ServerLabels::LocalOnly), listing).await;
        for (path, role) in &roles {
            in_write!(store, |write| mail_store::folder::pick_role(
                &mut write,
                &account(),
                *role,
                Some(path)
            )
            .await
            .unwrap());
        }
        let accounts = crate::support::accounts(&store).await;
        let paths = in_read!(store, |read| sync::mailboxes_by_account(
            &mut read, &accounts
        )
        .await
        .unwrap()
        .remove(0)
        .1);
        assert!(paths.len() >= first.len(), "{row}: {paths:?}");
        assert_eq!(&paths[..first.len()], first, "{row}: first, in order");
        let mut tail = paths[first.len()..].to_vec();
        tail.sort();
        assert_eq!(tail, rest, "{row}: the rest");
    }
}

/// Sending apart from receiving: an account that reads over IMAP and sends through Graph, whose
/// Graph sign-in for sending the issuer will not renew.
///
/// It used to stop the whole account at "sign in" before a pass ran, though the inbox was there
/// to fetch with a token that worked. Now the inbox syncs, the message waits in the outbox saying
/// why, and the account is not asked to sign in to receive.
mod sending_apart {
    use super::*;
    use mail_auth::OAuthClient;
    use mail_auth::clients;
    use mail_auth::oauth::Endpoints;
    use mail_domain::OAuthIssuer;
    use std::io::Read as _;

    /// An issuer's token endpoint that refuses every renewal, as Microsoft does once consent to
    /// `Mail.Send` was withdrawn.
    fn refusing_issuer() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for sock in listener.incoming() {
                let Ok(mut sock) = sock else { continue };
                let mut buf = vec![0u8; 8192];
                if matches!(sock.read(&mut buf), Ok(0) | Err(_)) {
                    continue;
                }
                let body = r#"{"error":"invalid_grant","error_description":"AADSTS65001: the user has not consented"}"#;
                let response = format!(
                    "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "the client may have gone; the test reads what the pass made of it"
                )]
                let _ = sock.write_all(response.as_bytes());
            }
        });
        port
    }

    fn registry(issuer_port: u16) -> ClientRegistry {
        let at = |path: &str| format!("http://127.0.0.1:{issuer_port}/{path}");
        let endpoints = Endpoints::parse(&at("authorize"), &at("token")).unwrap();
        let client = OAuthClient {
            endpoints,
            ..clients::entry(&OAuthIssuer::Microsoft, "client-id", None).unwrap()
        };
        clients::registry_of(vec![client])
    }

    /// A signed-in Microsoft account on `port` that reads over IMAP and sends through Graph,
    /// with a token for IMAP good for the hour and none yet for Graph.
    async fn configured(port: u16) -> (TempDir, Arc<Store>, mail_auth::Vault) {
        let (dir, store, _) =
            super::configured(port, caps(ServerLabels::LocalOnly), listing()).await;
        let plan = AccountPlan {
            address: "ada@example.test".to_owned(),
            incoming: Incoming::Imap(Endpoint {
                host: "127.0.0.1".to_owned(),
                port,
                tls: Tls::Plaintext,
            }),
            outgoing: Outgoing::Graph,
            auth: AuthPlan::OAuth {
                issuer: mail_domain::OAuthIssuer::Microsoft,
                scopes: vec![
                    "https://outlook.office.com/IMAP.AccessAsUser.All".to_owned(),
                    "offline_access".to_owned(),
                    "https://graph.microsoft.com/Mail.Send".to_owned(),
                ],
            },
            identities: Vec::new(),
        };
        in_write!(store, |write| mail_store::account::update_plan(
            &mut write,
            &account(),
            &plan
        )
        .await
        .unwrap());
        let secrets = mail_auth::Vault::in_memory();
        let signed_in = Credential::OAuth {
            access: SecretText::new("imap-token".to_owned()),
            refresh: SecretText::new("refresh-token".to_owned()),
            expires_at: now() + jiff::SignedDuration::from_hours(1),
            granted: None,
        };
        for purpose in [
            mail_auth::Slot::IncomingPassword,
            mail_auth::Slot::IncomingPassword,
        ] {
            secrets
                .set(&mail_auth::Entry::new(&account(), purpose), &signed_in)
                .await
                .unwrap();
        }
        (dir, store, secrets)
    }

    /// Pressing send on a message to one person.
    async fn queue_a_message(store: &Store) -> DraftId {
        let identity = seed::identity(&account(), "ada@example.test", IsDefault::Default);
        let mut record = seed::draft(&account(), identity.id, "lunch on friday", 0);
        record.to = vec![Address {
            name: None,
            email: "bea@example.test".parse().unwrap(),
        }];
        record.text = "One o'clock?\r\n".to_owned();
        record.updated = now();
        let draft = Draft::from(record.clone());
        let post =
            mail_domain::mime::posting(&draft, &identity, None, &[]).expect("it has a recipient");

        let mut write = store.write().await.unwrap();
        mail_store::account::insert_identity(&mut write, &identity)
            .await
            .unwrap();
        mail_store::draft::put(&mut write, &record).await.unwrap();
        let raw = mail_store::blob::put(&mut write, &post.message)
            .await
            .unwrap();
        mail_core::write::enqueue(
            &mut write,
            &account(),
            RemoteIntent::Send {
                draft: draft.id,
                raw,
                mail_from: post.mail_from.clone(),
                rcpt_to: post.rcpt_to.clone(),
                delivery: mail_domain::DeliveryReport::Unrequested,
            },
            &Patch {
                id: ChangeId::generate(),
                changes: Vec::new(),
            },
            None,
            now(),
        )
        .await
        .unwrap()
        .expect("a submission is always queued");
        mail_store::draft::set_state(&mut write, draft.id, &SendState::Queued, now())
            .await
            .unwrap();
        write.commit().await.unwrap();
        draft.id
    }

    #[tokio::test]
    async fn a_sending_token_that_will_not_renew_leaves_receiving_running() {
        let (port, _seen) = serve(mailboxes(1));
        let (_dir, store, secrets) = configured(port).await;
        let draft = queue_a_message(&store).await;

        let ends = crate::blocking::run(
            store.clone(),
            secrets.clone(),
            &registry(refusing_issuer()),
            now(),
            Hooks::default(),
        )
        .await
        .expect("a pass runs");
        let [end] = <[PassEnd; 1]>::try_from(ends).expect("one account");

        // The inbox was fetched with the IMAP token, which worked.
        let PassEnd::Finished(report) = &end else {
            panic!("the account's pass did not run to its end: {end:?}")
        };
        assert_eq!(
            listed(&store, Filter::InFolder(at("INBOX"))).await,
            vec!["first", "in both", "second"],
            "{report:?}"
        );
        // Nothing asks this account to sign in, or to wait, to receive.
        assert!(
            report
                .trouble
                .iter()
                .all(|t| !t.retry.needs_person() && !matches!(t.retry, Retry::After(_))),
            "{:?}",
            report.trouble
        );
        assert!(
            !matches!(
                end.clone().event(),
                mail_core::fetch::Event::Failed {
                    retry: Retry::NeedsReauth,
                    ..
                }
            ),
            "the account reads as needing a sign-in: {end:?}"
        );
        // The message waits in the outbox, saying why, and the draft says it did not go.
        let errors = seed::outbox_errors(&store).await;
        let state = in_read!(store, |read| mail_core::read::draft(&mut read, draft)
            .await
            .unwrap()
            .expect("the draft is kept")
            .state);
        assert_eq!(errors.len(), 1, "the message is kept: {errors:?}");
        assert!(
            errors[0].as_deref().is_some_and(|why| !why.is_empty()),
            "{errors:?}"
        );
        assert!(matches!(state, SendState::Failed { .. }), "{state:?}");
        assert_eq!(report.counts.still_queued, 1, "{report:?}");
    }
}

fn caps(labels: ServerLabels) -> AccountCaps {
    AccountCaps {
        labels,
        ..crate::support::caps()
    }
}

/// A pass a person asked for looks at everything: the folders are listed again and what was
/// deleted elsewhere is looked for, which the timers' passes leave to their own intervals.
#[tokio::test]
async fn a_pass_asked_for_by_hand_waits_for_no_interval() {
    use mail_core::sync::report::Look;
    let (port, seen) = serve(mailboxes(1));
    let (_dir, store, secrets) = configured(port, caps(ServerLabels::LocalOnly), listing()).await;
    pass(&store, &secrets).await;
    let asked = |look: Look| {
        seen.lock().unwrap().clear();
        let (store, secrets, seen) = (store.clone(), secrets.clone(), seen.clone());
        async move {
            crate::blocking::run(
                store,
                secrets,
                &ClientRegistry::default(),
                now(),
                Hooks {
                    look,
                    ..Hooks::default()
                },
            )
            .await
            .expect("a pass against a reachable server runs");
            seen.lock().unwrap().join("\n")
        }
    };
    let due = asked(Look::Due).await;
    let everything = asked(Look::Everything).await;
    assert!(!due.contains("LIST "), "{due}");
    assert!(everything.contains("LIST "), "{everything}");
    let sweeps = |said: &str| said.matches("SEARCH ALL").count();
    assert!(
        sweeps(&everything) > sweeps(&due),
        "{due}\n---\n{everything}"
    );
}
