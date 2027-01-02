//! The CSV another address book exports, read into cards: Google Contacts' columns (both the
//! older `Given Name` ones and the newer `First Name` ones) and Outlook's.
//!
//! The file is another program's, or nobody's: it is read within [`MAX_BYTES`], [`MAX_ROWS`]
//! and a limit for each field, control characters are taken out of every value, and a row past
//! a limit is counted as skipped rather than read in part.

use mail_domain::pim::Postal;
use mail_domain::pim::line::{ContentLine, escape};
use mail_domain::pim::vcard::{Card, Email, Name, Phone};

/// The largest file read.
pub const MAX_BYTES: usize = 16 * 1024 * 1024;

/// The most contacts read from one file.
pub const MAX_ROWS: usize = 20_000;

/// The most columns a header may name.
const MAX_COLUMNS: usize = 512;

/// The longest one value may be, in bytes.
const MAX_FIELD: usize = 16 * 1024;

/// The most addresses, or numbers, one contact may have.
const MAX_VALUES: usize = 50;

/// What a file held.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sheet {
    /// A card for each row that says a name or an address.
    pub cards: Vec<Card>,
    /// Rows that said neither, or could not be read, or came past a limit.
    pub skipped: usize,
}

/// Why a contact export was not read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SheetError {
    #[error("the file is larger than {} MB", MAX_BYTES / (1024 * 1024))]
    TooLarge,
}

/// `bytes` as a contact export. `None` when its first line is not the header of one, such as a
/// vCard file's.
pub fn read(bytes: &[u8]) -> Result<Option<Sheet>, SheetError> {
    // The header is told apart before the whole file is decoded.
    let head = decode(&bytes[..bytes.len().min(MAX_FIELD)]);
    let first = head.lines().next().unwrap_or_default(); // an empty file has no header
    let delimiter = delimiter_of(first);
    if Columns::of(&header_of(first, delimiter)).is_none() {
        return Ok(None);
    }
    if bytes.len() > MAX_BYTES {
        return Err(SheetError::TooLarge);
    }
    let text = decode(bytes);
    let mut records = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(delimiter)
        .from_reader(text.as_bytes())
        .into_records();
    let Some(Ok(header)) = records.next() else {
        return Ok(None);
    };
    let header: Vec<String> = header.iter().take(MAX_COLUMNS).map(normalise).collect();
    let Some(columns) = Columns::of(&header) else {
        return Ok(None);
    };
    let mut sheet = Sheet::default();
    for (at, record) in records.enumerate() {
        let card = match record {
            Ok(record) if at < MAX_ROWS && record.iter().all(|v| v.len() <= MAX_FIELD) => {
                columns.card(&record)
            }
            _ => None,
        };
        match card {
            Some(card) => sheet.cards.push(card),
            None => sheet.skipped += 1,
        }
    }
    Ok(Some(sheet))
}

/// UTF-8, or what a byte order mark says, or the Windows-1252 an older export is written in.
fn decode(bytes: &[u8]) -> String {
    if let Some((encoding, mark)) = encoding_rs::Encoding::for_bom(bytes) {
        return encoding
            .decode_without_bom_handling(&bytes[mark..])
            .0
            .into_owned();
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        // A character cut in two at the end of the header's slice is still UTF-8.
        Err(why) if why.error_len().is_none() => {
            String::from_utf8_lossy(&bytes[..why.valid_up_to()]).into_owned()
        }
        Err(_) => encoding_rs::WINDOWS_1252.decode(bytes).0.into_owned(),
    }
}

/// A comma, or the semicolon or tab a spreadsheet in some countries saves with.
fn delimiter_of(header: &str) -> u8 {
    let count = |d: char| header.matches(d).count();
    [(';', b';'), ('\t', b'\t')]
        .into_iter()
        .filter(|(d, _)| count(*d) > count(','))
        .max_by_key(|(d, _)| count(*d))
        .map_or(b',', |(_, byte)| byte)
}

fn header_of(line: &str, delimiter: u8) -> Vec<String> {
    line.split(char::from(delimiter))
        .take(MAX_COLUMNS)
        .map(|name| normalise(name.trim().trim_matches('"')))
        .collect()
}

fn normalise(name: &str) -> String {
    name.trim_start_matches('\u{feff}').trim().to_lowercase()
}

/// A value with its control characters made spaces; a line break is kept only where `lines`.
fn clean(value: &str, lines: Lines) -> String {
    value
        .replace("\r\n", "\n")
        .chars()
        .map(|c| match c {
            '\n' if lines == Lines::Kept => c,
            c if c.is_control() => ' ',
            c => c,
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lines {
    Kept,
    Joined,
}

/// Which column says what.
struct Columns {
    header: Vec<String>,
}

impl Columns {
    /// `header`, when it is a contact export's: it has a column of email addresses, or columns
    /// for a first and a last name.
    fn of(header: &[String]) -> Option<Self> {
        let has = |name: &str| header.iter().any(|h| h == name);
        let emails = header.iter().any(|h| is_email_column(h));
        let names =
            (has("first name") || has("given name")) && (has("last name") || has("family name"));
        (emails || names).then(|| Self {
            header: header.to_vec(),
        })
    }

    fn get(&self, record: &csv::StringRecord, names: &[&str]) -> String {
        names
            .iter()
            .filter_map(|name| self.header.iter().position(|h| h == name))
            .filter_map(|at| record.get(at))
            .map(|value| clean(value, Lines::Joined))
            .find(|value| !value.is_empty())
            // No column of these names, or nothing in it.
            .unwrap_or_default()
    }

    fn card(&self, record: &csv::StringRecord) -> Option<Card> {
        let mut card = Card::new();
        let prefix = self.get(record, &["name prefix", "title"]);
        let given = self.get(record, &["first name", "given name"]);
        let middle = self.get(record, &["middle name", "additional name"]);
        let family = self.get(record, &["last name", "family name"]);
        let suffix = self.get(record, &["name suffix", "suffix"]);
        let company = self.get(
            record,
            &["organization name", "organization 1 - name", "company"],
        );
        let nickname = self.get(record, &["nickname"]);
        let mut name = self.get(record, &["name"]);
        if name.is_empty() {
            name = [&prefix, &given, &middle, &family, &suffix]
                .into_iter()
                .filter(|part| !part.is_empty())
                .cloned()
                .collect::<Vec<_>>()
                .join(" ");
        }
        for (column, header) in self.header.iter().enumerate() {
            let Some(value) = record.get(column) else {
                continue;
            };
            // Google joins several values of one label with ` ::: `.
            for value in value.split(" ::: ") {
                let value = clean(value, Lines::Joined);
                if value.is_empty() {
                    continue;
                }
                if is_email_column(header) {
                    let known = card
                        .emails
                        .iter()
                        .any(|e| e.address.eq_ignore_ascii_case(&value));
                    // An Exchange directory name stands in this column for a colleague: it is
                    // not an address.
                    if !known
                        && card.emails.len() < MAX_VALUES
                        && mail_domain::address::normalise(&value).is_some()
                    {
                        card.emails.push(Email {
                            address: value,
                            kinds: self.labelled(record, header),
                            pref: None,
                        });
                    }
                } else if let Some(kinds) = self.phone_kinds(record, header)
                    && card.phones.len() < MAX_VALUES
                    && !card.phones.iter().any(|p| p.number == value)
                {
                    card.phones.push(Phone {
                        number: value,
                        kinds,
                        pref: None,
                    });
                }
            }
        }
        if name.is_empty() && card.emails.is_empty() && company.is_empty() && nickname.is_empty() {
            return None;
        }
        if name.is_empty() {
            name = match nickname.is_empty() {
                false => nickname.clone(),
                true => company.clone(),
            };
        }
        card.formatted_name = (!name.is_empty()).then_some(name);
        if !given.is_empty() || !family.is_empty() {
            card.name = Some(Name {
                family,
                given,
                additional: middle,
                prefixes: prefix,
                suffixes: suffix,
            });
        }
        let department = self.get(
            record,
            &[
                "organization department",
                "organization 1 - department",
                "department",
            ],
        );
        if !company.is_empty() || !department.is_empty() {
            card.org = vec![company];
            if !department.is_empty() {
                card.org.push(department);
            }
        }
        let note = self
            .header
            .iter()
            .position(|h| h == "notes")
            .and_then(|at| record.get(at))
            .map(|note| clean(note, Lines::Kept))
            // No notes column, or a row short of it.
            .unwrap_or_default();
        card.note = (!note.is_empty()).then_some(note);
        let title = self.get(
            record,
            &["organization title", "organization 1 - title", "job title"],
        );
        let birthday = self.get(record, &["birthday"]);
        // Outlook writes `0/0/00` for none.
        let birthday = if birthday.starts_with("0/0/") {
            String::new()
        } else {
            birthday
        };
        for (property, value) in [
            ("TITLE", title),
            ("NICKNAME", nickname),
            ("URL", self.get(record, &["website 1 - value", "web page"])),
            (
                "CATEGORIES",
                self.get(record, &["labels", "group membership", "categories"]),
            ),
        ] {
            if !value.is_empty() {
                card.other.push(ContentLine::new(property, escape(&value)));
            }
        }
        if !birthday.is_empty() {
            card.other
                .push(ContentLine::new("BDAY", escape(&birthday)).with("VALUE", &["text"]));
        }
        let postal = self.postal(record);
        if !postal.is_empty() {
            card.set_postal(&postal);
        }
        Some(card)
    }

    /// What the `Label` or `Type` column beside a Google `... - Value` column says.
    fn labelled(&self, record: &csv::StringRecord, header: &str) -> Vec<String> {
        let Some(stem) = header.strip_suffix(" - value") else {
            return Vec::new();
        };
        let label = self.get(
            record,
            &[&format!("{stem} - label"), &format!("{stem} - type")],
        );
        let label = label.trim_start_matches('*').trim().to_lowercase();
        match label.as_str() {
            "home" | "work" => vec![label],
            "mobile" => vec!["cell".to_owned()],
            _ => Vec::new(),
        }
    }

    /// The types of the number in this column, `None` when it is not a column of numbers.
    fn phone_kinds(&self, record: &csv::StringRecord, header: &str) -> Option<Vec<String>> {
        if header.starts_with("phone ") && header.ends_with(" - value") {
            return Some(self.labelled(record, header));
        }
        let outlook = [
            ("home phone", "home"),
            ("home phone 2", "home"),
            ("business phone", "work"),
            ("business phone 2", "work"),
            ("company main phone", "work"),
            ("mobile phone", "cell"),
            ("car phone", "car"),
            ("primary phone", "voice"),
            ("other phone", "voice"),
            ("assistant's phone", "voice"),
            ("business fax", "fax"),
            ("home fax", "fax"),
            ("other fax", "fax"),
            ("pager", "pager"),
        ];
        outlook
            .iter()
            .find(|(name, _)| *name == header)
            .map(|(_, kind)| vec![(*kind).to_owned()])
    }

    fn postal(&self, record: &csv::StringRecord) -> Vec<Postal> {
        let mut out = Vec::new();
        for n in 1..=5 {
            let part = |name: &str| self.get(record, &[&format!("address {n} - {name}")]);
            let mut postal = Postal {
                kinds: self.labelled(record, &format!("address {n} - value")),
                po_box: part("po box"),
                extended: part("extended address"),
                street: part("street"),
                locality: part("city"),
                region: part("region"),
                code: part("postal code"),
                country: part("country"),
            };
            if postal.is_empty() {
                // An address written whole and not in parts.
                postal.street = part("formatted");
            }
            if !postal.is_empty() {
                out.push(postal);
            }
        }
        for (prefix, kind) in [("home", "home"), ("business", "work"), ("other", "")] {
            let part = |name: &str| self.get(record, &[&format!("{prefix} {name}")]);
            let street = [part("street"), part("street 2"), part("street 3")]
                .into_iter()
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join(", ");
            let postal = Postal {
                kinds: Some(kind.to_owned())
                    .filter(|k| !k.is_empty())
                    .into_iter()
                    .collect(),
                po_box: part("po box"),
                extended: String::new(),
                street,
                locality: part("city"),
                region: part("state"),
                code: part("postal code"),
                country: self.get(
                    record,
                    &[
                        &format!("{prefix} country/region"),
                        &format!("{prefix} country"),
                    ],
                ),
            };
            if !postal.is_empty() {
                out.push(postal);
            }
        }
        out
    }
}

/// A column of email addresses: Google's `E-mail 1 - Value`, Outlook's `E-mail Address` and
/// `E-mail 2 Address`.
fn is_email_column(header: &str) -> bool {
    let Some(rest) = header
        .strip_prefix("e-mail")
        .or_else(|| header.strip_prefix("email"))
    else {
        return false;
    };
    rest.ends_with("address") || rest.ends_with(" - value")
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::pim::vcard;

    fn sheet(text: &str) -> Sheet {
        read(text.as_bytes()).unwrap().unwrap()
    }

    #[test]
    fn a_google_export_is_read() {
        let found = sheet(
            "First Name,Last Name,Organization Name,Notes,E-mail 1 - Label,E-mail 1 - Value,\
             Phone 1 - Label,Phone 1 - Value,Address 1 - Street,Address 1 - City\r\n\
             Ada,Lovelace,Engines,\"Two\nlines, quoted\",* Home,ada@example.test ::: a@example.test,\
             Mobile,+44 1,1 Square,London\r\n",
        );
        assert_eq!(found.skipped, 0);
        let card = &found.cards[0];
        assert_eq!(card.formatted_name.as_deref(), Some("Ada Lovelace"));
        let emails: Vec<&str> = card.emails.iter().map(|e| e.address.as_str()).collect();
        assert_eq!(emails, ["ada@example.test", "a@example.test"]);
        assert_eq!(card.emails[0].kinds, ["home"]);
        assert_eq!(card.phones[0].number, "+44 1");
        assert_eq!(card.phones[0].kinds, ["cell"]);
        assert_eq!(card.note.as_deref(), Some("Two\nlines, quoted"));
        assert_eq!(card.org, ["Engines"]);
        assert_eq!(card.postal()[0].locality, "London");
    }

    #[test]
    fn an_outlook_export_is_read_in_windows_1252_too() {
        let bytes = b"\"First Name\",\"Last Name\",\"Company\",\"E-mail Address\",\
            \"E-mail 2 Address\",\"Business Phone\",\"Home City\"\r\n\
            \"Ren\xe9e\",\"M\xfcller\",\"\",\"renee@example.test\",\
            \"/O=EXCHANGE/CN=RENEE\",\"555\",\"Bern\"\r\n";
        let found = read(bytes).unwrap().unwrap();
        let card = &found.cards[0];
        assert_eq!(card.formatted_name.as_deref(), Some("Renée Müller"));
        assert_eq!(card.emails.len(), 1, "a directory name is not an address");
        assert_eq!(card.phones[0].kinds, ["work"]);
        assert_eq!(card.postal()[0].locality, "Bern");
    }

    #[test]
    fn a_vcard_is_not_taken_for_a_spreadsheet() {
        for text in [
            "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:A\r\nEND:VCARD\r\n",
            "",
            "a,b,c\r\n1,2,3\r\n",
        ] {
            assert_eq!(read(text.as_bytes()), Ok(None), "{text:?}");
        }
    }

    #[test]
    fn a_hostile_file_is_read_within_bounds() {
        let header = "First Name,Last Name,E-mail Address,Notes\n";
        // A quote never closed swallows the rest of the file into one field.
        let open = format!("{header}A,B,a@x.test,\"{}", "x\n".repeat(20_000));
        assert_eq!(
            sheet(&open),
            Sheet {
                cards: Vec::new(),
                skipped: 1
            }
        );
        // A value past the limit leaves its row out, and only its row.
        let long = format!(
            "{header}A,B,a@x.test,{}\nC,D,c@x.test,ok\n",
            "y".repeat(MAX_FIELD + 1)
        );
        let found = sheet(&long);
        assert_eq!((found.cards.len(), found.skipped), (1, 1));
        // More rows than are taken are counted, not kept.
        let many = format!("{header}{}", "A,B,a@x.test,\n".repeat(MAX_ROWS + 7));
        let found = sheet(&many);
        assert_eq!((found.cards.len(), found.skipped), (MAX_ROWS, 7));
        // Too large a file is refused before it is read.
        let huge = format!("{header}{}", " ".repeat(MAX_BYTES));
        assert_eq!(read(huge.as_bytes()), Err(SheetError::TooLarge));
        // Short rows, long rows, empty rows and bytes that are no text.
        let mut ragged = header.as_bytes().to_vec();
        ragged.extend_from_slice(b"A\n,,,\n1,2,3,4,5,6,7\n\xff\xfe\x00,\x00,z@x.test\n");
        let found = read(&ragged).unwrap().unwrap();
        assert_eq!(found.cards.len() + found.skipped, 4);
    }

    #[test]
    fn a_value_cannot_write_a_line_of_its_own_into_a_card() {
        let found = sheet(
            "First Name,Last Name,E-mail Address,Notes,Job Title\n\
             \"Eve\r\nEMAIL:evil@x.test\",B,e@x.test,\"n\r\nEND:VCARD\r\nBEGIN:VCARD\",\"t\nX-A:1\"\n",
        );
        let text = vcard::write(&found.cards[0]);
        let back = vcard::parse(&text);
        assert_eq!(back.len(), 1, "{text}");
        assert_eq!(back[0].emails.len(), 1, "{text}");
        assert!(back[0].other.iter().all(|l| l.name != "X-A"), "{text}");
    }
}
