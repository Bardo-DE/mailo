//! Contact groups as functions of a store: who a group is, which groups to offer for what was
//! typed in To, and the edits a person makes to one.
//!
//! Who a group is gets decided when it is used, from its `MEMBER` URIs (RFC 6350 §6.6.5): a
//! `mailto:` is its address; a `urn:uuid:` (or any other URI) is the card of a synced address
//! book with that `UID`, or another group with it, whose members join in turn. A member naming
//! nothing known is counted and left alone — it stays in the group and goes back to the server
//! with it — and a group of nobody is still a group.

use crate::error::CoreError;
use crate::error::Logged;
use crate::runtime::books::group_card;
use mail_domain::filter::search_tokens;
use mail_domain::pim::vcard::{self, Member};
use mail_logic::contact::learn::normalise;
use mail_logic::editor::Person;
use mail_store::contact::{self, Contact, Edit, Group, GroupId, Home};
use mail_store::{Reads, Write};
use std::collections::BTreeSet;

/// How many groups the To and Cc menus offer above the people.
pub const OFFERED: usize = 3;

/// A contact as a chip names it: their name, else the local part of the address.
pub fn person_of(contact: &Contact) -> Person {
    let name = match contact.name.as_deref().map(str::trim) {
        Some(name) if !name.is_empty() => name.to_owned(),
        _ => local_part(&contact.address).to_owned(),
    };
    Person {
        name,
        address: contact.address.clone(),
    }
}

fn local_part(address: &str) -> &str {
    address.split('@').next().unwrap_or(address)
}

/// Who a group stands for now.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Expanded {
    /// Everyone it names, in its order, each address once.
    pub people: Vec<Person>,
    /// Its members that name nobody known here, as written.
    pub unresolved: Vec<String>,
}

/// A group the composer offers, expanded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub id: GroupId,
    pub name: String,
    pub expanded: Expanded,
}

/// Why a change to a group was not made.
#[derive(Debug)]
pub enum GroupError {
    /// A group needs a name.
    NoName,
    /// There is no such group any more.
    Gone,
    /// A synced group is its address book's to delete.
    InBook {
        name: String,
    },
    /// The group's address book is only read.
    ReadOnly {
        name: String,
    },
    Core(CoreError),
}

impl From<CoreError> for GroupError {
    fn from(error: CoreError) -> Self {
        GroupError::Core(error)
    }
}

impl From<mail_store::StoreError> for GroupError {
    fn from(error: mail_store::StoreError) -> Self {
        GroupError::Core(error.into())
    }
}

/// A card that a member may name: its `UID` as [`vcard::uid_key`] folds it, its name, and its
/// preferred address.
struct Named {
    key: String,
    name: Option<String>,
    address: String,
}

/// What members are resolved against: every card with a `UID` and an address, and every group.
struct Index {
    cards: Vec<Named>,
    groups: Vec<Group>,
}

impl Index {
    async fn of(reads: &mut impl Reads) -> Self {
        let cards = contact::cards(reads)
            .await
            .or_log_default("the people's cards could not be read")
            .into_iter()
            .filter_map(|card| {
                let parsed = vcard::parse(&card.vcard).into_iter().next();
                let uid = card
                    .uid
                    .clone()
                    .or_else(|| parsed.as_ref().and_then(|parsed| parsed.uid.clone()))?;
                let address = card.addresses.first()?.clone();
                // A card made here is named as it is listed, a synced one as its text says.
                let name = match card.home {
                    Home::Local => Some(card.name),
                    Home::Book { .. } => parsed.and_then(|parsed| parsed.display_name()),
                };
                Some(Named {
                    key: vcard::uid_key(&uid),
                    name,
                    address,
                })
            })
            .collect();
        Self {
            cards,
            groups: contact::groups(reads)
                .await
                .or_log_default("the groups could not be read"),
        }
    }
}

/// What a member of a group names, before the book is asked who the person is.
enum Step {
    /// A person, at an address normalised, named by the card that named them.
    Person {
        address: String,
        card_name: Option<String>,
    },
    /// A member that names nobody known, as written.
    Unresolved(String),
}

/// Who `group` stands for, nested groups opened and each address once.
pub async fn expand(reads: &mut impl Reads, group: &Group) -> Expanded {
    let index = Index::of(reads).await;
    expand_with(reads, &index, group).await
}

async fn expand_with(reads: &mut impl Reads, index: &Index, group: &Group) -> Expanded {
    let mut steps = Vec::new();
    walk(
        index,
        group,
        &mut BTreeSet::from([group.id.clone()]),
        &mut steps,
    );
    resolve(reads, steps).await
}

/// What the members of `group` name, nested groups opened, in order. Pure: the book is not asked.
fn walk(index: &Index, group: &Group, opened: &mut BTreeSet<GroupId>, out: &mut Vec<Step>) {
    for uri in &group.members {
        let found = match Member::of(uri) {
            Member::Mailto(addresses) => {
                let people: Vec<Step> = addresses
                    .iter()
                    .filter_map(|address| normalise(address))
                    .map(|address| Step::Person {
                        address,
                        card_name: None,
                    })
                    .collect();
                let found = people.len();
                out.extend(people);
                found
            }
            Member::Card(key) => {
                let nested = index
                    .groups
                    .iter()
                    .find(|g| g.uid.as_deref().map(vcard::uid_key) == Some(key.clone()));
                match nested {
                    // Named again inside itself: its members are already on the way in.
                    Some(nested) if !opened.insert(nested.id.clone()) => 1,
                    Some(nested) => {
                        walk(index, nested, opened, out);
                        1
                    }
                    None => {
                        let card =
                            index
                                .cards
                                .iter()
                                .find(|card| card.key == key)
                                .and_then(|card| {
                                    normalise(&card.address).map(|address| Step::Person {
                                        address,
                                        card_name: card.name.clone(),
                                    })
                                });
                        let found = usize::from(card.is_some());
                        out.extend(card);
                        found
                    }
                }
            }
        };
        if found == 0 {
            out.push(Step::Unresolved(uri.clone()));
        }
    }
}

/// `steps` as the people they name, each address once, and the members that named nobody.
async fn resolve(reads: &mut impl Reads, steps: Vec<Step>) -> Expanded {
    let mut out = Expanded::default();
    for step in steps {
        match step {
            Step::Person { address, card_name } => {
                let found = person(reads, &address, card_name.as_deref()).await;
                join(&mut out, found);
            }
            Step::Unresolved(uri) => out.unresolved.push(uri),
        }
    }
    out
}

fn join(out: &mut Expanded, person: Person) {
    if !out
        .people
        .iter()
        .any(|p| p.address.eq_ignore_ascii_case(&person.address))
    {
        out.people.push(person);
    }
}

/// The person at `address`, which is normalised, named as the book names them, else as the card
/// does.
async fn person(reads: &mut impl Reads, address: &str, card_name: Option<&str>) -> Person {
    match contact::get(reads, address)
        .await
        .or_log("a contact could not be read")
        .flatten()
    {
        Some(contact) if contact.name.is_some() || card_name.is_none() => person_of(&contact),
        _ => Person {
            name: card_name
                .map(str::to_owned)
                .unwrap_or_else(|| address.split('@').next().unwrap_or(address).to_owned()),
            address: address.to_owned(),
        },
    }
}

/// Whether every word of `wanted` begins a word of `name`, the way the book matches people.
fn named_by(name: &str, wanted: &[String]) -> bool {
    let words = search_tokens(name);
    wanted
        .iter()
        .all(|want| words.iter().any(|word| word.starts_with(want.as_str())))
}

/// The groups to offer for `typed` in To or Cc: those with a word of their name beginning each
/// word typed, the way the book matches people, up to [`OFFERED`], each expanded. A group that
/// expands to nobody would add nobody, so it is not offered.
pub async fn offers(reads: &mut impl Reads, typed: &str) -> Vec<Offer> {
    let wanted = search_tokens(typed);
    if wanted.is_empty() {
        return Vec::new();
    }
    let Some(groups) = contact::groups(reads)
        .await
        .or_log("the groups could not be read")
    else {
        return Vec::new();
    };
    let index = Index::of(reads).await;
    let named: Vec<&Group> = groups
        .iter()
        .filter(|group| named_by(&group.name, &wanted))
        .collect();
    let mut offers = Vec::with_capacity(named.len());
    for group in named {
        offers.push(Offer {
            id: group.id.clone(),
            name: group.name.clone(),
            expanded: expand_with(reads, &index, group).await,
        });
    }
    offers
        .into_iter()
        .filter(|offer| !offer.expanded.people.is_empty())
        .take(OFFERED)
        .collect()
}

/// Every group, with a word of its name beginning each word of `filter`.
pub async fn listed(reads: &mut impl Reads, filter: &str) -> Result<Vec<Group>, CoreError> {
    let wanted = search_tokens(filter);
    Ok(contact::groups(reads)
        .await?
        .into_iter()
        .filter(|group| named_by(&group.name, &wanted))
        .collect())
}

/// A new group of nobody, made here, called `name`.
pub async fn create(write: &mut Write, name: &str) -> Result<Group, GroupError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(GroupError::NoName);
    }
    let uid = format!("urn:uuid:{}", uuid::Uuid::new_v4());
    let group = with_card(Group {
        id: GroupId::local(&uid),
        uid: Some(uid),
        name: name.to_owned(),
        members: Vec::new(),
        vcard: String::new(),
        etag: None,
        home: Home::Local,
    });
    contact::put_group(write, &group).await?;
    Ok(group)
}

/// `group` with its card text made to say what the group says, over the text it has, so that
/// what the group does not decide stays as it was.
fn with_card(group: Group) -> Group {
    Group {
        vcard: group_card(&group),
        ..group
    }
}

/// Store `group` as the user changed it. A synced one is marked edited, so the next sync of its
/// book writes it back as a `KIND:group` card.
async fn keep(write: &mut Write, mut group: Group) -> Result<Group, GroupError> {
    if super::read_only(write, &group.home).await? {
        return Err(GroupError::ReadOnly { name: group.name });
    }
    group.home = group.home.marked(Edit::Edited);
    let group = with_card(group);
    contact::put_group(write, &group).await?;
    Ok(group)
}

async fn load(reads: &mut impl Reads, id: &GroupId) -> Result<Group, GroupError> {
    contact::group(reads, id).await?.ok_or(GroupError::Gone)
}

/// Call the group `id` `name`.
pub async fn rename(write: &mut Write, id: &GroupId, name: &str) -> Result<Group, GroupError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(GroupError::NoName);
    }
    let group = load(write, id).await?;
    keep(
        write,
        Group {
            name: name.to_owned(),
            ..group
        },
    )
    .await
}

/// Add `typed`, one address or several, to the group `id`, each as a `mailto:` member. An
/// address already in it is not added twice.
pub async fn add(write: &mut Write, id: &GroupId, typed: &str) -> Result<Group, GroupError> {
    let addresses = crate::compose::addresses::parse_addresses(typed)?;
    let mut group = load(write, id).await?;
    for address in addresses {
        let Some(address) = normalise(&address.email) else {
            continue;
        };
        let already = group.members.iter().any(|uri| {
            matches!(Member::of(uri), Member::Mailto(named)
                if named.iter().any(|n| n.eq_ignore_ascii_case(&address)))
        });
        if !already {
            group.members.push(format!("mailto:{address}"));
        }
    }
    keep(write, group).await
}

/// Take the member written `uri` out of the group `id`.
pub async fn remove(write: &mut Write, id: &GroupId, uri: &str) -> Result<Group, GroupError> {
    let mut group = load(write, id).await?;
    group.members.retain(|member| member != uri);
    keep(write, group).await
}

/// Forget a group made here. A synced group is its address book's to delete.
pub async fn forget(write: &mut Write, id: &GroupId) -> Result<(), GroupError> {
    let group = load(write, id).await?;
    if group.home != Home::Local {
        return Err(GroupError::InBook { name: group.name });
    }
    contact::remove_group(write, id).await?;
    Ok(())
}

/// How one member of a group reads: who it names, or itself when it names nobody known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Labelled {
    /// The member names nobody known.
    NotFound,
    /// It names one person, with a name of their own.
    Named(Person),
    /// It names these addresses (one nameless person, or several).
    Addresses(Vec<String>),
}

/// Each member of `group` as written, with who it names.
pub async fn members(reads: &mut impl Reads, group: &Group) -> Vec<(String, Labelled)> {
    let index = Index::of(reads).await;
    let mut labelled_members = Vec::with_capacity(group.members.len());
    for uri in &group.members {
        let mut steps = Vec::new();
        walk(
            &index,
            &Group {
                members: vec![uri.clone()],
                ..group.clone()
            },
            &mut BTreeSet::from([group.id.clone()]),
            &mut steps,
        );
        let out = resolve(reads, steps).await;
        let labelled = match out.people.as_slice() {
            [] => Labelled::NotFound,
            [person] if person.name != person.address => Labelled::Named(person.clone()),
            people => Labelled::Addresses(people.iter().map(|p| p.address.clone()).collect()),
        };
        labelled_members.push((uri.clone(), labelled));
    }
    labelled_members
}

#[cfg(test)]
mod tests;
