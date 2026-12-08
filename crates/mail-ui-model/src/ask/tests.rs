//! What an ask is, and how it is written and read back.

use super::{
    ActivationToken, Archive, Ask, Inbox, Mailto, Open, Raise, Reply, Thread, opens_of, parse_args,
    parse_uri,
};
use mail_domain::ThreadId;

fn args(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

/// The URI of the ask `words` make: `None` is the CLI's, `Err` a bad `open`.
fn uri_of_args(words: &[&str]) -> Option<Result<String, ()>> {
    parse_args(&args(words)).map(|read| read.map(|ask| ask.uri()).map_err(|_| ()))
}

/// A command line, and what the window reads from it: the ask's URI, an error, or nothing (the
/// command-line tool's).
type ArgsCase<'a> = (&'a [&'a str], Option<Result<String, ()>>);

#[test]
fn the_window_reads_no_arguments_open_and_a_lone_mailto_link_and_leaves_the_rest_to_the_cli() {
    let thread = ThreadId::generate();
    let id = thread.to_string();
    let account = mail_domain::id::account_id_from_uuid(uuid::Uuid::from_u128(0xacc));
    let cases: &[ArgsCase] = &[
        (&[], Some(Ok(Raise.uri()))),
        (&["open", &id], Some(Ok(Thread(thread).uri()))),
        (&["open", "--reply", &id], Some(Ok(Reply(thread).uri()))),
        (&["open", "--archive", &id], Some(Ok(Archive(thread).uri()))),
        (
            &["open", "--inbox", account.as_str()],
            Some(Ok(Inbox(account.clone()).uri())),
        ),
        (&["open"], Some(Err(()))),
        (&["open", "not-a-thread"], Some(Err(()))),
        (&["open", &id, &id], Some(Err(()))),
        (&["open", "--reply"], Some(Err(()))),
        (&["open", "--reply", "not an id!"], Some(Err(()))),
        (&["open", "--archive"], Some(Err(()))),
        (&["open", "--archive", "not an id!"], Some(Err(()))),
        (&["open", "--inbox"], Some(Err(()))),
        (&["open", "--inbox", "not an id!"], Some(Err(()))),
        (
            &["mailto:someone@example.org"],
            Some(Ok("mailto:someone@example.org".to_owned())),
        ),
        (
            &["MAILTO:someone@example.org"],
            Some(Ok("MAILTO:someone@example.org".to_owned())),
        ),
        // A link beside other words is no desktop's command line.
        (&["mailto:someone@example.org", "list"], None),
        (&["open", "mailto:someone@example.org"], Some(Err(()))),
        (&["show", &id], None),
        (&["list"], None),
        (&["compose"], None),
        (&["someone@example.org"], None),
        (&["https://example.org/"], None),
        // A word that merely starts like it is not it.
        (&["opened", &id], None),
    ];
    for (words, want) in cases {
        assert_eq!(&uri_of_args(words), want, "{words:?}");
    }
}

/// What a desktop notification's click launches, and what the window makes of those arguments:
/// each ask writes the command line that starts a window on it, and reads it back.
#[test]
fn every_ask_reads_back_from_the_command_line_it_writes() {
    let one = ThreadId::from_uuid(uuid::Uuid::from_u128(0x7001));
    let account = mail_domain::id::account_id_from_uuid(uuid::Uuid::from_u128(0xacc));
    let asks: Vec<Box<dyn Ask>> = vec![
        Box::new(Thread(one)),
        Box::new(Reply(one)),
        Box::new(Archive(one)),
        Box::new(Inbox(account)),
        Box::new(Mailto::to("someone@example.org")),
        Box::new(Raise),
    ];
    for ask in &asks {
        let read = parse_args(&ask.args()).map(|read| read.map(|read| read.uri()));
        assert_eq!(read, Some(Ok(ask.uri())), "{ask:?}");
    }
    // The banner's buttons, as the notification code writes them.
    for (act, want) in [
        (
            mail_client::testing::core::notify::Act::Open,
            Thread(one).args(),
        ),
        (
            mail_client::testing::core::notify::Act::Reply,
            Reply(one).args(),
        ),
        (
            mail_client::testing::core::notify::Act::Archive,
            Archive(one).args(),
        ),
    ] {
        let launch = mail_client::notify::desktop::Launch {
            opens: mail_client::testing::core::notify::Opens::Thread(one),
            act,
        };
        assert_eq!(launch.args(), want);
    }
    let summary = mail_client::notify::desktop::Launch {
        opens: mail_client::testing::core::notify::Opens::Inbox(
            mail_domain::id::account_id_from_uuid(uuid::Uuid::from_u128(0xacc)),
        ),
        act: mail_client::testing::core::notify::Act::Open,
    };
    assert_eq!(
        summary.args(),
        Inbox(mail_domain::id::account_id_from_uuid(
            uuid::Uuid::from_u128(0xacc)
        ))
        .args()
    );
}

/// Each ask is written as a URI of its own, which is not any other's, and anything else is not
/// one of ours.
#[test]
fn every_ask_round_trips_through_its_uri_and_nothing_else_is_ours() {
    let thread = ThreadId::from_uuid(uuid::Uuid::from_u128(0x1234));
    let account = mail_domain::id::account_id_from_uuid(uuid::Uuid::from_u128(0xacc));
    let asks: Vec<Box<dyn Ask>> = vec![
        Box::new(Thread(thread)),
        Box::new(Reply(thread)),
        Box::new(Archive(thread)),
        Box::new(Inbox(account)),
        Box::new(Mailto::to("someone@example.org")),
        Box::new(Raise),
    ];
    for ask in &asks {
        let read = parse_uri(&ask.uri()).expect("one of ours");
        assert_eq!(read.uri(), ask.uri());
        assert_eq!(read.args(), ask.args());
    }
    assert!(Thread::from_uri(&Reply(thread).uri()).is_none());
    assert!(Thread::from_uri(&Archive(thread).uri()).is_none());
    assert!(Reply::from_uri(&Thread(thread).uri()).is_none());
    assert!(Reply::from_uri(&Archive(thread).uri()).is_none());
    assert!(Archive::from_uri(&Reply(thread).uri()).is_none());
    const NOT_OURS: &[&str] = &[
        "",
        "mailo:thread/",
        "mailo:thread/not-a-uuid",
        "https://example.test/thread/00000000-0000-0000-0000-000000001234",
        "mailo:thread",
        "mailo:reply",
        "mailo:reply/",
        "mailo:reply/not-a-uuid",
        "mailo:archive",
        "mailo:archive/",
        "mailo:archive/not-a-uuid",
        "mailo:inbox",
        "mailo:inbox/",
        "mailo:inbox/not an id!",
    ];
    for uri in NOT_OURS {
        assert!(parse_uri(uri).is_none(), "{uri:?}");
    }
}

/// A summary's click asks for its account's inbox, by a URI of its own.
#[test]
fn an_accounts_inbox_is_an_ask() {
    let account = mail_domain::id::account_id_from_uuid(uuid::Uuid::from_u128(0xacc));
    let token = ActivationToken::new("t");
    assert_eq!(
        opens_of(&[Inbox(account.clone()).uri()], token.clone()),
        vec![Open::new(Inbox(account), token)]
    );
}

#[test]
fn a_mailto_link_is_an_ask_and_takes_the_token_when_first() {
    let token = ActivationToken::new("t");
    let uris = ["mailto:a@example.test?subject=hi".to_owned()];
    let want = Mailto::parse(&uris[0]).expect("a link");
    assert_eq!(opens_of(&uris, token.clone()), vec![Open::new(want, token)]);
}

#[test]
fn an_empty_token_is_no_token() {
    assert_eq!(ActivationToken::new(""), None);
    let token = ActivationToken::new("abc").expect("a token");
    assert_eq!(token.into_string(), "abc");
}

#[test]
fn the_token_goes_to_the_first_ask_only() {
    let (one, two) = (
        ThreadId::from_uuid(uuid::Uuid::from_u128(1)),
        ThreadId::from_uuid(uuid::Uuid::from_u128(2)),
    );
    let token = ActivationToken::new("t");
    let uris = [
        Thread(one).uri(),
        "mailo:inbox".to_owned(),
        Thread(two).uri(),
    ];
    assert_eq!(
        opens_of(&uris, token.clone()),
        vec![
            Open::new(Thread(one), token.clone()),
            Open::new(Thread(two), None),
        ]
    );
    // Nothing of ours asked: raise the window, with the token.
    assert_eq!(
        opens_of(&["mailo:inbox".to_owned()], token.clone()),
        vec![Open::new(Raise, token)]
    );
    assert_eq!(opens_of(&[], None), vec![Open::new(Raise, None)]);
}
