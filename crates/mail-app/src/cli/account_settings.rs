//! What a person sets of an account from the command line, as its page in Settings does: what it
//! is called, whether and how often it syncs, the addresses it sends as.

use super::{Consent, account_named, remedy};
use mail_core::account::{Syncing, set_description, set_keep_labels, set_syncing};
use mail_core::contacts::consent::Ask;
use mail_core::{Mail, Store, identity};
use mail_domain::account::Typed;
use mail_domain::{AccountId, Identity, Incoming, IsDefault};
use mail_logic::offline::{Every, Kept, Remove, Window};
use std::time::Duration;

/// How long a sign-in in the browser is waited for.
const WAIT: Duration = Duration::from_secs(300);

/// `mailo account alias …`.
#[derive(Debug, Clone, PartialEq, Eq, clap::Subcommand)]
pub enum AliasCommand {
    /// Every address an account sends as
    List {
        /// The account's address
        account: String,
    },
    /// Send as another address too
    Add {
        /// The account's address
        account: String,
        alias: String,
        #[command(flatten)]
        says: Says,
    },
    /// Change the name or Reply-To of an alias, or of the account's own address
    Edit {
        /// The account's address
        account: String,
        alias: String,
        #[command(flatten)]
        says: Says,
    },
    /// Stop sending as an alias; its drafts go to the account's own address
    Remove {
        /// The account's address
        account: String,
        alias: String,
    },
}

/// What mail from an address says besides the address.
#[derive(Debug, Clone, PartialEq, Eq, clap::Args)]
pub struct Says {
    /// The name it goes out under; "" for none
    #[arg(long)]
    name: Option<String>,
    /// Where answers go instead; "" for nowhere else
    #[arg(long, value_name = "ADDRESS")]
    reply_to: Option<String>,
}

/// `mailo account check`: without an option, what is set.
#[derive(Debug, Clone, PartialEq, Eq, clap::Args)]
pub struct Check {
    /// The account's address
    pub address: String,
    /// Minutes between checks; or automatic, or manually
    #[arg(long, value_name = "MINUTES", value_parser = every)]
    pub every: Option<Every>,
    /// How many days back message text is downloaded; or all
    #[arg(long, value_name = "DAYS", value_parser = window)]
    pub text: Option<Window>,
    /// How many days a POP3 server keeps its copy; or never, or deleted: once it is deleted here
    #[arg(long, value_name = "DAYS", value_parser = remove)]
    pub remove: Option<Remove>,
    /// Let --remove delete mail from the server
    #[arg(long = "yes", requires = "remove", action = clap::ArgAction::SetTrue,
          value_parser = super::flag(Consent::Ask, Consent::Given))]
    pub consent: Consent,
}

/// A number of minutes or days above none.
fn above_none(typed: &str) -> Result<u16, String> {
    typed
        .parse()
        .ok()
        .filter(|number| *number > 0)
        .ok_or_else(|| "it takes a whole number above 0".to_owned())
}

fn every(typed: &str) -> Result<Every, String> {
    match typed {
        "automatic" => Ok(Every::Automatic),
        "manually" => Ok(Every::Manually),
        minutes => above_none(minutes).map(Every::Minutes),
    }
}

fn window(typed: &str) -> Result<Window, String> {
    match typed {
        "all" => Ok(Window::All),
        days => above_none(days).map(Window::Days),
    }
}

fn remove(typed: &str) -> Result<Remove, String> {
    match typed {
        "never" => Ok(Remove::Never),
        "deleted" => Ok(Remove::WhenDeleted),
        days => above_none(days).map(Remove::AfterDays),
    }
}

/// `mailo account pause` and `resume`.
pub(super) async fn sync(store: &Store, address: &str, syncing: Syncing) -> Result<String, String> {
    let account = account_named(store, address).await?;
    let mut write = store.write().await.map_err(remedy::error)?;
    set_syncing(&mut write, &account, syncing)
        .await
        .map_err(remedy::error)?;
    write.commit().await.map_err(remedy::error)?;
    Ok(match syncing {
        Syncing::On => format!("{address} syncs again\n"),
        Syncing::Paused => format!("{address} is paused; its mail stays here\n"),
    })
}

/// `mailo account name`.
pub(super) async fn describe(store: &Store, address: &str, name: &str) -> Result<String, String> {
    let account = account_named(store, address).await?;
    let mut write = store.write().await.map_err(remedy::error)?;
    set_description(&mut write, &account, Some(name))
        .await
        .map_err(remedy::error)?;
    write.commit().await.map_err(remedy::error)?;
    Ok(match name.trim() {
        "" => format!("{address} goes by its address\n"),
        name => format!("{address} is called {name}\n"),
    })
}

/// `mailo account sender`.
pub(super) async fn sender(store: &Store, address: &str, name: &str) -> Result<String, String> {
    let account = account_named(store, address).await?;
    let identity = identity::set_name(store, account, name)
        .await
        .map_err(remedy::error)?;
    Ok(format!("mail goes out from {}\n", identity.from))
}

/// `mailo account labels`.
pub(super) async fn keep_labels(
    store: &Store,
    address: &str,
    set: super::Switch,
) -> Result<String, String> {
    let account = account_named(store, address).await?;
    let mut write = store.write().await.map_err(remedy::error)?;
    set_keep_labels(&mut write, &account, set == super::Switch::On)
        .await
        .map_err(remedy::error)?;
    write.commit().await.map_err(remedy::error)?;
    Ok(match set {
        super::Switch::On => {
            format!("{address}: labels are kept on the server where it takes them\n")
        }
        super::Switch::Off => format!("{address}: labels are kept on this computer alone\n"),
    })
}

/// `mailo account relay`: what is set, with no `url`.
pub(super) async fn relay(mail: &Mail, address: &str, url: Option<&str>) -> Result<String, String> {
    use mail_core::sync::graph_push;
    let store = mail.store();
    let account = account_named(store, address).await?;
    if incoming(mail, &account).await? != Incoming::Graph {
        return Err(format!(
            "{address} does not read through Microsoft Graph, which is all a relay is for"
        ));
    }
    let relay = match url {
        None => {
            let mut read = store.read().await.map_err(remedy::error)?;
            graph_push::relay(&mut read, &account).await
        }
        Some(url) => {
            let url = if url.eq_ignore_ascii_case("off") {
                ""
            } else {
                url
            };
            graph_push::set_relay(store, account, url)
                .await
                .map_err(remedy::error)?
        }
    };
    Ok(match relay {
        Some(relay) => format!("{address} is pushed through {relay}\n"),
        None => format!("{address} has no push relay\n"),
    })
}

/// `mailo account contacts`: the permission is asked for in the browser when the sign-in has none.
pub(super) async fn contacts(
    mail: &Mail,
    address: &str,
    set: super::Switch,
) -> Result<String, String> {
    let account = account_named(mail.store(), address).await?;
    match set {
        super::Switch::On => {
            let browse = |url: &str| {
                super::account::announce_sign_in(url);
                Ok(())
            };
            mail.contacts()
                .turn_on(&account, Ask::IfMissing, &browse, WAIT)
                .await
                .map_err(|why| why.to_string())?;
            Ok(format!("{address}: contacts are fetched with each sync\n"))
        }
        super::Switch::Off => {
            mail.contacts()
                .turn_off(&account)
                .await
                .map_err(remedy::error)?;
            Ok(format!(
                "{address}: contacts are not synced; those here stay\n"
            ))
        }
    }
}

/// `mailo account check`.
pub(super) async fn check(mail: &Mail, check: &Check) -> Result<String, String> {
    let account = account_named(mail.store(), &check.address).await?;
    let Some(config) = mail.config_dir() else {
        return Err("no config directory to keep the setting in: set HOME".to_owned());
    };
    if let Some(remove) = check.remove {
        if !matches!(incoming(mail, &account).await?, Incoming::Pop3 { .. }) {
            return Err(format!(
                "{} is not a POP3 account: its server keeps its mail",
                check.address
            ));
        }
        let kept = mail_core::offline::load(config).remove_of(&account);
        if remove != Remove::Never && remove != kept && check.consent == Consent::Ask {
            return Err(
                "this deletes mail from the server, which cannot be taken back; run it again with \
                 --yes"
                    .to_owned(),
            );
        }
    }
    if check.every.is_some() || check.text.is_some() || check.remove.is_some() {
        mail_core::offline::change(config, |kept| changed(kept, &account, check))
            .map_err(remedy::error)?;
    }
    let kept = mail_core::offline::load(config);
    let every = match kept.every_of(&account) {
        Every::Automatic => "checked as its server suits".to_owned(),
        Every::Manually => "checked only when you sync".to_owned(),
        Every::Minutes(1) => "checked every minute".to_owned(),
        Every::Minutes(minutes) => format!("checked every {minutes} minutes"),
    };
    let text = match kept.window_of(&account) {
        Window::All => "all message text downloaded".to_owned(),
        Window::Days(days) => format!("message text of the last {days} day(s) downloaded"),
    };
    let remove = match kept.remove_of(&account) {
        // Said of a POP3 account alone, and only once it is chosen: the rest keep their mail.
        Remove::Never => String::new(),
        Remove::AfterDays(days) => format!("; POP3 copies removed after {days} day(s)"),
        Remove::WhenDeleted => "; POP3 copies removed once deleted here".to_owned(),
    };
    Ok(format!("{}: {every}; {text}{remove}\n", check.address))
}

/// How `account` receives.
async fn incoming(mail: &Mail, account: &AccountId) -> Result<Incoming, String> {
    let roster = mail.roster().await.map_err(remedy::error)?;
    roster
        .get(account)
        .map(|held| held.plan.incoming.clone())
        .ok_or_else(|| "that account is gone".to_owned())
}

fn changed(kept: Kept, account: &AccountId, check: &Check) -> Kept {
    let kept = match check.every {
        Some(every) => kept.with_every(account.clone(), every),
        None => kept,
    };
    let kept = match check.text {
        Some(window) => kept.with_window(account.clone(), window),
        None => kept,
    };
    match check.remove {
        Some(remove) => kept.with_remove(account.clone(), remove),
        None => kept,
    }
}

/// `mailo account alias …`.
pub(super) async fn alias(store: &Store, command: &AliasCommand) -> Result<String, String> {
    match command {
        AliasCommand::List { account } => {
            let account = account_named(store, account).await?;
            let all = identity::of_account(store, account)
                .await
                .map_err(remedy::error)?;
            Ok(all.iter().map(line).collect())
        }
        AliasCommand::Add {
            account,
            alias,
            says,
        } => {
            let account = account_named(store, account).await?;
            let typed = Typed {
                email: alias.clone(),
                // Not given, there is none.
                name: says.name.clone().unwrap_or_default(),
                reply_to: says.reply_to.clone().unwrap_or_default(),
            };
            let made = identity::add_alias(store, account, &typed)
                .await
                .map_err(remedy::error)?;
            Ok(format!("sends as {} too\n", made.from))
        }
        AliasCommand::Edit {
            account,
            alias,
            says,
        } => {
            let had = sends_as(store, account, alias).await?;
            let was = Typed::of(&had);
            let typed = Typed {
                email: was.email,
                name: says.name.clone().unwrap_or(was.name),
                reply_to: says.reply_to.clone().unwrap_or(was.reply_to),
            };
            let now = identity::edit(store, had.id, &typed)
                .await
                .map_err(remedy::error)?;
            Ok(line(&now))
        }
        AliasCommand::Remove { account, alias } => {
            let had = sends_as(store, account, alias).await?;
            identity::remove_alias(store, had.id)
                .await
                .map_err(remedy::error)?;
            Ok(format!("no longer sends as {alias}\n"))
        }
    }
}

/// The identity of `account` at the address `alias`.
async fn sends_as(store: &Store, account: &str, alias: &str) -> Result<Identity, String> {
    let id = account_named(store, account).await?;
    identity::of_account(store, id)
        .await
        .map_err(remedy::error)?
        .into_iter()
        .find(|identity| identity.from.email.as_str().eq_ignore_ascii_case(alias))
        .ok_or_else(|| {
            format!(
                "{account} does not send as {alias}; `mailo account alias list {account}` shows"
            )
        })
}

fn line(identity: &Identity) -> String {
    let reply_to = identity
        .reply_to
        .as_ref()
        .map_or_else(String::new, |to| format!(", answers to {to}"));
    let own = match identity.default {
        IsDefault::Default => "  (the account's own)",
        IsDefault::Alternate => "",
    };
    format!("{}{reply_to}{own}\n", identity.from)
}
