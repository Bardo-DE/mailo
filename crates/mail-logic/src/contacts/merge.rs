//! Several cards of one person as one card, and which cards look to be of one person.
//!
//! Nothing is left out. What a card has one of (a name, an organisation, a birthday) keeps the
//! first card's, and what another card says differently is written into the note; what a card
//! may have several of (addresses, numbers, postal addresses, every property nothing here
//! reads) is the union of all of them.

use mail_domain::pim::line::{ContentLine, unescape};
use mail_domain::pim::vcard::{Card, Details, Version};
use std::collections::BTreeMap;

/// The property a merged card of a synced book carries until its server has taken it, so that
/// what the merge added is not lost on the way there (`mail_core::runtime::books`).
pub const MERGED: &str = "X-MAILO-MERGED";

/// A line of a card whose merge was undone after its server had taken it, one for each property
/// the merge brought that the editor does not show: `NAME:value`, to be taken off the server's.
pub const TAKE_OFF: &str = "X-MAILO-TAKE-OFF";

/// A second photo, kept on the card beside the one it shows.
const OTHER_PHOTO: &str = "X-MAILO-PHOTO";

/// Properties a card has one of (RFC 6350 §6): a different second one goes into the note.
const ONE_OF: [&str; 3] = ["BDAY", "ANNIVERSARY", "GENDER"];

/// `first` with everything `rest` says added to it. The `UID` is `first`'s.
pub fn merged(first: &Card, rest: &[Card]) -> Card {
    let mut out = first.clone();
    out.version = Version::V4_0;
    out.revision = None;
    let mut also: Vec<String> = Vec::new();
    let mut organisations: Vec<String> = Vec::new();
    let mut notes: Vec<String> = out.note.iter().cloned().collect();
    let mut facts: Vec<String> = Vec::new();
    for (at, card) in rest.iter().enumerate() {
        if let Some(name) = card.display_name() {
            match out.display_name() {
                None => out.formatted_name = Some(name),
                Some(held) => {
                    if held.to_lowercase() != name.to_lowercase()
                        && !also.iter().any(|a| a.to_lowercase() == name.to_lowercase())
                    {
                        also.push(name);
                    }
                }
            }
        }
        if out.name.is_none() {
            out.name.clone_from(&card.name);
        }
        for email in &card.emails {
            match out
                .emails
                .iter_mut()
                .find(|held| held.address.eq_ignore_ascii_case(&email.address))
            {
                Some(held) => {
                    for kind in &email.kinds {
                        if !held.kinds.contains(kind) {
                            held.kinds.push(kind.clone());
                        }
                    }
                }
                None => {
                    let mut email = email.clone();
                    // The first card's preference stands.
                    email.pref = None;
                    out.emails.push(email);
                }
            }
        }
        for phone in &card.phones {
            match out
                .phones
                .iter_mut()
                .find(|held| held.number.trim() == phone.number.trim())
            {
                Some(held) => {
                    for kind in &phone.kinds {
                        if !held.kinds.contains(kind) {
                            held.kinds.push(kind.clone());
                        }
                    }
                }
                None => {
                    let mut phone = phone.clone();
                    phone.pref = None;
                    out.phones.push(phone);
                }
            }
        }
        if !card.org.is_empty() {
            if out.org.is_empty() {
                out.org.clone_from(&card.org);
            } else if out.org != card.org {
                let said = card.org.join(", ");
                if !organisations.contains(&said) {
                    organisations.push(said);
                }
            }
        }
        if let Some(note) = &card.note
            && !notes.iter().any(|held| held.contains(note.as_str()))
        {
            notes.push(note.clone());
        }
        match (&out.photo, &card.photo) {
            (None, Some(photo)) => out.photo = Some(photo.clone()),
            (Some(held), Some(photo)) if held != photo => {
                let line = ContentLine::new(OTHER_PHOTO, photo.clone());
                if !out.other.contains(&line) {
                    out.other.push(line);
                }
            }
            _ => {}
        }
        add_lines(&mut out, card, at, &mut facts);
    }
    if !also.is_empty() {
        notes.push(format!("Also known as: {}", also.join("; ")));
    }
    if !organisations.is_empty() {
        notes.push(format!("Also at: {}", organisations.join("; ")));
    }
    notes.extend(facts);
    out.note = (!notes.is_empty()).then(|| notes.join("\n\n"));
    out
}

/// The properties of `card` that nothing here reads, added to `out`'s where `out` has no line of
/// the same name and value. A group prefix (`item1.`) `out` uses already is renamed, so one
/// card's label does not name another's line.
fn add_lines(out: &mut Card, card: &Card, at: usize, facts: &mut Vec<String>) {
    let taken: Vec<String> = out.other.iter().filter_map(|l| l.group.clone()).collect();
    for line in &card.other {
        if line.name == MERGED
            || out
                .other
                .iter()
                .any(|held| held.name == line.name && held.value == line.value)
        {
            continue;
        }
        if ONE_OF.contains(&line.name.as_str())
            && out.other.iter().any(|held| held.name == line.name)
        {
            let said = format!("{}: {}", line.name, unescape(&line.value));
            if !facts.contains(&said) {
                facts.push(said);
            }
            continue;
        }
        let mut line = line.clone();
        if let Some(group) = &line.group
            && taken.contains(group)
        {
            line.group = Some(format!("m{at}{group}"));
        }
        out.other.push(line);
    }
}

/// The lines that mark for taking off ([`TAKE_OFF`]) what `merged` holds and `before`, the card
/// that stayed as it was, did not.
pub fn brought(before: &Card, merged: &Card) -> Vec<ContentLine> {
    merged
        .other
        .iter()
        .filter(|line| line.name != MERGED)
        .filter(|line| !before.other.iter().any(|held| same(held, line)))
        .map(|line| ContentLine::new(TAKE_OFF, format!("{}:{}", line.name, line.value)))
        .collect()
}

/// `server` without the properties `edited` marks for taking off. One the server has since given
/// another value stays.
pub fn taken_off(mut server: Card, edited: &Card) -> Card {
    server.other.retain(|line| {
        let said = format!("{}:{}", line.name, line.value);
        !edited
            .other
            .iter()
            .any(|mark| mark.name == TAKE_OFF && mark.value == said)
    });
    server
}

fn same(a: &ContentLine, b: &ContentLine) -> bool {
    a.name == b.name && a.value == b.value
}

/// What undoing a merge puts back in the fields the editor shows: `before`, the card as it was,
/// with whatever changed from `merged`, what the merge made of it, to `now`, what it says today.
/// So a change its server made in between is not undone with the merge.
pub fn undone(before: Details, merged: &Details, now: &Details) -> Details {
    fn field<T: PartialEq + Clone>(before: T, merged: &T, now: &T) -> T {
        if now == merged { before } else { now.clone() }
    }
    fn list<T: PartialEq + Clone>(mut before: Vec<T>, merged: &[T], now: &[T]) -> Vec<T> {
        before.retain(|held| !merged.contains(held) || now.contains(held));
        for added in now {
            if !merged.contains(added) && !before.contains(added) {
                before.push(added.clone());
            }
        }
        before
    }
    Details {
        name: field(before.name, &merged.name, &now.name),
        emails: list(before.emails, &merged.emails, &now.emails),
        phones: list(before.phones, &merged.phones, &now.phones),
        postal: list(before.postal, &merged.postal, &now.postal),
        org: field(before.org, &merged.org, &now.org),
        note: field(before.note, &merged.note, &now.note),
        photo: field(before.photo, &merged.photo, &now.photo),
    }
}

/// Which of these sets of addresses share one, directly or through another: each set's place in
/// `cards`, for those that share with at least one other, in `cards`' order.
pub fn sharing(cards: &[&[String]]) -> Vec<Vec<usize>> {
    fn root(parent: &mut [usize], mut at: usize) -> usize {
        while parent[at] != at {
            parent[at] = parent[parent[at]];
            at = parent[at];
        }
        at
    }
    let mut parent: Vec<usize> = (0..cards.len()).collect();
    let mut holder: BTreeMap<String, usize> = BTreeMap::new();
    for (at, addresses) in cards.iter().enumerate() {
        for address in *addresses {
            let first = *holder.entry(address.to_lowercase()).or_insert(at);
            let (a, b) = (root(&mut parent, first), root(&mut parent, at));
            parent[a.max(b)] = a.min(b);
        }
    }
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for at in 0..cards.len() {
        let top = root(&mut parent, at);
        groups.entry(top).or_default().push(at);
    }
    groups.into_values().filter(|g| g.len() > 1).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::pim::vcard;

    fn card(text: &str) -> Card {
        vcard::parse(&format!(
            "BEGIN:VCARD\r\nVERSION:4.0\r\n{text}END:VCARD\r\n"
        ))
        .remove(0)
    }

    #[test]
    fn a_merge_keeps_every_address_number_note_and_property() {
        let first = card(
            "UID:a\r\nFN:Ada Lovelace\r\nEMAIL;TYPE=work:ada@example.test\r\nTEL:1\r\n\
             ORG:Engines\r\nNOTE:First.\r\nBDAY:18151210\r\nitem1.URL:https://a.example.test\r\n\
             item1.X-ABLABEL:Blog\r\n",
        );
        let second = card(
            "UID:b\r\nFN:Ada King\r\nEMAIL:ADA@example.test\r\nEMAIL:ada@home.example.test\r\n\
             TEL:1\r\nTEL:2\r\nADR;TYPE=home:;;1 Square;London;;;\r\nORG:Society\r\n\
             NOTE:Second.\r\nBDAY:18151211\r\nitem1.URL:https://b.example.test\r\n\
             item1.X-ABLABEL:Home\r\nPHOTO:data:image/png;base64,AAAA\r\n",
        );
        let out = merged(&first, std::slice::from_ref(&second));
        assert_eq!(out.uid.as_deref(), Some("a"));
        assert_eq!(out.formatted_name.as_deref(), Some("Ada Lovelace"));
        let emails: Vec<&str> = out.emails.iter().map(|e| e.address.as_str()).collect();
        assert_eq!(emails, ["ada@example.test", "ada@home.example.test"]);
        let phones: Vec<&str> = out.phones.iter().map(|p| p.number.as_str()).collect();
        assert_eq!(phones, ["1", "2"]);
        assert_eq!(out.postal().len(), 1);
        assert_eq!(out.org, ["Engines"]);
        assert_eq!(out.photo.as_deref(), Some("data:image/png;base64,AAAA"));
        let note = out.note.clone().unwrap_or_default();
        for said in ["First.", "Second.", "Ada King", "Society", "BDAY: 18151211"] {
            assert!(note.contains(said), "{said:?} missing from {note:?}");
        }
        // Each address keeps its own label.
        let text = vcard::write(&out);
        let back = vcard::parse(&text).remove(0);
        let groups: Vec<(String, String)> = back
            .other
            .iter()
            .filter_map(|l| Some((l.group.clone()?, l.value.clone())))
            .collect();
        let of = |value: &str| {
            groups
                .iter()
                .find(|(_, v)| v == value)
                .map(|(g, _)| g.clone())
        };
        assert_eq!(of("https://a.example.test"), of("Blog"));
        assert_eq!(of("https://b.example.test"), of("Home"));
        assert_ne!(of("Blog"), of("Home"));
    }

    #[test]
    fn cards_sharing_an_address_are_found_through_a_third() {
        let held: Vec<Vec<String>> = [
            &["a@x.test"][..],
            &["b@x.test"][..],
            &["A@X.test", "c@x.test"][..],
            &["c@x.test"][..],
            &[][..],
        ]
        .iter()
        .map(|set| set.iter().map(|s| (*s).to_owned()).collect())
        .collect();
        let sets: Vec<&[String]> = held.iter().map(Vec::as_slice).collect();
        assert_eq!(sharing(&sets), [vec![0, 2, 3]]);
    }
}
