//! What is wrong with a message's sender and links, worst first: what the warning at the head of
//! a message says.
//!
//! A warning seen daily is ignored, so each finding needs a sign that ordinary mail does not
//! give. Nothing is looked up anywhere: the judgement is over the message, what the receiving
//! server checked, and who has really written to this person before ([`Known`]). There is no
//! list of companies: a sender is worth imitating because the person's own mail knows them.
//!
//! A domain is **established** when it is the person's own, when they have written to someone
//! there or keep them in Contacts, or when it has sent them [`MESSAGES`] messages over [`SPAN`]
//! outside Spam and Trash. A domain anyone may have an address at is never established as a
//! whole.

use super::words::words;
use super::{Destination, Link, destination, label_of, named_domains, registered, same_name};
use crate::auth::Standing;
use jiff::{SignedDuration, Timestamp};
use mail_domain::senders::listed;
use mail_domain::{Address, EmailAddress};
use std::collections::{HashMap, HashSet};
use unicode_security::{MixedScript, skeleton};

/// How long a domain's own label must be before a single changed letter reads as an imitation:
/// short names differ by a letter from too many honest ones.
const ONE_EDIT_FROM: usize = 6;

/// How long a name must be to be anyone's in particular.
const NAME_FROM: usize = 3;

/// How many messages make a domain established without the person having written there.
const MESSAGES: u32 = 3;

/// How far apart the first and the last of those messages are, at least.
const SPAN: SignedDuration = SignedDuration::from_hours(14 * 24);

/// Someone the person wrote to, or keeps in their contacts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Correspondent {
    pub address: EmailAddress,
    pub name: Option<String>,
}

/// What the mail held outside Spam and Trash says of one address under one display name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heard {
    pub address: String,
    pub name: Option<String>,
    pub messages: u32,
    pub first: Timestamp,
    pub last: Timestamp,
}

/// A domain that has really written to this person, or been written to.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Established {
    domain: String,
    /// [`looks_like`] of the domain as it is read.
    looks: String,
    /// [`looks_like`] of its first label as it is read.
    label_looks: String,
    /// The display names that are the domain's own and not a person's, each as its
    /// [`name_key`] and as written.
    names: Vec<(String, String)>,
}

/// Who the person is and whom they know: what an imitation is an imitation of.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Known {
    /// The person's own addresses.
    own: Vec<EmailAddress>,
    /// Those they wrote to or entered, never those only received from: a stranger's mail must
    /// not make its own sender someone known.
    correspondents: Vec<Correspondent>,
    /// The established domains, in order of their names.
    established: Vec<Established>,
}

impl Known {
    /// From the person's own addresses, those they wrote to or entered, and what their mail has
    /// brought (`heard`).
    pub fn new(
        own: Vec<EmailAddress>,
        correspondents: Vec<Correspondent>,
        heard: &[Heard],
    ) -> Known {
        /// A domain's messages, over every address at it.
        struct Tally {
            messages: u32,
            first: Timestamp,
            last: Timestamp,
        }
        let mut tallies: HashMap<String, Tally> = HashMap::new();
        let mut at_domain: Vec<(String, &Heard)> = Vec::new();
        for heard in heard {
            // Text with no `@` is no address, and no domain wrote it.
            let Some((_, host)) = heard.address.rsplit_once('@') else {
                continue;
            };
            let domain = domain_of(host);
            let tally = tallies.entry(domain.clone()).or_insert(Tally {
                messages: 0,
                first: heard.first,
                last: heard.last,
            });
            tally.messages = tally.messages.saturating_add(heard.messages);
            tally.first = tally.first.min(heard.first);
            tally.last = tally.last.max(heard.last);
            at_domain.push((domain, heard));
        }
        let mut domains: Vec<String> = own
            .iter()
            .chain(correspondents.iter().map(|c| &c.address))
            .map(|address| domain_of(address.domain()))
            .chain(
                tallies
                    .into_iter()
                    .filter(|(_, tally)| {
                        tally.messages >= MESSAGES && tally.last.duration_since(tally.first) >= SPAN
                    })
                    .map(|(domain, _)| domain),
            )
            .filter(|domain| !public(domain))
            .collect();
        domains.sort();
        domains.dedup();
        let mut names = own_names(&at_domain, &own, &correspondents);
        let established = domains
            .into_iter()
            .map(|domain| {
                let read = read_as(&domain);
                Established {
                    looks: looks_like(&read),
                    label_looks: looks_like(label_of(&read).0),
                    names: names.remove(&domain).unwrap_or_default(), // it wrote under none of its own
                    domain,
                }
            })
            .collect();
        Known {
            own,
            correspondents,
            established,
        }
    }

    fn established(&self, domain: &str) -> bool {
        self.established
            .binary_search_by(|e| e.domain.as_str().cmp(domain))
            .is_ok()
    }
}

/// The display names each domain writes under as itself. A name is the domain's when one of its
/// addresses writes under it more often than under all others together (a notification service
/// writes under a different person's each time), when it holds more than notice words, and when
/// it is not a person's: not one of the correspondents', and none of its words is in the address
/// it came from (`grace.hopper@`).
fn own_names(
    at_domain: &[(String, &Heard)],
    own: &[EmailAddress],
    correspondents: &[Correspondent],
) -> HashMap<String, Vec<(String, String)>> {
    let people: HashSet<String> = correspondents
        .iter()
        .filter_map(|c| c.name.as_deref())
        .map(|name| name_key(&claimed(name)))
        .collect();
    let mine: HashSet<String> = own.iter().map(EmailAddress::key).collect();
    let mut totals: HashMap<String, u32> = HashMap::new();
    for (_, heard) in at_domain {
        let total = totals.entry(heard.address.to_lowercase()).or_default();
        *total = total.saturating_add(heard.messages);
    }
    let mut names: HashMap<String, Vec<(String, String)>> = HashMap::new();
    for (domain, heard) in at_domain {
        let address = heard.address.to_lowercase();
        let Some(written) = heard.name.as_deref().map(str::trim) else {
            continue;
        };
        let usual = totals
            .get(&address)
            .is_some_and(|total| heard.messages.saturating_mul(2) > *total);
        if !usual || mine.contains(&address) || written.contains('@') {
            continue;
        }
        let words = claimed(written);
        let key = name_key(&words);
        let local = address.rsplit_once('@').map_or("", |(local, _)| local);
        let persons = people.contains(&key)
            || words_of(written).iter().any(|word| word == "via")
            || words_of(written)
                .iter()
                .any(|word| word.chars().count() >= NAME_FROM && local.contains(word.as_str()));
        if persons || key.chars().count() < NAME_FROM {
            continue;
        }
        let held = names.entry(domain.clone()).or_default();
        if !held.iter().any(|(had, _)| *had == key) {
            held.push((key, written.to_owned()));
        }
    }
    names
}

/// The message as the judgement sees it.
#[derive(Debug, Clone, Copy)]
pub struct Sent<'a> {
    pub from: Option<&'a Address>,
    pub reply_to: &'a [Address],
    /// Everyone in To and Cc: a list's own address is among them.
    pub addressed: &'a [Address],
    /// What the receiving server's checks come to; `None` when it recorded none.
    pub standing: Option<Standing>,
    pub links: &'a [Link],
}

/// The addresses the person has spoken for.
#[derive(Debug, Clone, Copy, Default)]
pub struct Vouched<'a> {
    /// Those they said are fine, as addresses or `@domain`s. An address draws no warning at all.
    /// A domain draws none about who the sender is, and its lying links are still said. Neither
    /// counts for mail that fails its checks, since anyone can write an address in From.
    pub fine: &'a [String],
    /// Those they load remote images from: with the checks passing, the name they write under
    /// is not questioned.
    pub trusted: &'a [String],
}

/// One thing wrong. Each names the real address or the real site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Finding {
    /// The name of a sender the person knows, from a domain that is not theirs, with a second
    /// sign that something is wrong.
    ImitatesSender { name: String, address: String },
    /// A domain made to look like an established one.
    ImitatesDomain { real: String, address: String },
    /// A correspondent's name, from someone else.
    ImitatesContact { name: String, address: String },
    /// A public mail address writing as the person's own organisation.
    ImitatesOrganisation { domain: String, address: String },
    /// A link whose text names one site and goes to another.
    LinkLies { goes_to: String, claims: String },
    /// The display name shows an address that is not the one the mail came from.
    NameHoldsAddress { shown: String, address: String },
    /// The receiving server's checks failed: the address itself may be forged.
    FailedChecks { sender: String, address: String },
    /// Replies go to another domain, on mail that failed its checks.
    RepliesElsewhere { reply_to: String, address: String },
}

impl Finding {
    /// Where it stands among the findings: lower is worse.
    fn rank(&self) -> u8 {
        match self {
            Finding::ImitatesSender { .. }
            | Finding::ImitatesDomain { .. }
            | Finding::ImitatesContact { .. }
            | Finding::ImitatesOrganisation { .. } => 0,
            Finding::LinkLies { .. } => 1,
            Finding::NameHoldsAddress { .. } => 2,
            Finding::FailedChecks { .. } => 3,
            Finding::RepliesElsewhere { .. } => 4,
        }
    }
}

/// A host as it is compared: its registered domain in ASCII, or the whole of it when it has none.
fn domain_of(host: &str) -> String {
    // A host IDNA refuses is compared as it is written.
    let ascii = idna::domain_to_ascii(host).unwrap_or_else(|_| host.to_ascii_lowercase());
    registered(&ascii).unwrap_or(ascii)
}

/// What `text` looks like: characters that are drawn alike made one (UTS #39).
fn looks_like(text: &str) -> String {
    let lower = text.to_lowercase();
    skeleton(&lower).collect::<String>().to_lowercase()
}

/// A registered domain as a person reads it: an `xn--` label decoded.
fn read_as(domain: &str) -> String {
    idna::domain_to_unicode(domain).0
}

/// Whether one letter added, dropped, changed or swapped with its neighbour makes `a` into `b`.
fn one_edit(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let same = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[same..], &b[same..]);
    match (a.len(), b.len()) {
        (0, 0) => false,
        (n, m) if n == m => {
            a[1..] == b[1..] || (n > 1 && a[0] == b[1] && a[1] == b[0] && a[2..] == b[2..])
        }
        (n, m) if n == m + 1 => a[1..] == *b,
        (n, m) if m == n + 1 => b[1..] == *a,
        _ => false,
    }
}

/// Whether `domain` is drawn to be taken for `real`: the same letters to the eye, one letter off
/// a long name under the same ending, or the real name in other letters or beside the words of
/// its notices (`paypal-secure-login`). The same name spelled the same under another ending is
/// not: companies own those.
fn spelled_like(domain: &str, real: &Established) -> bool {
    let read = read_as(domain);
    if looks_like(&read) == real.looks {
        return true;
    }
    let (label, end) = label_of(&read);
    let real_read = read_as(&real.domain);
    let (theirs, their_end) = label_of(&real_read);
    if label == theirs {
        return false;
    }
    let list = words();
    let notice = |word: &str| list.notice_words.iter().any(|w| w == word);
    if theirs.chars().count() < NAME_FROM || notice(theirs) {
        return false;
    }
    if looks_like(label) == real.label_looks {
        return true;
    }
    let parts: Vec<&str> = label.split('-').collect();
    let beside_notices = parts.len() > 1
        && parts
            .iter()
            .any(|part| looks_like(part) == real.label_looks)
        && parts.iter().any(|part| notice(part));
    beside_notices || (end == their_end && theirs.len() >= ONE_EDIT_FROM && one_edit(label, theirs))
}

/// Whether anyone at all may have an address at `domain`.
fn public(domain: &str) -> bool {
    mail_domain::providers::public_mailbox(domain)
}

fn words_of(name: &str) -> Vec<String> {
    name.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// The words of a display name that name somebody: all but the notice words, as written.
fn claimed(name: &str) -> Vec<&str> {
    let list = words();
    name.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .filter(|word| {
            let lower = word.to_lowercase();
            !list.notice_words.contains(&lower)
        })
        .collect()
}

/// A name as it is compared: its words run together, as the eye takes them.
fn name_key(words: &[&str]) -> String {
    looks_like(&words.concat())
}

/// The address a display name shows, when it shows one.
fn address_in(name: &str) -> Option<EmailAddress> {
    name.split(|c: char| {
        c.is_whitespace() || matches!(c, '<' | '>' | '(' | ')' | '"' | '\'' | ',' | '[' | ']')
    })
    .filter(|word| word.contains('@'))
    .find_map(|word| {
        let word = word.trim_matches(['.', ':', ';']);
        // A word with an `@` that is no address shows none.
        word.parse::<EmailAddress>().ok()
    })
    .filter(|address| registered(address.domain()).is_some())
}

/// The imitation of someone the person knows: their organisation or their name.
fn person_imitated(from: &Address, sent: &Sent<'_>, known: &Known) -> Option<Finding> {
    let address = from.email.key();
    let domain = domain_of(from.email.domain());
    let name = from.name.as_deref().unwrap_or_default(); // no name says nothing

    let shown = words_of(name);
    if public(&domain) && shown.iter().any(|w| words().staff_words.contains(w)) {
        let own = known.own.iter().map(|a| domain_of(a.domain()));
        let organisation = own.filter(|d| !public(d)).find(|d| {
            let (label, _) = label_of(d);
            label.len() >= 3 && shown.iter().any(|word| word == label)
        });
        if let Some(organisation) = organisation {
            return Some(Finding::ImitatesOrganisation {
                domain: organisation,
                address,
            });
        }
    }

    // A name alone is no sign: a colleague writes from a private address under their own name.
    // It is one when the letters are not the ones they look like, or when the mail also asks to
    // be answered somewhere else.
    let elsewhere = sent
        .reply_to
        .iter()
        .any(|reply| domain_of(reply.email.domain()) != domain);
    let written = name.trim().to_lowercase();
    known.correspondents.iter().find_map(|correspondent| {
        let real = correspondent.name.as_deref()?.trim();
        let lower = real.to_lowercase();
        if real.is_empty() || looks_like(&written) != looks_like(&lower) {
            return None;
        }
        let disguised = written != lower && !written.as_str().is_single_script();
        (disguised || (written == lower && elsewhere)).then(|| Finding::ImitatesContact {
            name: real.to_owned(),
            address: address.clone(),
        })
    })
}

/// The domains the recipients are at, which a list's replies commonly go to.
fn addressed_domains(sent: &Sent<'_>) -> Vec<String> {
    sent.addressed
        .iter()
        .map(|to| domain_of(to.email.domain()))
        .collect()
}

/// The first of Reply-To at a domain that is neither the sender's nor a recipient's.
fn reply_elsewhere<'a>(sent: &Sent<'a>, domain: &str) -> Option<&'a Address> {
    let listed = addressed_domains(sent);
    sent.reply_to.iter().find(|reply| {
        let theirs = domain_of(reply.email.domain());
        theirs != domain && !listed.contains(&theirs)
    })
}

/// Whether a link's text names `real` and the link goes somewhere else.
fn links_claim(sent: &Sent<'_>, real: &str) -> bool {
    sent.links.iter().any(|link| {
        let goes_to = match destination(&link.text, &link.href) {
            Destination::Web { registered, .. } => registered,
            Destination::Lies { goes_to, .. } => goes_to,
            Destination::Other(_) => return false,
        };
        goes_to != real && named_domains(&link.text).iter().any(|named| named == real)
    })
}

/// The established sender whose name this one writes under: by its own display name, or by the
/// name of its domain. With the domain, what the finding calls it. `second` says whether
/// something else is wrong with the message where the real domain is this one.
fn name_borrowed(name: &str, known: &Known, second: impl Fn(&str) -> bool) -> Option<String> {
    let borrowed = claimed(name);
    let key = name_key(&borrowed);
    if key.chars().count() < NAME_FROM {
        return None;
    }
    known.established.iter().find_map(|real| {
        let own_name = real
            .names
            .iter()
            .find(|(had, _)| *had == key)
            .map(|(_, written)| written.clone());
        let read = read_as(&real.domain);
        let label = label_of(&read).0.replace('-', "");
        let by_label = label.chars().count() >= NAME_FROM
            && !words().notice_words.contains(&label)
            && looks_like(&label) == key;
        let shown = own_name.or_else(|| by_label.then(|| borrowed.join(" ")))?;
        second(&real.domain).then_some(shown)
    })
}

/// Who a sender at a domain that is not established imitates: by the domain's spelling, by a
/// person's name or organisation, or by a sender's name. A domain anyone may have an address at
/// imitates nobody by its spelling.
fn imitation(
    from: &Address,
    sent: &Sent<'_>,
    known: &Known,
    vouched: &Vouched<'_>,
) -> Option<Finding> {
    let address = from.email.key();
    let domain = domain_of(from.email.domain());
    let name = from.name.as_deref().unwrap_or_default(); // no name says nothing
    // Someone at an established domain imitates no other like it.
    let stranger = !known.established(&domain);
    let open = public(&domain);
    let spelled = (stranger && !open)
        .then(|| {
            known
                .established
                .iter()
                .find(|real| spelled_like(&domain, real))
        })
        .flatten();
    if let Some(real) = spelled {
        return Some(Finding::ImitatesDomain {
            real: read_as(&real.domain),
            address,
        });
    }
    if let Some(person) = person_imitated(from, sent, known) {
        return Some(person);
    }
    if !stranger {
        return None;
    }

    let wrong =
        sent.standing == Some(Standing::Failed) || open || reply_elsewhere(sent, &domain).is_some();
    let second = |real: &str| wrong || links_claim(sent, real);

    let read = read_as(&domain);
    let label = label_of(&read).0;
    let sister = (!open)
        .then(|| {
            known
                .established
                .iter()
                .find(|real| label_of(&read_as(&real.domain)).0 == label && second(&real.domain))
        })
        .flatten();
    if let Some(real) = sister {
        return Some(Finding::ImitatesDomain {
            real: read_as(&real.domain),
            address,
        });
    }

    // A fine address gets here only with mail that failed its checks, which is said of it below;
    // its name is not questioned besides.
    let excused = vouched
        .fine
        .iter()
        .any(|f| f.eq_ignore_ascii_case(&address))
        || (listed(vouched.trusted, &address) && sent.standing == Some(Standing::Passed));
    if excused {
        return None;
    }
    name_borrowed(name, known, second).map(|name| Finding::ImitatesSender { name, address })
}

/// Whether `site` is established, or the person's own.
fn worth_imitating(site: &str, known: &Known) -> bool {
    known.established(site) || known.own.iter().any(|a| domain_of(a.domain()) == site)
}

/// What is wrong with `sent`, worst first. Empty when nothing is.
pub fn findings(sent: &Sent<'_>, known: &Known, vouched: &Vouched<'_>) -> Vec<Finding> {
    let mut found = Vec::new();
    let failed = sent.standing == Some(Standing::Failed);
    let from = sent.from;
    let address = from.map(|from| from.email.key());
    let own = address
        .as_ref()
        .is_some_and(|address| known.own.iter().any(|a| a.key() == *address));
    let called_fine = address
        .as_ref()
        .is_some_and(|address| vouched.fine.iter().any(|f| f.eq_ignore_ascii_case(address)));
    if called_fine && !failed {
        return found;
    }
    // A domain's word covers who its senders are, never where their links go.
    let domain_fine = !failed
        && address
            .as_ref()
            .is_some_and(|address| listed(vouched.fine, address));
    let domain = from.map(|from| domain_of(from.email.domain()));

    if let (Some(from), Some(address), Some(domain)) = (from, &address, &domain) {
        let name = from.name.as_deref().unwrap_or_default(); // no name says nothing
        let acquainted = known
            .correspondents
            .iter()
            .any(|c| c.address.key() == *address);
        // Someone the person already writes to imitates nobody, and neither does the person.
        if !own && !acquainted && !domain_fine {
            found.extend(imitation(from, sent, known, vouched));
            // A list or a relay writes "ada@example.org via Team" and means no disguise.
            if let Some(shown) = address_in(name)
                && domain_of(shown.domain()) != *domain
                && !words_of(name).iter().any(|word| word == "via")
            {
                found.push(Finding::NameHoldsAddress {
                    shown: shown.key(),
                    address: address.clone(),
                });
            }
        }
        if failed {
            let sender = if name.trim().is_empty() {
                address.clone()
            } else {
                name.trim().to_owned()
            };
            found.push(Finding::FailedChecks {
                sender,
                address: address.clone(),
            });
            if let Some(reply) = reply_elsewhere(sent, domain) {
                found.push(Finding::RepliesElsewhere {
                    reply_to: reply.email.key(),
                    address: address.clone(),
                });
            }
        }
    }

    for link in sent.links {
        let Destination::Lies { goes_to, claims } = destination(&link.text, &link.href) else {
            continue;
        };
        // A newsletter counts clicks through a mailing service, so the sites its text names are
        // not where its links go. In mail that passed its checks only a link that claims a site
        // worth imitating, and not the sender's own, is a sign, unless it goes to the same name
        // under another ending the person also hears from. Following any of them still asks.
        let ordinary = sent.standing == Some(Standing::Passed)
            && (domain.as_ref() == Some(&claims)
                || !worth_imitating(&claims, known)
                || (same_name(&claims, &goes_to) && known.established(&goes_to)));
        let lie = Finding::LinkLies { goes_to, claims };
        if !ordinary && !found.contains(&lie) {
            found.push(lie);
        }
    }

    found.sort_by_key(Finding::rank);
    found
}

#[cfg(test)]
mod tests;
