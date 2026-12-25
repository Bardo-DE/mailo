//! `mailo vip`, `mailo block` and `mailo phishing`: whose mail matters, and whose is not wanted.

use super::remedy;
use mail_core::Store;
use mail_domain::ThreadId;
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

/// Whose mail `mailo block` blocks: an address, or whoever wrote in a conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sender {
    Address(mail_domain::EmailAddress),
    Of(ThreadId),
}

impl std::str::FromStr for Sender {
    type Err = String;

    fn from_str(typed: &str) -> Result<Self, String> {
        if let Ok(thread) = typed.parse() {
            return Ok(Sender::Of(thread));
        }
        typed
            .parse()
            .map(Sender::Address)
            .map_err(|_| "it takes an address, or a conversation's id".to_owned())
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

/// `mailo block`: `account` is the one named, for an address, when there is more than one.
pub(super) async fn block(
    store: &Store,
    sender: &Sender,
    account: Option<&str>,
) -> Result<String, String> {
    let mut read = store.read().await.map_err(remedy::error)?;
    let (account, address) = match sender {
        Sender::Address(address) => (
            mail_core::compose::account_for(&mut read, account)
                .await
                .map_err(remedy::error)?,
            address.clone(),
        ),
        Sender::Of(_) if account.is_some() => {
            return Err(
                "a conversation is on one account already; --account goes with an address"
                    .to_owned(),
            );
        }
        Sender::Of(thread) => {
            let summary = mail_core::read::summary(&mut read, *thread)
                .await
                .map_err(remedy::error)?
                .ok_or_else(|| format!("there is no conversation {thread}"))?;
            let address = mail_core::rules::block::who_to_block(store, *thread)
                .await
                .map_err(remedy::error)?
                .ok_or("every message in it is your own, so there is nobody to block")?;
            (summary.account, address)
        }
    };
    let own = mail_core::notify::own_addresses(&mut read)
        .await
        .map_err(remedy::error)?;
    drop(read);
    if own.includes(&address) {
        return Err(format!("{address} is your own address"));
    }
    let blocked = mail_core::rules::block::block(store, account, address.as_str())
        .await
        .map_err(remedy::error)?;
    Ok(match blocked {
        Blocked::Made(rule) => format!(
            "blocked {address}: new mail from it goes to Spam\n  `mailo rules remove {:?}` lets it \
             in again\n",
            rule.name
        ),
        Blocked::Already(rule) => {
            format!("{address} is blocked already, by rule {:?}\n", rule.name)
        }
    })
}

/// `mailo phishing`.
pub(super) async fn phishing(store: &Store, thread: ThreadId) -> Result<String, String> {
    let done = mail_core::phishing::report(store, thread)
        .await
        .map_err(remedy::error)?;
    if done.is_empty() {
        return Err(format!("there is no conversation {thread}"));
    }
    Ok("reported as phishing and moved to Spam; the server is told on the next sync\n".to_owned())
}
