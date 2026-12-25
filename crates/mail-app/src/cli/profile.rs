//! `mailo profile`: the Profiles there are, and making, naming and removing them.
//!
//! Run before any store is opened: none of it is over this run's mail. As with `account remove`,
//! `profile remove` without `--yes` only says what would go, and fails.

use super::command::flag;
use super::{Consent, remedy};
use clap::ArgAction;
use mail_core::profile::remove::{self, Leaving, Stage};
use mail_core::profile::{Registry, label};
use mail_logic::profile::{Profile, ProfileId, Roots};

/// What `mailo profile` was asked.
#[derive(Debug, Clone, PartialEq, Eq, clap::Subcommand)]
pub enum ProfileCommand {
    /// Every profile
    List,
    /// Make a profile
    Add { name: String },
    /// Rename a profile
    Rename {
        /// Its id or its name
        profile: String,
        name: String,
    },
    /// What removing a profile deletes; --yes removes it
    ///
    /// Its accounts and private keys are removed first.
    Remove {
        /// Its id or its name
        profile: String,
        /// Remove it
        #[arg(long = "yes", action = ArgAction::SetTrue,
              value_parser = flag(Consent::Ask, Consent::Given))]
        consent: Consent,
    },
}

/// Do `command` over the Profiles under `roots`, returning what to print. `current` is the
/// Profile this run is over.
pub async fn run(
    command: &ProfileCommand,
    roots: &Roots,
    current: &ProfileId,
) -> Result<String, String> {
    let registry = Registry::load(&roots.data).map_err(remedy::error)?;
    match command {
        ProfileCommand::List => Ok(listing(&registry, current)),
        ProfileCommand::Add { name } => {
            let made = Registry::add(&roots.data, name).map_err(remedy::error)?;
            Ok(added(&made))
        }
        ProfileCommand::Rename { profile, name } => {
            let id = registry
                .resolve(profile)
                .map_err(remedy::error)?
                .id()
                .clone();
            Registry::rename(&roots.data, &id, name).map_err(remedy::error)?;
            Ok(format!("profile {id} is now called {:?}\n", name.trim()))
        }
        ProfileCommand::Remove { profile, consent } => {
            let target = registry.resolve(profile).map_err(remedy::error)?;
            match consent {
                Consent::Ask => {
                    let leaving = remove::leaving(roots, target.id(), current)
                        .await
                        .map_err(remedy::error)?;
                    Err(asking(&leaving))
                }
                Consent::Given => {
                    let secrets = mail_core::Vault::new(target.signing_service());
                    let gone = remove::remove(roots, target.id(), current, &secrets)
                        .await
                        .map_err(remedy::error)?;
                    Ok(format!("removed profile {}\n", called(&gone.profile)))
                }
            }
        }
    }
}

/// A Profile as it is told of: `"Work" (1a2b3c4d)`.
fn called(profile: &Profile) -> String {
    format!("{:?} ({})", label(profile), profile.id())
}

fn listing(registry: &Registry, current: &ProfileId) -> String {
    let mut out = String::new();
    for profile in registry.profiles() {
        let id = profile.id();
        let mark = if id == current { "*" } else { " " };
        let removing = if registry.is_removing(id) {
            "  (being removed)"
        } else {
            ""
        };
        putln!(
            out,
            "{mark} {:<8}  {}{removing}",
            id.as_str(),
            label(profile)
        );
    }
    out.push_str("* is the one this run is over\n");
    out
}

fn added(profile: &Profile) -> String {
    let name = label(profile);
    // What a shell would read inside double quotes is named by the id instead.
    let plain = !name
        .chars()
        .any(|c| c.is_control() || matches!(c, '"' | '\\' | '$' | '`' | '!'));
    let word = if plain {
        format!("\"{name}\"")
    } else {
        profile.id().to_string()
    };
    format!(
        "added profile {}. Add an account to it:\n  mailo --profile {word} account add <address>\n",
        called(profile)
    )
}

/// What removing a Profile would take, and how to go on.
fn asking(leaving: &Leaving) -> String {
    let mut out = String::new();
    let profile = called(&leaving.profile);
    let folder = leaving.folder.display();
    match leaving.stage {
        Stage::Untouched => putln!(
            out,
            "removing profile {profile} deletes {folder} and everything in it."
        ),
        Stage::Begun => putln!(
            out,
            "removing profile {profile} was begun and not finished; what is left of {folder} \
             goes."
        ),
    }
    for local in &leaving.local {
        let mail = match local.messages {
            1 => "1 message".to_owned(),
            n => format!("{n} messages"),
        };
        putln!(
            out,
            "{} holds {mail} kept on this computer alone, gone for good with it.",
            local.address
        );
    }
    out.push_str("Nothing was removed. Add --yes to remove it.");
    out
}
