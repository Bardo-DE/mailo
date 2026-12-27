//! A mailbox address: who, and where to write to them.

use crate::error::ParseAddressError;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::Deref;
use std::str::FromStr;

/// A bare email address, `local@domain`, checked once when it is made.
///
/// One `@`, with something either side and no whitespace. Not a full RFC 5322 validation: that
/// accepts things no mail server does, and rejecting what a person's own server accepts is worse
/// than letting the server answer. This catches the mistake people actually make, which is a
/// missing `@`.
///
/// The domain is lower-cased when parsed, since domains are case-insensitive. The local part
/// keeps its case, so it displays as it was written. RFC 5321 lets a server treat the local part's
/// case as significant, but none that matters does and every comparison in this app ignores it,
/// so equality, ordering and hashing ignore ASCII case on the whole address: `Ada@x.test` and
/// `ada@x.test` are one mailbox, and one contact.
///
/// It reads as a `str` (`contains`, `split`, `len`, ...) and serializes as a plain string; reading
/// one back checks it again.
///
/// ```
/// use mail_domain::address::EmailAddress;
///
/// let ada: EmailAddress = "Ada@Example.TEST".parse().unwrap();
/// assert_eq!(ada.as_str(), "Ada@example.test");
/// assert_eq!((ada.local(), ada.domain()), ("Ada", "example.test"));
/// assert_eq!(ada, "ada@example.test".parse::<EmailAddress>().unwrap());
/// assert!("ada".parse::<EmailAddress>().is_err());
/// ```
#[derive(Clone, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct EmailAddress {
    text: String,
    /// Where the `@` is in `text`.
    at: usize,
}

impl EmailAddress {
    /// The whole address, `local@domain`, the domain in lower case.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// What comes before the `@`, in the case it was written.
    pub fn local(&self) -> &str {
        &self.text[..self.at]
    }

    /// What comes after the `@`, in lower case.
    pub fn domain(&self) -> &str {
        &self.text[self.at + 1..]
    }

    /// The address as the contact book keys it: the text with ASCII letters lower-cased, the
    /// same fold [`Eq`] and [`Hash`] use, so two addresses that are equal have one key.
    pub fn key(&self) -> String {
        self.text.to_ascii_lowercase()
    }

    fn lowered(&self) -> impl Iterator<Item = u8> + '_ {
        self.text.bytes().map(|b| b.to_ascii_lowercase())
    }
}

impl FromStr for EmailAddress {
    type Err = ParseAddressError;

    fn from_str(email: &str) -> Result<Self, Self::Err> {
        if email.is_empty() {
            return Err(ParseAddressError::Empty(email.to_owned()));
        }
        let mut halves = email.split('@');
        let (local, domain) = (halves.next().unwrap_or(""), halves.next().unwrap_or(""));
        if local.is_empty()
            || domain.is_empty()
            || halves.next().is_some()
            || email.contains(char::is_control)
        {
            return Err(ParseAddressError::NotAnAddress(email.to_owned()));
        }
        if email.contains(char::is_whitespace) {
            return Err(ParseAddressError::Whitespace(email.to_owned()));
        }
        Ok(EmailAddress {
            text: format!("{local}@{}", domain.to_ascii_lowercase()),
            at: local.len(),
        })
    }
}

impl TryFrom<String> for EmailAddress {
    type Error = ParseAddressError;

    fn try_from(email: String) -> Result<Self, Self::Error> {
        email.parse()
    }
}

impl From<EmailAddress> for String {
    fn from(email: EmailAddress) -> String {
        email.text
    }
}

impl PartialEq for EmailAddress {
    fn eq(&self, other: &Self) -> bool {
        self.text.eq_ignore_ascii_case(&other.text)
    }
}

impl Eq for EmailAddress {}

impl PartialEq<str> for EmailAddress {
    fn eq(&self, other: &str) -> bool {
        self.text.eq_ignore_ascii_case(other)
    }
}

impl PartialEq<&str> for EmailAddress {
    fn eq(&self, other: &&str) -> bool {
        self.text.eq_ignore_ascii_case(other)
    }
}

impl PartialEq<String> for EmailAddress {
    fn eq(&self, other: &String) -> bool {
        self.text.eq_ignore_ascii_case(other)
    }
}

impl PartialOrd for EmailAddress {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for EmailAddress {
    fn cmp(&self, other: &Self) -> Ordering {
        self.lowered().cmp(other.lowered())
    }
}

impl Hash for EmailAddress {
    fn hash<H: Hasher>(&self, state: &mut H) {
        for byte in self.lowered() {
            state.write_u8(byte);
        }
        state.write_u8(0xff);
    }
}

impl fmt::Debug for EmailAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.text, f)
    }
}

impl fmt::Display for EmailAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl AsRef<str> for EmailAddress {
    fn as_ref(&self) -> &str {
        &self.text
    }
}

impl Deref for EmailAddress {
    type Target = str;

    fn deref(&self) -> &str {
        &self.text
    }
}

/// A mailbox address with its optional display name.
///
/// [`Display`](fmt::Display) writes it the way a recipient box shows it, `Ada <ada@example.test>`
/// or the bare address when there is no name, and [`FromStr`] reads one such entry back. A
/// [`parse_list`](Address::parse_list) reads a whole box of them.
///
/// ```
/// use mail_domain::Address;
///
/// let ada: Address = "\"Lovelace, Ada\" <ada@example.test>".parse().unwrap();
/// assert_eq!(ada.name.as_deref(), Some("Lovelace, Ada"));
/// assert_eq!(ada.email, "ada@example.test");
/// // A name with a comma is written quoted, so the box reads back as one recipient.
/// assert_eq!(ada.to_string(), "\"Lovelace, Ada\" <ada@example.test>");
///
/// let both = Address::parse_list("ada@example.test; Bob <bob@example.test>").unwrap();
/// assert_eq!(Address::join(&both), "ada@example.test, Bob <bob@example.test>");
///
/// assert!("not an address".parse::<Address>().is_err());
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Address {
    pub name: Option<String>,
    pub email: EmailAddress,
}

impl Address {
    /// What parts one entry of a recipient box from the next: the comma and the semicolon, and
    /// the full-width ones and the ideographic comma, which a Chinese or Japanese input method
    /// types where a comma is meant.
    pub const SEPARATORS: [char; 5] = [',', ';', '，', '；', '、'];

    /// The addresses among `texts`, bare and in order: how a library's address strings (a
    /// `mailto:` link's fields, a `List-Post` header) become addresses, in one place.
    pub fn all_in<S: AsRef<str>>(texts: &[S]) -> Vec<Address> {
        texts
            .iter()
            // Text that is no address names no mailbox: it can reach nobody, so it is left out
            // rather than sent to as it stands.
            .filter_map(|text| text.as_ref().trim().parse().ok().map(Address::new))
            .collect()
    }

    /// A bare address with no display name.
    pub fn new(email: EmailAddress) -> Self {
        Address { name: None, email }
    }

    /// An address with a display name.
    pub fn named(name: impl Into<String>, email: EmailAddress) -> Self {
        Address {
            name: Some(name.into()),
            email,
        }
    }

    /// The display name when it says anything: trimmed, and `None` when blank.
    pub fn display_name(&self) -> Option<&str> {
        self.name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
    }

    /// What names this address to a reader: the display name when it says anything, else the
    /// email.
    pub fn shown(&self) -> &str {
        self.display_name().unwrap_or(self.email.as_str())
    }

    /// `text` split at its last angle brackets: what comes before them, and what is inside.
    /// `None` when there is no `<` followed by a `>`.
    ///
    /// Only the shape is looked at, so this is for the callers whose input is deliberately read
    /// leniently (a `From:` value in an old mbox, a key's user id): they judge the inside
    /// themselves. [`FromStr`] reads the same shape and then judges it strictly.
    pub fn split_angled(text: &str) -> Option<(&str, &str)> {
        let (open, close) = (text.rfind('<')?, text.rfind('>')?);
        (open < close).then(|| (&text[..open], &text[open + 1..close]))
    }

    /// The address the way an OpenPGP user id spells it: `Name <a@b.test>`, or `<a@b.test>`
    /// with no name. The name is written as it is, not quoted: a user id is one string, not an
    /// entry in a list that a comma could cut.
    pub fn user_id(&self) -> String {
        match self.display_name() {
            Some(name) => format!("{name} <{}>", self.email),
            None => format!("<{}>", self.email),
        }
    }

    /// Several addresses as one line, the way a recipient box holds them.
    pub fn join(list: &[Address]) -> String {
        list.iter()
            .map(Address::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// A recipient box read into addresses.
    ///
    /// Accepts `a@b.test`, `Name <a@b.test>` and `"Name" <a@b.test>`, separated by any of
    /// [`Address::SEPARATORS`]. Empty entries are skipped, because a trailing comma is what typing looks like.
    ///
    /// An entry with no `@` is an error rather than a guess. The alternative, dropping it or
    /// appending a default domain, means the person sees their recipient vanish or sends to
    /// someone they did not name. Both are silent; an error is not. One bad entry fails the whole
    /// box, because sending to everyone that could be parsed is the failure this prevents.
    ///
    /// A mailbox written twice is kept once, under its first spelling and name. Two `RCPT TO`
    /// lines for one mailbox are two deliveries.
    pub fn parse_list(input: &str) -> Result<Vec<Address>, ParseAddressError> {
        let mut out: Vec<Address> = Vec::new();
        for entry in split_entries(input) {
            let entry = entry.trim();
            if entry.is_empty() {
                continue;
            }
            let address: Address = entry.parse()?;
            if !out.iter().any(|kept| kept.email == address.email) {
                out.push(address);
            }
        }
        Ok(out)
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.display_name() {
            // The separators the box splits on would otherwise cut the name in two.
            Some(name) if name.contains(Address::SEPARATORS) && !name.contains('"') => {
                write!(f, "\"{name}\" <{}>", self.email)
            }
            Some(name) => write!(f, "{name} <{}>", self.email),
            None => f.write_str(&self.email),
        }
    }
}

impl FromStr for Address {
    type Err = ParseAddressError;

    /// One entry of a recipient box: `a@b.test`, `Name <a@b.test>` or `"Name" <a@b.test>`. What
    /// is inside is judged as an [`EmailAddress`].
    fn from_str(entry: &str) -> Result<Self, Self::Err> {
        let entry = entry.trim();
        let (name, email) = match Address::split_angled(entry) {
            Some((before, inside)) => {
                let name = before.trim().trim_matches('"').trim();
                ((!name.is_empty()).then(|| name.to_owned()), inside.trim())
            }
            None => (None, entry),
        };
        if email.is_empty() {
            return Err(ParseAddressError::Empty(entry.to_owned()));
        }
        Ok(Address {
            name,
            email: email.parse()?,
        })
    }
}

/// Split a recipient box on separators that are not inside a display name or an address.
///
/// Not a plain split. `"Lovelace, Ada" <ada@example.test>` is one recipient, and every
/// other mail client writes a display name containing a comma exactly that way, so a naive split
/// turns a pasted recipient into two, one of which is not an address at all.
fn split_entries(input: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut start, mut quoted, mut angled) = (0usize, false, false);
    for (i, ch) in input.char_indices() {
        match ch {
            '"' => quoted = !quoted,
            // An unbalanced '<' would otherwise swallow the rest of the box; '>' only closes
            // what a '<' opened, so a stray '>' cannot re-enable splitting that was never off.
            '<' if !quoted => angled = true,
            '>' if !quoted => angled = false,
            ch if !quoted && !angled && Address::SEPARATORS.contains(&ch) => {
                out.push(&input[start..i]);
                start = i + ch.len_utf8();
            }
            _ => {}
        }
    }
    out.push(&input[start..]);
    out
}

/// An address as the book keys it: trimmed, unbracketed, lower-cased. `None` for anything
/// without a local part and a domain.
///
/// Lower-cased whole, although RFC 5321 lets a server treat the local part's case as
/// significant: none that matters does, and `Ada@x` and `ada@x` as two contacts would be a
/// duplicate in every list the user sees.
///
/// Not [`EmailAddress::key`] on a parse: this reads what a person typed or an old header held, so
/// it takes angle brackets around the address and judges only that there is a local part and a
/// domain, where [`EmailAddress`] also refuses a second `@`.
pub fn normalise(address: &str) -> Option<String> {
    let trimmed = address
        .trim()
        .trim_start_matches('<')
        .trim_end_matches('>')
        .trim();
    let (local, domain) = trimmed.rsplit_once('@')?;
    if local.is_empty() || domain.is_empty() || trimmed.contains(char::is_whitespace) {
        return None;
    }
    Some(trimmed.to_lowercase())
}

/// The spellings of a local part nobody reads, `no_reply.toml`'s.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct NoReply {
    prefixes: Vec<Vec<String>>,
    bounces: Vec<Vec<String>>,
}

/// The file, parsed on first use. It is compiled in and a test reads it, so a failure here is a bug
/// in the file that no build ships.
fn no_reply_file() -> &'static NoReply {
    static FILE: std::sync::OnceLock<NoReply> = std::sync::OnceLock::new();
    FILE.get_or_init(|| {
        toml::from_str(include_str!("../no_reply.toml")).expect("no_reply.toml parses")
    })
}

/// How the addresses automatic notices come from are written up to their domain, bounces left
/// out: `noreply@`, `no-reply@`, `no_reply@`. With the `@`, as a domain can say it of people:
/// `ada@users.noreply.example`.
pub fn no_reply_spellings() -> Vec<String> {
    let mut spellings: Vec<String> = no_reply_file()
        .prefixes
        .iter()
        .flat_map(|words| ["-", "_"].map(|between| format!("{}@", words.join(between))))
        .collect();
    // A single word is written one way.
    spellings.dedup();
    spellings
}

/// Whether an address's local part says nobody reads what is sent to it: `noreply`,
/// `no-reply`, `no_reply`, `do-not-reply`, `donotreply`, and the same followed by more words
/// (`noreply-billing`), or a bounce sender. Compared as words split on the separators people use
/// in local parts — never as a substring, or `snoreply@` and `reno.reply@` would be caught. The
/// spellings are `no_reply.toml`'s.
pub fn no_reply(address: &str) -> bool {
    let local = address.split('@').next().unwrap_or_default().to_lowercase();
    let words: Vec<&str> = local
        .split(['-', '_', '.', '+'])
        .filter(|w| !w.is_empty())
        .collect();
    let NoReply { prefixes, bounces } = no_reply_file();
    prefixes.iter().chain(bounces).any(|prefix| {
        prefix.len() <= words.len() && prefix.iter().zip(&words).all(|(want, word)| want == word)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_display_writes_parses_back() {
        for address in [
            Address::new("bob@example.test".parse().unwrap()),
            Address::named("Ada Lovelace", "ada@example.test".parse().unwrap()),
            Address::named("Lovelace, Ada", "ada@example.test".parse().unwrap()),
        ] {
            assert_eq!(
                address.to_string().parse::<Address>().as_ref(),
                Ok(&address),
                "{address:?}"
            );
        }
    }

    #[test]
    fn an_email_address_keeps_its_local_case_and_lowers_its_domain() {
        let a: EmailAddress = "Ada@Example.TEST".parse().unwrap();
        assert_eq!((a.local(), a.domain()), ("Ada", "example.test"));
        assert_eq!(a.to_string(), "Ada@example.test");
        assert_eq!(a.key(), "ada@example.test");
    }

    #[test]
    fn an_email_address_compares_hashes_and_orders_without_case() {
        use std::collections::HashSet;
        let upper: EmailAddress = "ADA@x.test".parse().unwrap();
        let lower: EmailAddress = "ada@x.test".parse().unwrap();
        assert_eq!(upper, lower);
        assert_eq!(upper.cmp(&lower), Ordering::Equal);
        assert_eq!(HashSet::from([upper, lower]).len(), 1);
    }

    #[test]
    fn an_email_address_is_a_string_in_json_and_is_checked_coming_back() {
        let a: EmailAddress = "ada@x.test".parse().unwrap();
        assert_eq!(serde_json::to_string(&a).unwrap(), "\"ada@x.test\"");
        assert_eq!(
            serde_json::from_str::<EmailAddress>("\"ada@x.test\"").unwrap(),
            a
        );
        assert!(serde_json::from_str::<EmailAddress>("\"ada\"").is_err());
    }

    #[test]
    fn a_blank_name_is_no_name() {
        assert_eq!(
            Address::named("  ", "a@b.test".parse().unwrap()).to_string(),
            "a@b.test"
        );
    }

    #[test]
    fn each_mistake_is_its_own_error() {
        assert_eq!(
            "Ada <>".parse::<Address>(),
            Err(ParseAddressError::Empty("Ada <>".to_owned()))
        );
        assert_eq!(
            "ada".parse::<Address>(),
            Err(ParseAddressError::NotAnAddress("ada".to_owned()))
        );
        assert_eq!(
            "a b@c.test".parse::<Address>(),
            Err(ParseAddressError::Whitespace("a b@c.test".to_owned()))
        );
    }

    #[test]
    fn the_angle_brackets_are_split_without_judging_what_is_inside() {
        assert_eq!(
            Address::split_angled("Ada <ada@example.test>"),
            Some(("Ada ", "ada@example.test"))
        );
        // The last pair, as the lenient readers of old mail and key user ids always took it.
        assert_eq!(Address::split_angled("a <b> <c>"), Some(("a <b> ", "c")));
        assert_eq!(Address::split_angled("<>"), Some(("", "")));
        for none in ["ada@example.test", "Ada <ada@example.test", "> <", ""] {
            assert_eq!(Address::split_angled(none), None, "{none:?}");
        }
    }

    #[test]
    fn a_user_id_is_the_name_then_the_angled_address() {
        assert_eq!(
            Address::named(" Ada ", "ada@example.test".parse().unwrap()).user_id(),
            "Ada <ada@example.test>"
        );
        assert_eq!(
            Address::named("Lovelace, Ada", "ada@example.test".parse().unwrap()).user_id(),
            "Lovelace, Ada <ada@example.test>"
        );
        assert_eq!(
            Address::new("ada@example.test".parse().unwrap()).user_id(),
            "<ada@example.test>"
        );
        assert_eq!(
            Address::named("  ", "ada@example.test".parse().unwrap()).user_id(),
            "<ada@example.test>"
        );
    }

    #[test]
    fn no_reply_addresses_are_recognised_by_whole_words() {
        const CASES: &[(&str, bool)] = &[
            ("noreply@x.test", true),
            ("no-reply@x.test", true),
            ("No_Reply@x.test", true),
            ("donotreply@x.test", true),
            ("do-not-reply@x.test", true),
            ("noreply-billing@x.test", true),
            ("MAILER-DAEMON@x.test", true),
            ("snoreply@x.test", false),
            ("reno.reply@x.test", false),
            ("reply@x.test", false),
            ("nora@x.test", false),
        ];
        for (input, expected) in CASES {
            assert_eq!(no_reply(input), *expected, "{input}");
        }
    }

    #[test]
    fn a_notice_s_address_is_spelled_up_to_its_domain() {
        let spellings = no_reply_spellings();
        for spelling in ["noreply@", "no-reply@", "no_reply@", "do_not_reply@"] {
            assert!(spellings.iter().any(|held| held == spelling), "{spelling}");
        }
        assert!(!spellings.iter().any(|held| held.starts_with("mailer")));
        assert!(spellings.iter().all(|held| no_reply(held)));
    }

    /// Every spelling in the file is recognised, written with each separator, in capitals, and
    /// followed by more words, and is not recognised inside a longer word.
    #[test]
    fn every_no_reply_spelling_in_the_file_is_recognised() {
        let NoReply { prefixes, bounces } = no_reply_file();
        assert!(!prefixes.is_empty() && !bounces.is_empty());
        for prefix in prefixes.iter().chain(bounces) {
            assert!(
                !prefix.is_empty()
                    && prefix.iter().all(|w| !w.is_empty()
                        && *w == w.to_lowercase()
                        && !w.contains(['-', '_', '.', '+', '@'])),
                "{prefix:?}"
            );
            for separator in ["-", "_", "."] {
                let local = prefix.join(separator);
                assert!(no_reply(&format!("{local}@x.test")), "{local}");
                assert!(
                    no_reply(&format!("{}@x.test", local.to_uppercase())),
                    "{local}"
                );
                assert!(no_reply(&format!("{local}-more@x.test")), "{local}-more");
                assert!(!no_reply(&format!("x{local}@x.test")), "x{local}");
            }
        }
    }

    #[test]
    fn what_a_chinese_or_japanese_input_method_types_parts_recipients() {
        for separator in Address::SEPARATORS {
            let typed = format!("ada@example.test{separator}bob@example.test{separator}");
            let parsed = Address::parse_list(&typed).unwrap();
            assert_eq!(
                Address::join(&parsed),
                "ada@example.test, bob@example.test",
                "{separator:?}"
            );
        }
        let named = Address::named("王，小明", "wang@example.test".parse().unwrap());
        assert_eq!(Address::parse_list(&named.to_string()), Ok(vec![named]));
    }
}
