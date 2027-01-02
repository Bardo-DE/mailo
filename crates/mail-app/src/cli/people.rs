//! `mailo vip`, `mailo block`, `mailo unblock`, `mailo phishing` and `mailo not-phishing`: whose mail matters, and whose is not wanted.

use super::remedy;
use mail_core::Store;
use mail_core::rules::block::{On, Unblocked};
use mail_domain::{PatternError, SenderPattern, ThreadId};
use mail_logic::rules::block::Blocked;
use mail_logic::vip::Mark;

/// `mailo vip …`.
#[derive(Debug, Clone, PartialEq, Eq, clap::Subcommand)]
pub enum VipCommand {
    /// Everyone marked
    List,
    /// Mark an address; `is:vip` finds their mail, and notifications can be theirs alone
    Add { address: String, name: Vec<String> },
    /// Take the mark off
    Remove { address: String },
}

/// Whose mail `mailo block` blocks: an address or `@domain`, or whoever wrote in a conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sender {
    Named(SenderPattern),
    Of(ThreadId),
}

impl std::str::FromStr for Sender {
    type Err = String;

    fn from_str(typed: &str) -> Result<Self, String> {
        if let Ok(thread) = typed.parse() {
            return Ok(Sender::Of(thread));
        }
        SenderPattern::parse(typed)
            .map(Sender::Named)
            .map_err(|why| match why {
                PatternError::PublicDomain(_) => why.to_string(),
                PatternError::Blank | PatternError::NotASender(_) => {
                    "it takes an address, an @domain, or a conversation's id".to_owned()
                }
            })
    }
}

pub(super) async fn vip(store: &Store, command: &VipCommand) -> Result<String, String> {
    match command {
        VipCommand::List => {
            let mut read = store.read().await.map_err(remedy::error)?;
            let vips = mail_core::vip::listed(&mut read)
                .await
                .map_err(remedy::error)?;
            if vips.is_empty() {
                return Ok("no VIPs. Mark one with: mailo vip add <address>\n".to_owned());
            }
            Ok(vips
                .iter()
                .map(|vip| {
                    let shown = super::contacts::shown(vip.name.as_deref(), &vip.address);
                    format!("{shown}\n")
                })
                .collect())
        }
        VipCommand::Add { address, name } => {
            let address: mail_domain::EmailAddress = address
                .trim()
                .parse()
                .map_err(|_| format!("{address:?} is not an address"))?;
            let name = Some(name.join(" ")).filter(|name| !name.trim().is_empty());
            mark(store, address.as_str(), name.as_deref(), Mark::Vip).await?;
            Ok(format!("{address} is a VIP\n"))
        }
        VipCommand::Remove { address } => {
            let mut read = store.read().await.map_err(remedy::error)?;
            let vips = mail_core::vip::listed(&mut read)
                .await
                .map_err(remedy::error)?;
            drop(read);
            let address = address.trim();
            if !vips
                .iter()
                .any(|vip| vip.address.eq_ignore_ascii_case(address))
            {
                return Err(format!("{address} is not a VIP; `mailo vip` lists them"));
            }
            mark(store, address, None, Mark::NotVip).await?;
            Ok(format!("{address} is not a VIP\n"))
        }
    }
}

async fn mark(store: &Store, address: &str, name: Option<&str>, mark: Mark) -> Result<(), String> {
    let mut write = store.write().await.map_err(remedy::error)?;
    mail_core::vip::set(&mut write, address, name, mark)
        .await
        .map_err(remedy::error)?;
    write.commit().await.map_err(remedy::error)?;
    Ok(())
}

/// `mailo block <sender>`.
pub(super) async fn block(store: &Store, sender: &Sender) -> Result<String, String> {
    let sender = match sender {
        Sender::Named(sender) => sender.clone(),
        Sender::Of(thread) => {
            let address = mail_core::rules::block::who_to_block(store, *thread)
                .await
                .map_err(remedy::error)?
                .ok_or("every message in it is your own, so there is nobody to block")?;
            SenderPattern::of(&address)
        }
    };
    let blocked = mail_core::rules::block::block(store, &sender)
        .await
        .map_err(remedy::error)?;
    Ok(match blocked {
        Blocked::Made(sender) => format!(
            "blocked {sender}: new mail from it goes to Spam on every account\n  `mailo unblock \
             {sender}` lets it in again\n"
        ),
        Blocked::Already(sender) => format!("{sender} is blocked already\n"),
    })
}

/// `mailo block` with nothing to block: who is blocked.
pub(super) async fn blocked(store: &Store) -> Result<String, String> {
    let listed = mail_core::rules::block::listed(store)
        .await
        .map_err(remedy::error)?;
    if listed.is_empty() {
        return Ok(
            "nobody is blocked. Block one with: mailo block <address or @domain>\n".to_owned(),
        );
    }
    Ok(listed
        .iter()
        .map(|entry| match &entry.on {
            On::EveryAccount => format!("{}\n", entry.sender),
            On::Accounts(accounts) => {
                format!("{}  (on {} alone)\n", entry.sender, accounts.join(", "))
            }
        })
        .collect())
}

/// `mailo unblock`.
pub(super) async fn unblock(store: &Store, sender: &SenderPattern) -> Result<String, String> {
    match mail_core::rules::block::unblock(store, sender)
        .await
        .map_err(remedy::error)?
    {
        Unblocked::Removed => Ok(format!("{sender} is not blocked\n")),
        Unblocked::WasNot => Err(format!(
            "{sender} is not blocked; `mailo block` lists who is"
        )),
    }
}

/// `mailo phishing`.
pub(super) async fn phishing(store: &Store, thread: ThreadId) -> Result<String, String> {
    mail_core::phishing::report(store, thread)
        .await
        .map_err(remedy::error)?;
    Ok("reported as phishing and moved to Spam; the server is told on the next sync\n".to_owned())
}

/// `mailo not-phishing`.
pub(super) async fn not_phishing(store: &Store, thread: ThreadId) -> Result<String, String> {
    mail_core::phishing::withdraw(store, thread)
        .await
        .map_err(remedy::error)?;
    Ok("no longer reported as phishing; the server is told on the next sync\n".to_owned())
}
