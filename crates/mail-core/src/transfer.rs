//! What Import and Export do, as functions of a store and a path.
//!
//! The work itself is [`crate::import`] and [`crate::export`], the same functions `mailo import`
//! and `mailo export` run. This is what a front end asks while a person is still choosing: what a
//! typed path holds ([`look`]), where imported mail can go ([`upload_folders`]), what an export
//! would name its file ([`suggested`]) and how many messages a search means ([`selection_size`]).
//! Every answer is a value; the front end words it.

use mail_logic::transfer::{IoCause, Refusal, Upload};

use crate::error::CoreError;
use crate::error::Logged;
use crate::export;
use crate::formats::Writer;
use crate::import::{self, Source};
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_logic::transfer::{Destination, Imported};
use mail_store::{Reads, Store, account, folder};
use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// A typed path, with a leading `~` meaning `home`. Surrounding space is not part of a name
/// anybody types on purpose, so it is dropped.
pub fn expand(typed: &str, home: Option<&OsStr>) -> PathBuf {
    let typed = typed.trim();
    match (typed, home) {
        ("~", Some(home)) => PathBuf::from(home),
        // `~/`, and on Windows `~\` too: whatever this platform takes as a separator.
        (_, Some(home))
            if typed.starts_with('~') && typed[1..].starts_with(std::path::is_separator) =>
        {
            PathBuf::from(home).join(&typed[2..])
        }
        _ => PathBuf::from(typed),
    }
}

/// [`expand`] against this user's home directory.
pub fn expand_here(typed: &str) -> PathBuf {
    expand(
        typed,
        crate::config::home_dir().as_deref().map(Path::as_os_str),
    )
}

/// What a typed path holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seen {
    /// Nothing typed yet.
    Blank,
    /// Mail that can be imported: which kind, and how many messages.
    Mail {
        source: Source,
        count: usize,
    },
    Refused(Refusal),
}

/// Look at `path` the way an import will read it, and count what is there.
///
/// Blocking and as slow as reading the source: an mbox is read to its end to count it.
pub fn look(path: &Path) -> Seen {
    if path.as_os_str().is_empty() {
        return Seen::Blank;
    }
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == ErrorKind::NotFound => return Seen::Refused(Refusal::NothingThere),
        Err(e) => return Seen::Refused(Refusal::CannotReach(IoCause::of(&e))),
    };
    if meta.is_file() {
        if let Err(e) = std::fs::File::open(path) {
            return Seen::Refused(Refusal::CannotOpen(IoCause::of(&e)));
        }
        if meta.len() == 0 {
            return Seen::Refused(Refusal::Empty);
        }
    }
    let source = match import::detect(path) {
        Ok(source) => source,
        Err(why) => return Seen::Refused(Refusal::Unreadable(why.to_string())),
    };
    match source.items() {
        Ok(items) => Seen::Mail {
            count: items.count(),
            source,
        },
        Err(why) => Seen::Refused(Refusal::Unreadable(why.to_string())),
    }
}

/// Every folder imported mail can be uploaded into: each IMAP account's folders as the store lists
/// them, accounts oldest first. POP3 has no folders to upload into, and local folders are a place
/// to import into, not an account to upload to. A plan that does not read is taken for IMAP, as
/// the window takes it, so its tile still has folders to name.
pub async fn upload_folders(reads: &mut impl Reads) -> Vec<Upload> {
    let accounts: Vec<_> = account::list(reads)
        .await
        .or_log_default("the accounts could not be read")
        .into_iter()
        .filter(|account| account.plan.incoming.caps().writes_mailboxes)
        .collect();
    let mut uploads = Vec::new();
    for account in accounts {
        let mut folders: Vec<String> = folder::list(reads, &account.id)
            .await
            .or_log_default("an account's folders could not be read")
            .into_iter()
            .map(|stored| stored.folder.path)
            .collect();
        folders.sort();
        uploads.extend(folders.into_iter().map(|folder| Upload {
            account: account.id.clone(),
            address: account.plan.address.clone(),
            folder,
        }));
    }
    uploads
}

/// Import `source` into `into`: kept in local folders, or queued for a folder's upload. Returns
/// what was imported, and the account whose outbox now holds uploads, if any.
///
/// Nothing leaves here; sending the uploads is a sync's.
pub async fn import_into(
    store: &Store,
    accounts: &mail_logic::accounts::Accounts,
    source: &Source,
    into: &Destination,
    now: Timestamp,
    progress: &mut (dyn FnMut(&Imported) + Send),
) -> Result<(Imported, Option<AccountId>), CoreError> {
    match into {
        Destination::Local => Ok((
            import::into_local(store, source, now, progress).await?,
            None,
        )),
        Destination::Mailbox { account, folder } => {
            let (queued, total) =
                import::queue_uploads(store, accounts, account, folder, source, now, progress)
                    .await?;
            Ok((total, Some(queued)))
        }
    }
}

/// A name for the export in `dir` that nothing uses yet, from the query and the format:
/// `mailo-inbox.mbox`, `mailo-inbox` for a Maildir, `mailo-inbox-eml` for a directory of files.
pub fn suggested(dir: &Path, query: &str, writer: &dyn Writer) -> PathBuf {
    crate::attach::free_path(dir, &writer.suggested(&slug(query)))
}

/// The query as a file name: letters and digits, the rest one dash, at most forty characters.
fn slug(query: &str) -> String {
    let mut out = String::new();
    for ch in query.trim().chars().flat_map(char::to_lowercase) {
        if ch.is_alphanumeric() {
            out.push(ch);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
        if out.chars().count() >= 40 {
            break;
        }
    }
    let out = out.trim_end_matches('-');
    if out.is_empty() {
        "mail".to_owned()
    } else {
        out.to_owned()
    }
}

/// How many messages of the accounts in `scope` `what` means, or why it means none.
pub async fn selection_size(
    store: &Store,
    scope: &mail_logic::scope::Scope,
    what: &export::What,
    now: Timestamp,
) -> Result<usize, CoreError> {
    Ok(export::select(store, scope, what, now).await?.len())
}

/// What to do about a file that could not be created, where the name is what was wrong.
fn another_name(source: &std::io::Error) -> &'static str {
    match source.kind() {
        std::io::ErrorKind::AlreadyExists => "; choose a name that does not exist yet",
        _ => "",
    }
}

/// Why mail could not be exported or imported as asked.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TransferError {
    #[error("say which messages: a search, or inbox, sent, all…")]
    NoSelection,
    /// An export would not create the file it was told to write.
    #[error("{}: {source}{}", .path.display(), another_name(.source))]
    NotCreated {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(
        "{} is a directory but not a Maildir (it has no cur, new or tmp inside), Apple Mail's \
         mailboxes, a Thunderbird profile or a folder of .eml files",
        .0.display()
    )]
    NotMailFolder(PathBuf),
    #[error("{} is not an Apple Mail message: it does not begin with its length", .0.display())]
    NotEmlx(PathBuf),
    /// A folder being imported could not be listed.
    #[error("cannot list the folder {folder} ({}): {source}", .path.display())]
    FolderUnlisted {
        folder: String,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// The mbox file at `path` could not be read through.
    #[error("{}: {source}", .path.display())]
    Mbox {
        path: PathBuf,
        #[source]
        source: mail_domain::archive::mbox::MboxError,
    },
    /// The account has no folder of that name to upload into.
    #[error("{address} has no folder called {folder:?}")]
    NoFolder { address: String, folder: String },
}

impl TransferError {
    /// The step that mends this failure, when there is one: the front end words it.
    pub fn remedy(&self) -> Option<mail_logic::remedy::Remedy> {
        match self {
            TransferError::NoFolder { address, folder } => {
                Some(mail_logic::remedy::Remedy::Folders {
                    address: address.clone(),
                    folder: folder.clone(),
                })
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::{EmlWriter, MaildirWriter, usual};
    use crate::import::Maildir;
    use crate::support_tests::now;
    use mail_domain::id::new_account_id;
    use mail_domain::{AccountPlan, presets};

    #[test]
    fn a_typed_path_starts_at_home_with_a_tilde() {
        let home = Some(OsStr::new("/home/ann"));
        const CASES: &[(&str, &str)] = &[
            ("~", "/home/ann"),
            (
                "~/Downloads/All mail.mbox",
                "/home/ann/Downloads/All mail.mbox",
            ),
            ("  ~/Mail  ", "/home/ann/Mail"),
            ("/srv/mail", "/srv/mail"),
            ("~bob/Mail", "~bob/Mail"),
        ];
        for (typed, wanted) in CASES {
            assert_eq!(expand(typed, home), PathBuf::from(wanted), "{typed:?}");
        }
        assert_eq!(expand("~/Mail", None), PathBuf::from("~/Mail"));
        // Windows takes either slash as a separator, so a typed `~\` is home there too.
        #[cfg(windows)]
        assert_eq!(expand("~\\Mail", home), PathBuf::from("/home/ann/Mail"));
    }

    #[test]
    fn an_export_is_never_written_over_an_existing_file() {
        let out = tempfile::tempdir().unwrap();
        let first = suggested(out.path(), "from:dana has:attachment", usual());
        assert_eq!(
            first,
            out.path().join("mailo-from-dana-has-attachment.mbox")
        );
        std::fs::write(&first, b"someone's archive").unwrap();
        let second = suggested(out.path(), "from:dana has:attachment", usual());
        assert_eq!(
            second,
            out.path().join("mailo-from-dana-has-attachment (2).mbox")
        );
        std::fs::create_dir(out.path().join("mailo-inbox")).unwrap();
        assert_eq!(
            suggested(out.path(), "inbox", &MaildirWriter),
            out.path().join("mailo-inbox (2)")
        );
        assert_eq!(
            suggested(out.path(), "  ", &EmlWriter),
            out.path().join("mailo-mail-eml")
        );
    }

    #[test]
    fn what_cannot_be_read_is_refused_by_kind() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(look(Path::new("")), Seen::Blank);
        assert_eq!(
            look(&dir.path().join("nowhere.mbox")),
            Seen::Refused(Refusal::NothingThere)
        );
        let empty = dir.path().join("empty.eml");
        std::fs::write(&empty, b"").unwrap();
        assert_eq!(look(&empty), Seen::Refused(Refusal::Empty));
        let plain_dir = dir.path().join("Photos");
        std::fs::create_dir(&plain_dir).unwrap();
        let Seen::Refused(Refusal::Unreadable(why)) = look(&plain_dir) else {
            panic!("a plain directory was taken for mail");
        };
        assert!(why.contains("not a Maildir"), "{why}");
    }

    #[test]
    fn mail_is_counted_where_it_lies() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Mail");
        for sub in ["cur", "new", "tmp"] {
            std::fs::create_dir_all(root.join(sub)).unwrap();
        }
        for (n, id) in ["one", "two"].into_iter().enumerate() {
            std::fs::write(
                root.join(format!("new/1699363{n}.M1P1Q1.host")),
                format!(
                    "Message-ID: <{id}@example.test>\nFrom: a@example.test\nTo: b@example.test\n\
                     Subject: {id}\nDate: Tue, 07 Nov 2023 13:20:51 +0000\n\nbody\n"
                ),
            )
            .unwrap();
        }
        assert_eq!(
            look(&root),
            Seen::Mail {
                source: Source::new(&Maildir, root.clone()),
                count: 2
            }
        );
    }

    #[tokio::test]
    async fn imported_mail_can_go_to_an_imap_accounts_folders_and_not_a_pop3_accounts() {
        let (_dir, store) = mail_store::testing::open().await;
        let add = async |id: &AccountId, plan: &AccountPlan| {
            let mut write = store.write().await.unwrap();
            mail_store::account::put(
                &mut write,
                &mail_store::account::NewAccount {
                    id,
                    plan,
                    caps: None,
                    at: now(),
                },
            )
            .await
            .unwrap();
            write.commit().await.unwrap();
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
            &imap,
            &presets::manual("me@nowhere.example", &manual, now()).plan,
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
            &new_account_id(),
            &presets::manual_pop3("pop@nowhere.example", &pop).plan,
        )
        .await;
        mail_store::testing::folders(&store, &imap, &["INBOX", "Archive/2023"]).await;
        let upload = |path: &str| Upload {
            account: imap.clone(),
            address: "me@nowhere.example".to_owned(),
            folder: path.to_owned(),
        };
        let wanted = vec![upload("Archive/2023"), upload("INBOX")];
        let uploads = async || {
            let mut read = store.read().await.unwrap();
            upload_folders(&mut read).await
        };
        assert_eq!(uploads().await, wanted);
        // Local folders are somewhere to import into, never an account to upload to.
        crate::account::local(&store, now()).await.unwrap();
        assert_eq!(uploads().await, wanted);
    }
}
