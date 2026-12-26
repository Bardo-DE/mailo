//! The sheets' functions against real files in a temporary directory and a real store: what a
//! path is said to hold, an import into local folders, an export in each format read back, and
//! local folders kept away from everything that talks to a server.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use mail_core::client::testing::{Store, seed};
use mail_domain::AccountId;
use mail_domain::archive::maildir::INFO;
use mail_domain::id::new_account_id;
use mail_domain::*;

use mail_core::client::export::Target;
use mail_core::client::formats::writers;
use mail_core::client::import::Source;
use mail_core::client::testing::core::formats::Archive;
use mail_core::client::testing::core::import::{AppleMail, Eml, Emlx, Maildir, Mbox, Thunderbird};
use mail_ui_kit::files::work::{
    self, Counted, Dest, Looked, export_now, import_now, look, prefill, suggested,
};
use mail_ui_kit::view::Shell;

fn now() -> jiff::Timestamp {
    jiff::Timestamp::from_second(1_700_000_000).unwrap()
}

async fn fresh_store() -> (Arc<Store>, tempfile::TempDir) {
    crate::ui::fixtures::empty().await
}

fn message(id: &str, subject: &str) -> String {
    format!(
        "Message-ID: <{id}@example.test>\nFrom: Ada <ada@example.test>\nTo: me@example.test\n\
         Subject: {subject}\nDate: Tue, 07 Nov 2023 13:20:51 +0000\n\nbody of {subject}\n"
    )
}

/// A Maildir of three: one new, one read and starred, one in a Maildir++ folder.
fn a_maildir(under: &Path) -> PathBuf {
    let root = under.join("Mail");
    for sub in ["cur", "new", "tmp", ".Receipts/cur", ".Receipts/new"] {
        std::fs::create_dir_all(root.join(sub)).unwrap();
    }
    let put = |at: PathBuf, text: String| std::fs::write(at, text).unwrap();
    put(
        root.join("new/1699363251.M1P1Q1.host"),
        message("one", "fresh"),
    );
    put(
        root.join(format!("cur/1699363252.M1P1Q2.host{INFO}2,FS")),
        message("two", "starred"),
    );
    put(
        root.join(format!(".Receipts/cur/1699363253.M1P1Q3.host{INFO}2,S")),
        message("three", "a receipt"),
    );
    root
}

/// An mbox of two, one of whose body lines begins `From `.
fn an_mbox(under: &Path) -> PathBuf {
    let path = under.join("Takeout.mbox");
    let text = format!(
        "From ada@example.test Tue Nov 07 13:20:51 2023\n{}\n>From here on, quoted.\n\n\
         From bob@example.test Wed Nov 08 09:00:00 2023\n{}\n",
        message("m1", "lunch"),
        message("m2", "Re: lunch")
    );
    std::fs::write(&path, text).unwrap();
    path
}

/// Every message the account holds, by subject.
async fn subjects(store: &Arc<Store>, account: AccountId) -> Vec<String> {
    let client = crate::ui::fixtures::client(store);
    let page = client
        .stored()
        .threads(
            &mail_ui_kit::space::Scope::All,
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
    for thread in &page.items {
        for id in client.stored().thread(thread.id).await.unwrap().messages {
            out.push(client.stored().message(id).await.unwrap().subject);
        }
    }
    out.sort();
    out
}

async fn the_local_account(store: &Store) -> AccountId {
    let local = mail_core::client::testing::core::sync::local_accounts(store).await;
    assert_eq!(local.len(), 1, "one local account: {local:?}");
    local[0].clone()
}

/// What the sheet says is at `path`, and the source it will read.
fn looked_mail(path: &Path) -> (Source, usize, String) {
    match look(path) {
        Looked::Mail {
            source,
            count,
            said,
        } => (source, count, said),
        other => panic!("{} was not mail: {other:?}", path.display()),
    }
}

#[tokio::test]
async fn a_maildir_is_counted_then_imported_into_local_folders() {
    let (store, dir) = fresh_store().await;
    let root = a_maildir(dir.path());
    let (source, count, said) = looked_mail(&root);
    assert_eq!(
        source,
        mail_core::client::testing::source(&Maildir, root.clone())
    );
    assert_eq!((count, said.as_str()), (3, "Maildir, 3 messages"));
    assert!(
        mail_core::client::testing::core::sync::local_accounts(&store)
            .await
            .is_empty()
    );

    let seen = Arc::new(Mutex::new(Vec::new()));
    let done = import_now(
        &crate::ui::fixtures::client(&store),
        &source,
        &Dest::Local,
        now(),
        {
            let seen = seen.clone();
            move |so_far| seen.lock().unwrap().push(so_far.read)
        },
    )
    .await
    .unwrap();
    assert_eq!((done.total.read, done.total.added), (3, 3));
    assert_eq!(
        done.said,
        "3 message(s) read; 3 kept in local folders; 0 already there"
    );
    assert_eq!(done.queued, None, "local mail waits for no upload");
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.last(), Some(&3), "progress reached the end: {seen:?}");
    let account = the_local_account(&store).await;
    assert_eq!(
        subjects(&store, account).await,
        vec!["a receipt", "fresh", "starred"]
    );
}

#[tokio::test]
async fn an_mbox_is_counted_then_imported_into_local_folders_once() {
    let (store, dir) = fresh_store().await;
    let path = an_mbox(dir.path());
    let (source, count, said) = looked_mail(&path);
    assert_eq!(
        source,
        mail_core::client::testing::source(&Mbox, path.clone())
    );
    assert_eq!((count, said.as_str()), (2, "mbox, 2 messages"));

    let done = import_now(
        &crate::ui::fixtures::client(&store),
        &source,
        &Dest::Local,
        now(),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(
        done.said,
        "2 message(s) read; 2 kept in local folders; 0 already there"
    );
    let account = the_local_account(&store).await;
    assert_eq!(
        subjects(&store, account.clone()).await,
        vec!["Re: lunch", "lunch"]
    );

    let again = import_now(
        &crate::ui::fixtures::client(&store),
        &source,
        &Dest::Local,
        now(),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(
        again.said,
        "2 message(s) read; 0 kept in local folders; 2 already there"
    );
    assert_eq!(subjects(&store, account).await.len(), 2);
}

#[tokio::test]
async fn a_place_exports_in_each_format_and_reads_back_as_as_many_messages() {
    let built = crate::ui::fixtures::work().await;
    let out = tempfile::tempdir().unwrap();
    let chosen = mail_core::client::testing::core::export::select(
        &built.store,
        &mail_ui_kit::space::Scope::All,
        &mail_core::client::export::What::Words("inbox".to_owned()),
        now(),
    )
    .await
    .unwrap();
    assert!(!chosen.is_empty(), "the fixture's inbox has mail");
    assert_eq!(
        work::counted(
            &crate::ui::fixtures::client(&built.store),
            &mail_ui_kit::space::Scope::All,
            &mail_core::client::export::What::Words("inbox".to_owned()),
            now()
        )
        .await,
        Counted::Some(chosen.len())
    );
    for format in writers() {
        let path = suggested(out.path(), "inbox", format);
        assert!(!path.exists());
        let (done, said) = export_now(
            &crate::ui::fixtures::client(&built.store),
            &mail_ui_kit::space::Scope::All,
            &mail_core::client::export::What::Words("inbox".to_owned()),
            &Target::new(format, path.clone()),
            now(),
            |_| {},
        )
        .await
        .unwrap_or_else(|why| panic!("{format:?}: {why}"));
        assert!(
            path.exists(),
            "{format:?} wrote nothing at {}",
            path.display()
        );
        assert_eq!(format.slug() == "mbox", path.is_file(), "{format:?}");
        assert_eq!(
            done.written + done.absent + done.partial,
            chosen.len(),
            "{format:?}"
        );
        assert!(done.written > 0, "{format:?}: {said}");
        assert!(
            said.contains(" written to ") && said.starts_with(&format!("{} message", done.written)),
            "{format:?}: {said}"
        );

        let (again, _kept) = fresh_store().await;
        // A directory of loose files is imported one at a time; the directory as a whole is
        // not a Maildir.
        if format.slug() == "eml" {
            let mut read = 0;
            for file in std::fs::read_dir(&path).unwrap() {
                let (source, _, _) = looked_mail(&file.unwrap().path());
                read += import_now(
                    &crate::ui::fixtures::client(&again),
                    &source,
                    &Dest::Local,
                    now(),
                    |_| {},
                )
                .await
                .unwrap()
                .total
                .read;
            }
            assert_eq!(read, done.written, "{format:?}");
            continue;
        }
        let source = looked_mail(&path).0;
        let back = import_now(
            &crate::ui::fixtures::client(&again),
            &source,
            &Dest::Local,
            now(),
            |_| {},
        )
        .await
        .unwrap();
        assert_eq!(back.total.read, done.written, "{format:?}");
        assert_eq!(back.total.added, done.written, "{format:?}");
    }
}

#[test]
fn what_cannot_be_read_is_said_in_words() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("nowhere.mbox");
    assert_eq!(
        look(&missing),
        Looked::Refused(format!("Nothing at {}.", missing.display()))
    );

    let plain_dir = dir.path().join("Photos");
    std::fs::create_dir(&plain_dir).unwrap();
    let Looked::Refused(why) = look(&plain_dir) else {
        panic!("a plain directory was taken for mail");
    };
    assert!(why.contains("not a Maildir"), "{why}");
    assert!(why.ends_with('.') && !why.contains("os error"), "{why}");

    let empty = dir.path().join("empty.eml");
    std::fs::write(&empty, b"").unwrap();
    assert_eq!(
        look(&empty),
        Looked::Refused(format!("{} has no mail in it.", empty.display()))
    );

    assert_eq!(look(Path::new("")), Looked::Blank);

    // Unix mode bits make a file nobody may read; Windows has none to set.
    #[cfg(unix)]
    {
        let locked = dir.path().join("locked.mbox");
        std::fs::write(&locked, message("x", "x")).unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        // A superuser reads it anyway, and then there is nothing to refuse.
        if std::fs::File::open(&locked).is_ok() {
            return;
        }
        assert_eq!(
            look(&locked),
            Looked::Refused(format!(
                "Can’t open {}: you don’t have permission to read it.",
                locked.display()
            ))
        );
    }
}

#[test]
fn a_path_at_home_is_shown_with_a_tilde() {
    let home = Some(std::ffi::OsStr::new("/home/ann"));
    const SHOWN: &[(&str, &str)] = &[
        (
            "/home/ann/Downloads",
            if cfg!(windows) {
                "~\\Downloads"
            } else {
                "~/Downloads"
            },
        ),
        ("/home/ann", "~"),
        ("/home/ann2/Downloads", "/home/ann2/Downloads"),
    ];
    for (path, wanted) in SHOWN {
        assert_eq!(
            mail_ui_kit::files::tilde(Path::new(path), home),
            *wanted,
            "{path:?}"
        );
    }
}

#[test]
fn counts_are_read_with_their_thousands_apart() {
    const CASES: &[(usize, &str)] = &[
        (0, "0 messages"),
        (1, "1 message"),
        (999, "999 messages"),
        (1204, "1\u{a0}204 messages"),
        (1_204_000, "1\u{a0}204\u{a0}000 messages"),
    ];
    for (count, wanted) in CASES {
        assert_eq!(work::messages(*count), *wanted, "{count}");
    }
}

#[tokio::test]
async fn the_export_opens_on_the_search_or_the_place_being_shown() {
    let mut shell = Shell::default();
    let place =
        |shell: &Shell| mail_ui_kit::view::place_name(&shell.places[shell.selected]).to_owned();
    assert_eq!(place(&shell), "Inbox");
    assert_eq!(prefill(&shell), "inbox");
    for (name, wanted) in [
        ("Starred", "is:starred"),
        ("Pinned", "is:pinned"),
        ("Archive", "archive"),
        ("Sent", "sent"),
        ("Trash", "trash"),
    ] {
        let index = shell
            .places
            .iter()
            .position(|one| mail_ui_kit::view::place_name(one) == name)
            .unwrap_or_else(|| panic!("no place {name}"));
        shell.select(index);
        assert_eq!(prefill(&shell), wanted, "{name}");
    }
    // A folder is exported as itself, held to the quick filter while one narrows it.
    assert_eq!(work::listed_shown(&shell), None, "its words mean it");
    let folder = mail_domain::MailboxRef {
        account: new_account_id(),
        path: "Projects".to_owned(),
    };
    let filter = mail_ui_kit::view::folder_filter(&folder);
    shell.places.push(mail_ui_kit::view::Place {
        id: mail_ui_kit::view::PlaceId::Folder(folder),
        name: "Projects".to_owned(),
        source: mail_ui_kit::view::Source::Mail(filter),
        unread: None,
    });
    shell.select(shell.places.len() - 1);
    assert_eq!(prefill(&shell), "projects");
    let whole = work::listed_shown(&shell).expect("the folder");
    assert_eq!(whole, shell.whole_query(0).filter);
    shell.search = "is:unread".to_owned();
    assert_eq!(prefill(&shell), "projects", "the toggles are not a search");
    let unread = work::listed_shown(&shell).expect("the folder's unread");
    assert_eq!(unread, shell.query(0).filter);
    assert_ne!(unread, whole);
    shell.search = "from:dana has:attachment".to_owned();
    assert_eq!(prefill(&shell), "from:dana has:attachment");
    // What the field opens with means what the place lists.
    let built = crate::ui::fixtures::work().await;
    assert!(matches!(
        work::counted(&crate::ui::fixtures::client(&built.store), &mail_ui_kit::space::Scope::All, &mail_core::client::export::What::Words("is:kept".to_owned()), now()).await,
        Counted::Some(n) if n > 0
    ));
}

/// An empty store with one IMAP account whose folders are listed, and a POP3 account.
async fn with_folders() -> (Arc<Store>, tempfile::TempDir, AccountId) {
    let (store, dir) = fresh_store().await;
    let add = async |id: AccountId, plan: AccountPlan| {
        seed::add_planned(&store, &id, &plan, None).await;
    };
    let imap = new_account_id();
    let manual = presets::Manual {
        imap: mail_domain::Endpoint {
            host: "imap.nowhere.example".to_owned(),
            port: 993,
            tls: mail_domain::Tls::Implicit,
        },
        smtp: mail_domain::Endpoint {
            host: "smtp.nowhere.example".to_owned(),
            port: 465,
            tls: mail_domain::Tls::Implicit,
        },
        login: None,
    };
    add(
        imap.clone(),
        presets::manual("me@nowhere.example", &manual, now()).plan,
    )
    .await;
    let pop = presets::ManualPop3 {
        pop3: mail_domain::Endpoint {
            host: "pop.nowhere.example".to_owned(),
            port: 995,
            tls: mail_domain::Tls::Implicit,
        },
        smtp: mail_domain::Endpoint {
            host: "smtp.nowhere.example".to_owned(),
            port: 465,
            tls: mail_domain::Tls::Implicit,
        },
        login: None,
    };
    add(
        new_account_id(),
        presets::manual_pop3("pop@nowhere.example", &pop).plan,
    )
    .await;
    let folder = |path: &str| Folder {
        account: imap.clone(),
        path: path.to_owned(),
        delimiter: Some('/'),
        special: None,
        subscription: Subscription::Subscribed,
        holds: Holds::Mail,
    };
    crate::ui::fixtures::put_folders(&store, &imap, vec![folder("INBOX"), folder("Archive/2023")])
        .await;
    (store, dir, imap)
}

#[tokio::test]
async fn imported_mail_goes_to_local_folders_or_an_imap_accounts_folder() {
    let (store, _dir, imap) = with_folders().await;
    let folder = |path: &str| Dest::Folder {
        account: imap.clone(),
        address: "me@nowhere.example".to_owned(),
        folder: path.to_owned(),
    };
    let wanted = vec![Dest::Local, folder("Archive/2023"), folder("INBOX")];
    assert_eq!(
        work::destinations(&crate::ui::fixtures::client(&store)).await,
        wanted
    );
    // Local folders are somewhere to import into, never an account to upload to.
    mail_core::client::testing::core::account::local(&store, now())
        .await
        .unwrap();
    assert_eq!(
        work::destinations(&crate::ui::fixtures::client(&store)).await,
        wanted
    );
    let labels: Vec<String> = wanted.iter().map(Dest::label).collect();
    assert_eq!(
        labels,
        [
            "Local folders",
            "Archive/2023 on me@nowhere.example",
            "INBOX on me@nowhere.example"
        ]
    );
}

/// A Thunderbird profile is said to bring only what Thunderbird kept offline; Apple Mail and the
/// other sources are not.
#[test]
fn only_a_thunderbird_profile_is_said_to_bring_only_what_was_kept_offline() {
    let dir = PathBuf::from("profile");
    let thunderbird = work::described(
        &mail_core::client::testing::source(&Thunderbird, dir.clone()),
        3,
    );
    let offline = mail_ui_model::copy::status::source_note(Thunderbird.slug()).unwrap();
    assert!(thunderbird.contains(offline), "{thunderbird}");
    for other in [
        mail_core::client::testing::source(&AppleMail, dir.clone()),
        mail_core::client::testing::source(&Emlx, dir.clone()),
        mail_core::client::testing::source(&Mbox, dir.clone()),
        mail_core::client::testing::source(&Maildir, dir.clone()),
        mail_core::client::testing::source(&Eml, dir),
    ] {
        let said = work::described(&other, 3);
        assert!(!said.contains(offline), "{said}");
    }
}

#[test]
fn every_format_the_sheets_offer_has_its_own_words() {
    let kinds: Vec<_> = mail_core::client::testing::core::formats::ARCHIVES
        .iter()
        .map(|format| mail_ui_model::copy::status::source_kind(format.slug()))
        .collect();
    let makes: Vec<_> = writers()
        .map(|format| mail_ui_model::copy::status::export_makes(format.slug()))
        .collect();
    for words in [&kinds, &makes] {
        assert!(words.iter().all(|said| !said.is_empty()), "{words:?}");
        let mut unique = words.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), words.len(), "{words:?}");
    }
}
