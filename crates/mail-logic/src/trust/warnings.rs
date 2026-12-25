//! What is wrong with a message's sender and links, worst first: what the warning at the head of
//! a message says.
//!
//! A warning seen daily is ignored, so each finding needs a sign that ordinary mail does not
//! give. Nothing is looked up anywhere: the judgement is over the message, what the receiving
//! server checked, and the person's own addresses and correspondents.

use super::words::words;
use super::{Destination, Link, destination, registered, spoof};
use crate::auth::Standing;
use mail_domain::{Address, EmailAddress};
use unicode_security::{MixedScript, skeleton};

/// How long a domain's own label must be before a single changed letter reads as an imitation:
/// short names differ by a letter from too many honest ones.
const ONE_EDIT_FROM: usize = 6;

/// Someone the person wrote to, or keeps in their contacts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Correspondent {
    pub address: EmailAddress,
    pub name: Option<String>,
}

/// Who the person is and whom they know: what an imitation is an imitation of.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Known {
    /// The person's own addresses.
    pub own: Vec<EmailAddress>,
    /// Those they wrote to or entered, never those only received from: a stranger's mail must
    /// not make its own sender someone known.
    pub correspondents: Vec<Correspondent>,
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

/// One thing wrong. Each names the real address or the real site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Finding {
    /// A name or a domain made to look like a brand's.
    ImitatesBrand { brand: String, address: String },
    /// A domain made to look like the person's own or a correspondent's.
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
            Finding::ImitatesBrand { .. }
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

/// The first label of a domain and what follows it.
fn label_of(domain: &str) -> (&str, &str) {
    domain.split_once('.').unwrap_or((domain, ""))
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

/// Whether `domain` is made to be taken for `real`. A sister domain (the same name under another
/// ending) is not: companies own those.
fn imitates(domain: &str, real: &str) -> bool {
    if domain == real {
        return false;
    }
    if looks_like(&read_as(domain)) == looks_like(&read_as(real)) {
        return true;
    }
    let ((label, end), (theirs, their_end)) = (label_of(domain), label_of(real));
    end == their_end && theirs.len() >= ONE_EDIT_FROM && one_edit(label, theirs)
}

/// Whether anyone at all may have an address at `domain`.
fn public(domain: &str) -> bool {
    mail_domain::providers::claiming(domain).is_some()
}

fn words_of(name: &str) -> Vec<String> {
    name.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// The brand the sender claims to be and is not, by its domain's spelling or by its name.
fn brand_imitated(name: &str, domain: &str) -> Option<String> {
    let brands = mail_domain::providers::brands();
    if brands
        .iter()
        .any(|brand| brand.domains.iter().any(|d| d == domain))
    {
        return None;
    }
    let unicode = read_as(domain);
    let (label, _) = label_of(&unicode);
    let list = words();
    // The domain: a brand's name drawn with other letters (`paypa1`), or spelled out beside the
    // words of its notices (`paypal-secure-login`).
    let spelled = brands.iter().find(|brand| {
        let wanted = looks_like(&brand.word);
        if label != brand.word && looks_like(label) == wanted {
            return true;
        }
        let parts: Vec<&str> = label.split('-').collect();
        parts.len() > 1
            && parts.iter().any(|part| looks_like(part) == wanted)
            && parts
                .iter()
                .any(|part| list.brand_words.iter().any(|w| w == *part))
    });
    if let Some(brand) = spelled {
        return Some(brand.name.clone());
    }
    // The name: the brand and nothing but its notices' words. A country's own domain of exactly
    // the brand's name (`amazon.es`) is the brand's.
    let claimed = spoof(Some(name), &format!("x@{domain}"))?;
    let named = words_of(name);
    let only_theirs = named.iter().all(|word| {
        brands.iter().any(|brand| brand.word == *word) || list.brand_words.iter().any(|w| w == word)
    });
    let (_, end) = label_of(domain);
    let country = end.len() == 2 || end.split_once('.').is_some_and(|(_, cc)| cc.len() == 2);
    let own_country = country && brands.iter().any(|brand| brand.word == label);
    (only_theirs && !own_country).then(|| claimed.brand.to_owned())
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

/// The imitation of someone the person knows: their domain, their organisation or their name.
fn person_imitated(from: &Address, sent: &Sent<'_>, known: &Known) -> Option<Finding> {
    let address = from.email.key();
    let domain = domain_of(from.email.domain());
    let name = from.name.as_deref().unwrap_or_default(); // no name says nothing

    let own = known.own.iter().map(|a| domain_of(a.domain()));
    let theirs = known
        .correspondents
        .iter()
        .map(|c| domain_of(c.address.domain()));
    let protected: Vec<String> = own.clone().chain(theirs).filter(|d| !public(d)).collect();
    // Someone already at this domain is no imitation of another like it.
    if !protected.contains(&domain)
        && let Some(real) = protected.iter().find(|real| imitates(&domain, real))
    {
        return Some(Finding::ImitatesDomain {
            real: read_as(real),
            address,
        });
    }

    let shown = words_of(name);
    if public(&domain) && shown.iter().any(|w| words().staff_words.contains(w)) {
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

/// Whether `site` is a brand's, or the domain of the person or of someone they know.
fn worth_imitating(site: &str, known: &Known) -> bool {
    let brands = mail_domain::providers::brands();
    let people = known
        .own
        .iter()
        .chain(known.correspondents.iter().map(|c| &c.address));
    brands
        .iter()
        .any(|brand| brand.domains.iter().any(|domain| domain == site))
        || people
            .map(|a| domain_of(a.domain()))
            .any(|domain| domain == site)
}

/// What is wrong with `sent`, worst first. Empty when nothing is.
///
/// `fine` are the addresses the person said are fine, which silences the warning for that exact
/// address, and not for mail that fails its checks: anyone can write an address in From.
pub fn findings(sent: &Sent<'_>, known: &Known, fine: &[String]) -> Vec<Finding> {
    let mut found = Vec::new();
    let failed = sent.standing == Some(Standing::Failed);
    let from = sent.from;
    let address = from.map(|from| from.email.key());
    let own = address
        .as_ref()
        .is_some_and(|address| known.own.iter().any(|a| a.key() == *address));
    let called_fine = address
        .as_ref()
        .is_some_and(|address| fine.iter().any(|f| f.eq_ignore_ascii_case(address)));
    if called_fine && !failed {
        return found;
    }
    let domain = from.map(|from| domain_of(from.email.domain()));

    if let (Some(from), Some(address), Some(domain)) = (from, &address, &domain) {
        let name = from.name.as_deref().unwrap_or_default(); // no name says nothing
        let acquainted = known
            .correspondents
            .iter()
            .any(|c| c.address.key() == *address);
        // Someone the person already writes to imitates nobody, and neither does the person.
        if !own && !acquainted {
            let imitated = brand_imitated(name, domain)
                .map(|brand| Finding::ImitatesBrand {
                    brand,
                    address: address.clone(),
                })
                .or_else(|| person_imitated(from, sent, known));
            found.extend(imitated);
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
            let listed: Vec<String> = sent
                .addressed
                .iter()
                .map(|to| domain_of(to.email.domain()))
                .collect();
            if let Some(reply) = sent.reply_to.iter().find(|reply| {
                let theirs = domain_of(reply.email.domain());
                theirs != *domain && !listed.contains(&theirs)
            }) {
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
        // worth imitating, and not the sender's own, is a sign. Following any of them still asks.
        let ordinary = sent.standing == Some(Standing::Passed)
            && (domain.as_ref() == Some(&claims) || !worth_imitating(&claims, known));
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
