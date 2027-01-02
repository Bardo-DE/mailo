//! What is done to a conversation from the command line: filing it, marking it, labelling it,
//! being reminded of it. The acts are [`mail_core::act`]'s, the window's too; this names what
//! they are done to and says what was done.

use super::remedy;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use mail_core::Store;
use mail_core::error::CoreError;
use mail_domain::{
    AccountId, FollowUp, Hue, LabelId, Membership, Mute, On, Op, ReadState, Star, ThreadId,
    ThreadSummary,
};
use mail_logic::act::Refused;
use mail_logic::erase::Delete;
use mail_logic::when::{HourCycle, Stamp, stamp};

/// The conversations a command is given, one or more.
#[derive(Debug, Clone, PartialEq, Eq, clap::Args)]
pub struct Threads {
    /// Their ids, as `list` prints them
    #[arg(required = true, value_name = "THREAD")]
    pub threads: Vec<ThreadId>,
}

/// `mailo label …`.
#[derive(Debug, Clone, PartialEq, Eq, clap::Subcommand)]
pub enum LabelCommand {
    /// The labels of every account
    List,
    /// Make a label
    New {
        /// The account's address
        account: String,
        name: String,
    },
    /// Put a label on conversations
    Add {
        name: String,
        #[command(flatten)]
        on: Threads,
    },
    /// Call a label by another name, keeping its conversations, colour and rules
    Rename {
        name: String,
        to: String,
        /// The account's address, when more than one has the label
        #[arg(long)]
        account: Option<String>,
    },
    /// Delete a label; no mail is deleted
    Delete {
        name: String,
        /// The account's address, when more than one has the label
        #[arg(long)]
        account: Option<String>,
        /// Delete without being asked again
        #[arg(long)]
        yes: bool,
    },
    /// Take a label off conversations
    Remove {
        name: String,
        #[command(flatten)]
        on: Threads,
    },
}

/// A flag's colour, or no flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum FlagColour {
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Purple,
    Gray,
    /// Take the flag off.
    None,
}

impl FlagColour {
    fn op(self) -> Op {
        match self {
            FlagColour::Red => Op::Flag(Hue::Red),
            FlagColour::Orange => Op::Flag(Hue::Orange),
            FlagColour::Yellow => Op::Flag(Hue::Yellow),
            FlagColour::Green => Op::Flag(Hue::Green),
            FlagColour::Blue => Op::Flag(Hue::Blue),
            FlagColour::Purple => Op::Flag(Hue::Purple),
            FlagColour::Gray => Op::Flag(Hue::Gray),
            FlagColour::None => Op::SetStar(Star::Unstarred),
        }
    }
}

/// An act that takes nothing but the conversations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Plain {
    Archive,
    Trash,
    Restore,
    Spam,
    Read,
    Unread,
    Star,
    Unstar,
    Mute,
    Unmute,
}

impl Plain {
    fn op(self) -> Op {
        match self {
            Plain::Archive => Op::Archive,
            Plain::Trash => Op::Trash,
            Plain::Restore => Op::Restore,
            Plain::Spam => Op::Spam,
            Plain::Read => Op::SetRead(ReadState::Read),
            Plain::Unread => Op::SetRead(ReadState::Unread),
            Plain::Star => Op::SetStar(Star::Starred),
            Plain::Unstar => Op::SetStar(Star::Unstarred),
            Plain::Mute => Op::SetMute(Mute::Muted),
            Plain::Unmute => Op::SetMute(Mute::Unmuted),
        }
    }

    fn done(self) -> &'static str {
        match self {
            Plain::Archive => "archived",
            Plain::Trash => "moved to Trash",
            Plain::Restore => "back in the inbox",
            Plain::Spam => "moved to Spam",
            Plain::Read => "marked read",
            Plain::Unread => "marked unread",
            Plain::Star => "starred",
            Plain::Unstar => "star taken off",
            Plain::Mute => "muted: new mail in it stays out of the inbox",
            Plain::Unmute => "unmuted",
        }
    }
}

/// What an act is done with: the store, what the person chose Delete to mean, and when.
#[derive(Debug, Clone, Copy)]
pub(super) struct Doing<'a> {
    pub store: &'a Store,
    pub delete: Delete,
    pub now: Timestamp,
}

/// Do `act` to each of `on`, in order: one that is so already is left alone, and one it is not for
/// is refused.
pub(super) async fn plain(doing: Doing<'_>, act: Plain, on: &Threads) -> Result<String, String> {
    each(doing, on, act.done(), async |_| Ok(act.op())).await
}

/// `mailo flag`.
pub(super) async fn flag(
    doing: Doing<'_>,
    colour: FlagColour,
    on: &Threads,
) -> Result<String, String> {
    let done = match colour {
        FlagColour::None => "flag taken off",
        _ => "flagged",
    };
    each(doing, on, done, async |_| Ok(colour.op())).await
}

/// `mailo move`: out of the inbox and into the folder, or label, called `name`.
pub(super) async fn move_to(doing: Doing<'_>, name: &str, on: &Threads) -> Result<String, String> {
    each(doing, on, &format!("moved to {name}"), async |summary| {
        let label = place_named(doing.store, &summary.account, name).await?;
        Ok(Op::File(label))
    })
    .await
}

/// `mailo copy`: into the folder, or label, called `name`, and where it was too.
pub(super) async fn copy_to(doing: Doing<'_>, name: &str, on: &Threads) -> Result<String, String> {
    each(doing, on, &format!("copied to {name}"), async |summary| {
        let label = place_named(doing.store, &summary.account, name).await?;
        Ok(Op::Copy(label))
    })
    .await
}

/// `mailo label …`.
pub(super) async fn labels(doing: Doing<'_>, command: &LabelCommand) -> Result<String, String> {
    let store = doing.store;
    match command {
        LabelCommand::List => {
            let mut read = store.read().await.map_err(remedy::error)?;
            let accounts = mail_core::query::known_accounts(&mut read).await;
            drop(read);
            let mut out = String::new();
            for (address, account) in accounts {
                let labels = mail_core::rules::manage::labels(store, account).await;
                if labels.is_empty() {
                    continue;
                }
                putln!(out, "{address}");
                for (name, _) in labels {
                    putln!(out, "  {name}");
                }
            }
            if out.is_empty() {
                out.push_str("no labels. Make one with: mailo label new <account> <name>\n");
            }
            Ok(out)
        }
        LabelCommand::New { account, name } => {
            let id = super::account_named(store, account).await?;
            let mut write = store.write().await.map_err(remedy::error)?;
            mail_core::query::create_label(&mut write, &id, name.trim())
                .await
                .map_err(remedy::error)?;
            write.commit().await.map_err(remedy::error)?;
            Ok(format!("made label {name:?} on {account}\n"))
        }
        LabelCommand::Rename { name, to, account } => {
            let (id, address) = the_label(store, name, account.as_deref()).await?;
            let accounts = super::accounts_of(store)
                .await
                .ok_or_else(|| "the accounts could not be read".to_owned())?;
            mail_core::label::rename(store, &accounts, id, to, doing.now)
                .await
                .map_err(|why| refused(&why, name))?;
            Ok(format!("renamed label {name:?} to {to:?} on {address}\n"))
        }
        LabelCommand::Delete { name, account, yes } => {
            let (id, address) = the_label(store, name, account.as_deref()).await?;
            if !*yes {
                let carried = mail_core::label::carried(store, id)
                    .await
                    .map_err(|why| refused(&why, name))?;
                let mut said = format!(
                    "{name:?} on {address} is on {} conversation(s), none of which are deleted",
                    carried.conversations
                );
                if carried.rules > 0 {
                    said.push_str(&format!(
                        "; {} rule(s) put it on mail and will make it again",
                        carried.rules
                    ));
                }
                return Err(format!("{said}; run it again with --yes"));
            }
            mail_core::label::delete(store, id, doing.now)
                .await
                .map_err(|why| refused(&why, name))?;
            Ok(format!("deleted label {name:?} on {address}\n"))
        }
        LabelCommand::Add { name, on } => {
            each(doing, on, &format!("labelled {name}"), async |summary| {
                let label = label_named(doing.store, &summary.account, name).await?;
                Ok(Op::Label(label, Membership::In))
            })
            .await
        }
        LabelCommand::Remove { name, on } => {
            each(
                doing,
                on,
                &format!("label {name} taken off"),
                async |summary| {
                    let label = label_named(doing.store, &summary.account, name).await?;
                    Ok(Op::Label(label, Membership::Out))
                },
            )
            .await
        }
    }
}

/// `mailo remind`: come back at the time `when` names unless somebody answers, or `off`.
pub(super) async fn remind(
    doing: Doing<'_>,
    thread: ThreadId,
    when: &str,
    clock: HourCycle,
) -> Result<String, String> {
    let now = doing.now;
    let zone = TimeZone::system();
    let (op, done) = if when.eq_ignore_ascii_case("off") {
        (
            Op::SetFollowUp(FollowUp::Inactive),
            "no reminder".to_owned(),
        )
    } else {
        let at = mail_logic::snooze::snooze_until(when, now, &zone)
            .map_err(|why| remedy::error(CoreError::from(why)))?;
        if at <= now {
            return Err(format!(
                "{} has passed",
                stamp(at, &zone, Stamp::Full, clock)
            ));
        }
        (
            mail_logic::follow_up::remind(at, now),
            format!(
                "comes back {} unless somebody answers",
                stamp(at, &zone, Stamp::Full, clock)
            ),
        )
    };
    let on = Threads {
        threads: vec![thread],
    };
    each(doing, &on, &done, async |_| Ok(op.clone())).await
}

/// `mailo erase`: delete for good what the conversations hold in Trash or Spam.
pub(super) async fn erase(
    store: &Store,
    on: &Threads,
    consent: super::Consent,
) -> Result<String, String> {
    if consent == super::Consent::Ask {
        return Err(
            "this deletes what these conversations hold in Trash or Spam, here and on the \
             server, and cannot be taken back; run it again with --yes"
                .to_owned(),
        );
    }
    let mut out = String::new();
    for thread in &on.threads {
        let gone = async {
            let summary = summary_of(store, *thread).await?;
            let mut write = store.write().await.map_err(remedy::error)?;
            let gone = mail_core::act::destroy(&mut write, On::Conversation(*thread))
                .await
                .map_err(remedy::error)?;
            write.commit().await.map_err(remedy::error)?;
            Ok::<_, String>((summary, gone.len()))
        }
        .await;
        let (summary, messages) = gone.map_err(|why| after(&out, *thread, &why))?;
        putln!(
            out,
            "deleted {messages} message(s) for good: {}",
            mail_domain::subject_or_none(&summary.subject)
        );
    }
    Ok(out)
}

/// Do to each conversation the op `op` gives for it, and say `done` of each that changed, or that
/// it was so already. It stops at the first that cannot be done; the ones before it are
/// done, and said.
async fn each(
    doing: Doing<'_>,
    on: &Threads,
    done: &str,
    op: impl AsyncFn(&ThreadSummary) -> Result<Op, String>,
) -> Result<String, String> {
    let mut out = String::new();
    for thread in &on.threads {
        let changed = async {
            let Doing { store, delete, now } = doing;
            let summary = summary_of(store, *thread).await?;
            let on = On::Conversation(*thread);
            match mail_core::act::perform(store, on, op(&summary).await?, delete, now).await {
                Ok(_) => Ok::<_, String>((summary, true)),
                Err(CoreError::Act(Refused::Already)) => Ok((summary, false)),
                Err(why) => Err(remedy::error(why)),
            }
        }
        .await;
        let (summary, changed) = changed.map_err(|why| after(&out, *thread, &why))?;
        putln!(
            out,
            "{}{done}: {}",
            if changed { "" } else { "already " },
            mail_domain::subject_or_none(&summary.subject)
        );
    }
    Ok(out)
}

/// Why `thread` stopped a command, under what it had done by then.
fn after(done: &str, thread: ThreadId, why: &str) -> String {
    format!("{done}{thread}: {why}")
}

/// The conversation `thread`, or that there is none.
async fn summary_of(store: &Store, thread: ThreadId) -> Result<ThreadSummary, String> {
    let mut read = store.read().await.map_err(remedy::error)?;
    mail_core::read::summary(&mut read, thread)
        .await
        .map_err(remedy::error)?
        .ok_or_else(|| "there is no conversation of that id".to_owned())
}

/// What moving to `name` files under: the folder of `account` at that path, which need not have
/// been moved to before, or else its label of that name.
async fn place_named(store: &Store, account: &AccountId, name: &str) -> Result<LabelId, String> {
    let mut write = store.write().await.map_err(remedy::error)?;
    let folders = mail_core::folder::destinations(&mut write, account)
        .await
        .map_err(remedy::error)?;
    let folder = folders
        .iter()
        .find(|folder| folder.path == name)
        .or_else(|| {
            folders
                .iter()
                .find(|folder| folder.path.to_lowercase() == name.to_lowercase())
        });
    let Some(folder) = folder else {
        drop(write);
        return label_named(store, account, name).await;
    };
    let label = mail_core::folder::label_of(&mut write, account, &folder.path, Timestamp::now())
        .await
        .map_err(remedy::error)?;
    write.commit().await.map_err(remedy::error)?;
    Ok(label)
}

/// The one label called `name`, and its account's address: of `account` when it is given.
async fn the_label(
    store: &Store,
    name: &str,
    account: Option<&str>,
) -> Result<(LabelId, String), String> {
    let mut read = store.read().await.map_err(remedy::error)?;
    let accounts = mail_core::query::known_accounts(&mut read).await;
    drop(read);
    let mut found = Vec::new();
    for (address, id) in accounts {
        if account.is_some_and(|wanted| !wanted.eq_ignore_ascii_case(&address)) {
            continue;
        }
        if let Ok(label) = label_named(store, &id, name).await {
            found.push((label, address));
        }
    }
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => Err(format!(
            "there is no label {name:?}; `mailo label list` shows them"
        )),
        _ => Err(format!(
            "more than one account has a label {name:?}; say which with --account"
        )),
    }
}

fn refused(why: &mail_core::label::Refusal, name: &str) -> String {
    use mail_core::label::Refusal;
    match why {
        Refusal::Unknown => format!("there is no label {name:?}"),
        Refusal::Blank => "a label needs a name".to_owned(),
        Refusal::Taken(other) => format!("the account already has a label {other:?}"),
        Refusal::IsFolder(path) => format!(
            "{path:?} is also a folder on the server; delete it in your webmail, which keeps the mail"
        ),
        Refusal::Folder(why) => format!("the folder could not be renamed: {why}"),
        Refusal::Store(why) => format!("nothing was changed: {why}"),
    }
}

/// The label of `account` called `name`, whatever its case.
async fn label_named(store: &Store, account: &AccountId, name: &str) -> Result<LabelId, String> {
    let labels = mail_core::rules::manage::labels(store, account.clone()).await;
    labels
        .iter()
        .find(|(had, _)| had == name)
        .or_else(|| {
            labels
                .iter()
                .find(|(had, _)| had.to_lowercase() == name.to_lowercase())
        })
        .map(|(_, id)| *id)
        .ok_or_else(|| {
            format!(
                "its account has no folder or label {name:?}; `mailo folder list` and `mailo label \
                 list` show them, and `mailo label new <account> {name:?}` makes a label"
            )
        })
}
