//! `mailo group …`: the groups a message can be written to by name.

use super::{Recipients, remedy};
use mail_core::Store;
use mail_core::compose::addresses::parse_addresses;
use mail_core::contacts::Group;
use mail_core::contacts::groups::{self, GroupError, Labelled};
use mail_domain::Address;

/// `mailo group …`. A group is named by what it is called.
#[derive(Debug, Clone, PartialEq, Eq, clap::Subcommand)]
pub enum GroupCommand {
    /// Every group, and how many it holds
    List,
    /// Who a group holds
    Show { name: String },
    /// Make a group, with anyone given in it
    New {
        name: String,
        addresses: Vec<String>,
    },
    /// Rename a group
    Rename { name: String, new: String },
    /// Put addresses in a group
    Add {
        name: String,
        #[arg(required = true)]
        addresses: Vec<String>,
    },
    /// Take addresses out of a group
    Remove {
        name: String,
        #[arg(required = true)]
        addresses: Vec<String>,
    },
    /// Delete a group; its people stay in the book
    Delete { name: String },
}

pub(super) async fn run(store: &Store, command: &GroupCommand) -> Result<String, String> {
    match command {
        GroupCommand::List => {
            let mut read = store.read().await.map_err(remedy::error)?;
            let all = groups::listed(&mut read, "").await.map_err(remedy::error)?;
            if all.is_empty() {
                return Ok("no groups. Make one with: mailo group new <name>\n".to_owned());
            }
            Ok(all
                .iter()
                .map(|group| format!("{}  ({})\n", group.name, group.members.len()))
                .collect())
        }
        GroupCommand::Show { name } => {
            let group = named(store, name).await?;
            let mut read = store.read().await.map_err(remedy::error)?;
            let mut out = format!("{}\n", group.name);
            for (uri, who) in groups::members(&mut read, &group).await {
                putln!(out, "  {}", member(&uri, &who));
            }
            if group.members.is_empty() {
                out.push_str("  nobody in it yet\n");
            }
            Ok(out)
        }
        GroupCommand::New { name, addresses } => {
            free(store, name, None).await?;
            let mut write = store.write().await.map_err(remedy::error)?;
            let mut group = groups::create(&mut write, name).await.map_err(said)?;
            if !addresses.is_empty() {
                group = groups::add(&mut write, &group.id, &addresses.join(", "))
                    .await
                    .map_err(said)?;
            }
            write.commit().await.map_err(remedy::error)?;
            Ok(holds(&group))
        }
        GroupCommand::Rename { name, new } => {
            let had = named(store, name).await?;
            free(store, new, Some(&had)).await?;
            let mut write = store.write().await.map_err(remedy::error)?;
            let group = groups::rename(&mut write, &had.id, new)
                .await
                .map_err(said)?;
            write.commit().await.map_err(remedy::error)?;
            Ok(format!("{} is now {}\n", had.name, group.name))
        }
        GroupCommand::Add { name, addresses } => {
            let had = named(store, name).await?;
            let mut write = store.write().await.map_err(remedy::error)?;
            let group = groups::add(&mut write, &had.id, &addresses.join(", "))
                .await
                .map_err(said)?;
            write.commit().await.map_err(remedy::error)?;
            Ok(holds(&group))
        }
        GroupCommand::Remove { name, addresses } => {
            let mut group = named(store, name).await?;
            let mut write = store.write().await.map_err(remedy::error)?;
            let members = groups::members(&mut write, &group).await;
            for address in addresses {
                let uri = members
                    .iter()
                    .find(|(_, who)| at(who, address))
                    .map(|(uri, _)| uri)
                    .ok_or_else(|| {
                        format!(
                            "{address} is not in {} by itself; `mailo group show` lists who is",
                            group.name
                        )
                    })?;
                group = groups::remove(&mut write, &group.id, uri)
                    .await
                    .map_err(said)?;
            }
            write.commit().await.map_err(remedy::error)?;
            Ok(holds(&group))
        }
        GroupCommand::Delete { name } => {
            let group = named(store, name).await?;
            let mut write = store.write().await.map_err(remedy::error)?;
            groups::forget(&mut write, &group.id).await.map_err(said)?;
            write.commit().await.map_err(remedy::error)?;
            Ok(format!("deleted group {}\n", group.name))
        }
    }
}

/// That no group but `had` is called `name`: a group is named here by what it is called, so two
/// of one name could not be told apart.
async fn free(store: &Store, name: &str, had: Option<&Group>) -> Result<(), String> {
    let mut read = store.read().await.map_err(remedy::error)?;
    let taken = groups::listed(&mut read, "")
        .await
        .map_err(remedy::error)?
        .iter()
        .any(|group| {
            group.name.to_lowercase() == name.trim().to_lowercase()
                && had.is_none_or(|had| had.id != group.id)
        });
    if taken {
        return Err(format!("there is a group {name:?} already"));
    }
    Ok(())
}

/// Everyone `options` name, in the order given, each group's people in its own order.
pub(super) async fn everyone(
    store: &Store,
    options: &[Recipients],
) -> Result<Vec<Address>, String> {
    let mut all = Vec::new();
    for option in options {
        match option {
            Recipients::Addresses(addresses) => all.extend(addresses.iter().cloned()),
            Recipients::Group(name) => {
                let group = named(store, name).await?;
                let mut read = store.read().await.map_err(remedy::error)?;
                let groups::Expanded { people, unresolved } =
                    groups::expand(&mut read, &group).await;
                if people.is_empty() {
                    return Err(format!("nobody in {} has an address", group.name));
                }
                if !unresolved.is_empty() {
                    return Err(format!(
                        "{} of {} cannot be written to: gone from your contacts, or without an \
                         address. `mailo group show` lists who is in it",
                        unresolved.len(),
                        group.name
                    ));
                }
                for person in people {
                    let mut found = parse_addresses(&person.address).map_err(remedy::error)?;
                    for address in &mut found {
                        address.name = Some(person.name.clone());
                    }
                    all.extend(found);
                }
            }
        }
    }
    Ok(all)
}

/// The one group called `name`, whatever its case.
async fn named(store: &Store, name: &str) -> Result<Group, String> {
    let mut read = store.read().await.map_err(remedy::error)?;
    let mut found: Vec<Group> = groups::listed(&mut read, "")
        .await
        .map_err(remedy::error)?
        .into_iter()
        .filter(|group| group.name.to_lowercase() == name.trim().to_lowercase())
        .collect();
    match (found.pop(), found.len()) {
        (Some(group), 0) => Ok(group),
        (Some(_), more) => Err(format!(
            "{} groups are called {name:?}; rename one in the window first",
            more + 1
        )),
        (None, _) => Err(format!("no group {name:?}; `mailo group list` shows them")),
    }
}

/// Whether `who` is the person at `address` and nobody else: a group within the group is one
/// member of many addresses, and taking one of them out would take them all.
fn at(who: &Labelled, address: &str) -> bool {
    match who {
        Labelled::NotFound => false,
        Labelled::Named(person) => person.address.eq_ignore_ascii_case(address),
        Labelled::Addresses(addresses) => {
            matches!(addresses.as_slice(), [only] if only.eq_ignore_ascii_case(address))
        }
    }
}

fn member(uri: &str, who: &Labelled) -> String {
    match who {
        Labelled::NotFound => format!("{uri}  (nobody known)"),
        Labelled::Named(person) => super::contacts::shown(Some(&person.name), &person.address),
        Labelled::Addresses(addresses) => addresses.join(", "),
    }
}

fn holds(group: &Group) -> String {
    format!("{} holds {}\n", group.name, group.members.len())
}

fn said(error: GroupError) -> String {
    match error {
        GroupError::NoName => "a group needs a name".to_owned(),
        GroupError::Gone => "there is no such group any more".to_owned(),
        GroupError::InBook { name } => {
            format!("{name} is in a synced address book; delete it there")
        }
        GroupError::ReadOnly { name } => {
            format!("{name} is in an address book mailo may only read")
        }
        GroupError::Core(error) => remedy::error(error),
    }
}
