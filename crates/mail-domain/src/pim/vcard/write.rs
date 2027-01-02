//! Writing cards: as vCard 4.0, or as 3.0 for a server that takes no newer.

use super::{Card, Name, Version};
use crate::pim::line::{self, ContentLine, escape};

/// One card as RFC 6350 text, CRLF line endings, folded at 75 octets.
///
/// `FN` is required in 4.0, so a card without one is given its display name, else its first
/// address, else an empty one — which is still a valid card, where omitting it is not.
pub fn write(card: &Card) -> String {
    write_as(card, Version::V4_0)
}

/// [`write`] in `version`; 2.1 is written as 3.0, the oldest written here. A 3.0 card (RFC 2426)
/// says the same: it has the `N` that version requires, a preferred address or number is
/// `TYPE=pref`, and a photo written into the card is `ENCODING=b`.
pub fn write_as(card: &Card, version: Version) -> String {
    let old = match version {
        Version::V2_1 | Version::V3_0 => true,
        Version::V4_0 => false,
    };
    let fallback = card
        .display_name()
        .or_else(|| card.emails.first().map(|e| e.address.clone()))
        .unwrap_or_default();
    let mut lines = vec![
        ContentLine::new("BEGIN", "VCARD"),
        ContentLine::new("VERSION", if old { "3.0" } else { "4.0" }),
    ];
    if let Some(uid) = &card.uid {
        lines.push(ContentLine::new("UID", escape(uid)));
    }
    if let Some(kind) = &card.kind {
        lines.push(ContentLine::new("KIND", kind.as_str()));
    }
    let said = card.formatted_name.as_deref().unwrap_or(&fallback);
    lines.push(ContentLine::new("FN", escape(said)));
    if let Some(name) = &card.name {
        lines.push(ContentLine::new("N", structured(name)));
    } else if old {
        // Which part of the name is the family's is not known: it is all given.
        lines.push(ContentLine::new("N", format!(";{};;;", escape(said))));
    }
    for email in &card.emails {
        // `internet` said "an e-mail address" in 2.1 and 3.0, which in 4.0 every EMAIL is.
        let kinds: Vec<&str> = email
            .kinds
            .iter()
            .map(String::as_str)
            .filter(|k| old || *k != "internet")
            .collect();
        lines.push(typed(
            ContentLine::new("EMAIL", escape(&email.address)),
            &kinds,
            email.pref,
            version,
        ));
    }
    for phone in &card.phones {
        let kinds: Vec<&str> = phone.kinds.iter().map(String::as_str).collect();
        // `VALUE=text`: a number as someone typed it, spaces and brackets included, is not a
        // `tel:` URI, and 4.0 allows text for exactly that reason.
        // 3.0 has no `VALUE=text` for `TEL`: its numbers are text as they stand.
        let line = ContentLine::new("TEL", escape(&phone.number));
        let line = match old {
            true => line,
            false => line.with("VALUE", &["text"]),
        };
        lines.push(typed(line, &kinds, phone.pref, version));
    }
    if !card.org.is_empty() {
        let parts: Vec<String> = card.org.iter().map(|p| escape(p)).collect();
        lines.push(ContentLine::new("ORG", parts.join(";")));
    }
    if let Some(note) = &card.note {
        lines.push(ContentLine::new("NOTE", escape(note)));
    }
    if let Some(photo) = &card.photo {
        lines.push(match old {
            true => photo_3(photo),
            false => ContentLine::new("PHOTO", photo.clone()),
        });
    }
    if let Some(rev) = &card.revision {
        lines.push(ContentLine::new("REV", rev.clone()));
    }
    // A URI, not text: written as it was read, with no escaping (RFC 6350 §6.6.5). Only a group
    // has members; a `MEMBER` on anything else rides in `other`, where the reader left it.
    if card.is_group() {
        lines.extend(
            card.members
                .iter()
                .map(|uri| ContentLine::new("MEMBER", uri.clone())),
        );
    }
    lines.extend(card.other.iter().cloned());
    lines.push(ContentLine::new("END", "VCARD"));
    lines.iter().map(line::write).collect()
}

/// Several cards, one after another, as one `.vcf` file holds them.
pub fn write_all(cards: &[Card]) -> String {
    cards.iter().map(write).collect()
}

fn typed(mut line: ContentLine, kinds: &[&str], pref: Option<u8>, version: Version) -> ContentLine {
    let mut kinds = kinds.to_vec();
    let mut number = None;
    match version {
        Version::V4_0 => number = pref,
        // 3.0 ranks nothing: only the first choice can be said.
        Version::V2_1 | Version::V3_0 => {
            if pref == Some(1) {
                kinds.push("pref");
            }
        }
    }
    if !kinds.is_empty() {
        line = line.with("TYPE", &kinds);
    }
    if let Some(number) = number {
        line = line.with("PREF", &[&number.to_string()]);
    }
    line
}

/// `PHOTO` as 3.0 has it: a picture written into the card as base64 under its type, else a link.
fn photo_3(photo: &str) -> ContentLine {
    let inline = photo
        .strip_prefix("data:image/")
        .and_then(|rest| rest.split_once(";base64,"));
    match inline {
        Some((subtype, data)) => ContentLine::new("PHOTO", data.to_owned())
            .with("ENCODING", &["b"])
            .with("TYPE", &[&subtype.to_ascii_uppercase()]),
        None => ContentLine::new("PHOTO", photo.to_owned()).with("VALUE", &["uri"]),
    }
}

fn structured(name: &Name) -> String {
    [
        &name.family,
        &name.given,
        &name.additional,
        &name.prefixes,
        &name.suffixes,
    ]
    .iter()
    .map(|part| escape(part))
    .collect::<Vec<_>>()
    .join(";")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pim::vcard::{details_of, parse};

    #[test]
    fn a_card_written_as_3_0_says_all_the_editor_shows() {
        let card = parse(
            "BEGIN:VCARD\r\nVERSION:4.0\r\nUID:u\r\nFN:Ada Lovelace\r\n\
             EMAIL;TYPE=work;PREF=1:ada@example.test\r\nEMAIL:ada@home.test\r\n\
             TEL;VALUE=text;TYPE=cell:+44 (0) 1\r\nADR;TYPE=home:;;1 Square;London;;N1;UK\r\n\
             ORG:Engines\r\nNOTE:One\\ntwo\\, three\r\nPHOTO:data:image/png;base64,AAAA\r\n\
             BDAY:18151210\r\nEND:VCARD\r\n",
        )
        .remove(0);
        let text = write_as(&card, Version::V3_0);
        assert!(text.contains("\r\nVERSION:3.0\r\n"), "{text}");
        assert!(text.contains("\r\nN:;Ada Lovelace;;;\r\n"), "{text}");
        assert!(text.contains("\r\nBDAY:18151210\r\n"), "{text}");
        assert!(!text.contains("VALUE=text"), "{text}");
        let back = parse(&text).remove(0);
        assert_eq!(details_of(&back), details_of(&card), "{text}");
        assert_eq!(back.emails[0].pref, Some(1), "{text}");
    }
}
