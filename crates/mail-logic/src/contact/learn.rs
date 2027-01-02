//! What a message says about whom, how an address book entry changes when it hears it, how
//! entries rank and which ones a typed prefix finds. Pure: a store differs only in where the
//! rows live.

use super::{Contact, Kind, Origin, Tally};
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::filter::search_tokens;
use mail_domain::{Address, MailboxRole};
use std::cmp::Ordering;

/// How much writing to someone counts against receiving from them.
///
/// Ten: someone the user wrote to once a month outranks a sender whose mail they receive most
/// days, which is what the person typing a recipient means.
pub const WRITTEN_WEIGHT: f64 = 10.0;
/// See [`WRITTEN_WEIGHT`].
pub const RECEIVED_WEIGHT: f64 = 1.0;
/// Days after which an event counts half as much.
pub const HALF_LIFE_DAYS: f64 = 90.0;
/// How many confirmed submissions are remembered while they wait for their Sent copy: the oldest
/// past this many are forgotten, since a Sent copy that has not come by then is not coming (a
/// server that files no copy).
pub const SENT_KEPT: usize = 1000;

pub use mail_domain::address::normalise;

/// A display name worth keeping: trimmed, unquoted, with runs of whitespace collapsed. Nothing
/// when it is empty or merely repeats an address.
pub fn clean_name(name: Option<&str>) -> Option<String> {
    let collapsed = name?
        .trim()
        .trim_matches(['"', '\''])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if collapsed.is_empty() || normalise(&collapsed).is_some() {
        return None;
    }
    Some(collapsed)
}

/// Whether a message's header section says it came through a list: a `List-Id` (RFC 2919), or
/// `Precedence: bulk` or `list`. `head` is the start of the raw message; only its header section
/// is read, and header names are compared whole. This is how the address book tells a bulk
/// sender; whether a message came through a mailing list, as `is:list` asks, is
/// [`mail_domain::Via`].
pub fn listed(head: &[u8]) -> bool {
    mail_domain::mailing_list::header_fields(&String::from_utf8_lossy(head)).any(|(name, value)| {
        name.eq_ignore_ascii_case("List-Id")
            || (name.eq_ignore_ascii_case("Precedence")
                && ["bulk", "list"]
                    .iter()
                    .any(|p| value.eq_ignore_ascii_case(p)))
    })
}

/// The parts of a message the book learns from.
#[derive(Debug, Clone, Copy)]
pub struct Seen<'a> {
    pub mailbox: MailboxRole,
    pub date: Timestamp,
    pub from: &'a Address,
    pub to: &'a [Address],
    pub cc: &'a [Address],
    pub bcc: &'a [Address],
    pub subject: &'a str,
    /// [`Kind::Bulk`] when the headers said it came through a list, else [`Kind::Person`].
    pub sender: Kind,
}

/// One thing the book hears about one address.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Received {
        at: Timestamp,
        name: Option<String>,
        /// [`Kind::Bulk`] or [`Kind::Person`], as the message looked.
        looks: Kind,
    },
    Written {
        at: Timestamp,
        name: Option<String>,
    },
    /// The address is one the user sends as.
    Own,
}

/// Whether a message in `mailbox` is counted by the book at all: spam and drafts are not.
pub fn counts(mailbox: MailboxRole) -> bool {
    !matches!(mailbox, MailboxRole::Spam | MailboxRole::Drafts)
}

/// Whether mail in `mailbox` was received from its sender, as opposed to sent or never sent.
pub fn received(mailbox: MailboxRole) -> bool {
    matches!(
        mailbox,
        MailboxRole::Inbox | MailboxRole::Archive | MailboxRole::Trash
    )
}

/// What a message in the store says, address by address. Spam and drafts say nothing: one is
/// not correspondence and the other has not happened yet.
pub fn events(seen: &Seen<'_>) -> Vec<(String, Event)> {
    match seen.mailbox {
        MailboxRole::Spam | MailboxRole::Drafts => Vec::new(),
        MailboxRole::Sent => sent(seen.from, [seen.to, seen.cc, seen.bcc], seen.date),
        MailboxRole::Inbox | MailboxRole::Archive | MailboxRole::Trash => {
            let address = seen.from.email.key();
            let looks = if seen.sender == Kind::Bulk || mail_domain::address::no_reply(&address) {
                Kind::Bulk
            } else {
                Kind::Person
            };
            vec![(
                address,
                Event::Received {
                    at: seen.date,
                    name: clean_name(seen.from.name.as_deref()),
                    looks,
                },
            )]
        }
    }
}

/// What sending a message says: the sender is the user, and each recipient was written to,
/// under the name the user wrote them with. Writing to oneself is not writing to a contact.
pub fn sent(from: &Address, lists: [&[Address]; 3], at: Timestamp) -> Vec<(String, Event)> {
    let own = from.email.key();
    let mut out: Vec<(String, Event)> = vec![(own.clone(), Event::Own)];
    for recipient in lists.iter().flat_map(|l| l.iter()) {
        let address = recipient.email.key();
        if out.iter().any(|(a, _)| *a == address) {
            continue;
        }
        out.push((
            address,
            Event::Written {
                at,
                name: clean_name(recipient.name.as_deref()),
            },
        ));
    }
    out
}

/// Whether the mail of a sender reached the user through a list, from the start of its raw bytes
/// where they are held: [`Kind::Bulk`] when the header section says so and the message was
/// received, else [`Kind::Person`]. Bytes that are not held say nothing.
pub fn sender_kind(mailbox: MailboxRole, head: Option<&[u8]>) -> Kind {
    match head {
        Some(head) if received(mailbox) && listed(head) => Kind::Bulk,
        _ => Kind::Person,
    }
}

/// The recipients and subject of a draft whose submission the outbox confirmed.
#[derive(Debug, Clone, Copy)]
pub struct Submission<'a> {
    pub to: &'a [Address],
    pub cc: &'a [Address],
    pub bcc: &'a [Address],
    pub subject: &'a str,
}

/// What a confirmed submission teaches: its fingerprint, to be kept until its Sent copy arrives,
/// and what it says of each address. The draft's recipients and the names the user typed for
/// them where the draft still exists, else the envelope's recipients with no names and no
/// subject. A `mail_from` that is no address says nothing of anyone.
pub fn submitted(
    draft: Option<Submission<'_>>,
    mail_from: &str,
    rcpt_to: &[String],
    at: Timestamp,
) -> (String, Vec<(String, Event)>) {
    let envelope: Vec<Address> = rcpt_to
        .iter()
        .filter_map(|email| {
            Some(Address {
                name: None,
                // Text that is no address names no mailbox: it can match or reach nobody, so it is left out.
                email: email.parse().ok()?,
            })
        })
        .collect();
    let Submission {
        to,
        cc,
        bcc,
        subject,
    } = draft.unwrap_or(Submission {
        to: &envelope,
        cc: &[],
        bcc: &[],
        subject: "",
    });
    let print = fingerprint([to, cc], subject);
    let events = match mail_from.parse() {
        Ok(email) => sent(&Address { name: None, email }, [to, cc, bcc], at),
        Err(_) => Vec::new(),
    };
    (print, events)
}

/// What identifies one sent message across its two sightings — the submission the outbox
/// confirmed and the copy that later arrives from the Sent folder — so it is counted once.
///
/// The visible recipients and the subject: both copies are built from the same draft, and
/// neither carries anything else they are certain to share. Not `Bcc`, which a Sent copy may or
/// may not keep. Two different messages with the same
/// recipients and subject would be taken for one only if the second arrived in Sent before the
/// first's copy did, which costs one count.
pub fn fingerprint(lists: [&[Address]; 2], subject: &str) -> String {
    let mut addresses: Vec<String> = lists
        .iter()
        .flat_map(|l| l.iter())
        .map(|a| a.email.key())
        .collect();
    addresses.sort();
    addresses.dedup();
    format!("{}\u{1f}{}", addresses.join(","), subject.trim())
}

/// Which source a name came from; a name is replaced only by one from the same source or a
/// better one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum NameRank {
    Unnamed = 0,
    Received = 1,
    Written = 2,
    /// Given by the user or an address book. History never replaces it.
    Given = 3,
}

impl NameRank {
    pub fn from_i64(n: i64) -> Self {
        match n {
            1 => NameRank::Received,
            2 => NameRank::Written,
            3 => NameRank::Given,
            _ => NameRank::Unnamed,
        }
    }
}

/// An entry as stored: the [`Contact`] and what ranking and naming need beside it.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub contact: Contact,
    /// `log2` of the frecency sum. `None` before any event.
    pub score: Option<f64>,
    pub name_rank: NameRank,
    /// When the current name was seen, for "the most recent name wins" among equals.
    pub name_at: Option<Timestamp>,
    /// When the person took the address out of the suggestions; `None` while it is offered.
    /// Writing to it after that puts it back.
    pub dismissed_at: Option<Timestamp>,
}

impl Row {
    /// A new entry for `address`, before anything is known.
    pub fn new(address: &str) -> Self {
        Self {
            contact: Contact {
                address: address.to_owned(),
                name: None,
                written: Tally::default(),
                received: Tally::default(),
                account: None,
                origin: Origin::History,
                kind: Kind::Person,
            },
            score: None,
            name_rank: NameRank::Unnamed,
            name_at: None,
            dismissed_at: None,
        }
    }
}

/// `row` after hearing `event` from `account`'s mail.
pub fn apply(mut row: Row, account: Option<AccountId>, event: &Event) -> Row {
    let latest = row.contact.written.last.max(row.contact.received.last);
    let (at, name, rank, weight) = match event {
        Event::Own => {
            row.contact.kind = Kind::Own;
            return row;
        }
        Event::Received { at, name, looks } => {
            if *looks == Kind::Bulk && row.contact.kind == Kind::Person {
                row.contact.kind = Kind::Bulk;
            }
            tally(&mut row.contact.received, *at);
            (*at, name, NameRank::Received, RECEIVED_WEIGHT)
        }
        Event::Written { at, name } => {
            if row.dismissed_at.is_some_and(|dismissed| *at > dismissed) {
                row.dismissed_at = None;
            }
            tally(&mut row.contact.written, *at);
            (*at, name, NameRank::Written, WRITTEN_WEIGHT)
        }
    };
    row.score = Some(bump(row.score, weight, at));
    if account.is_some() && latest.is_none_or(|l| at >= l) {
        row.contact.account = account;
    }
    if let Some(name) = name {
        let newer = row.name_at.is_none_or(|t| at >= t);
        if rank > row.name_rank || (rank == row.name_rank && newer) {
            row.contact.name = Some(name.clone());
            row.name_rank = rank;
            row.name_at = Some(at);
        }
    }
    row
}

/// `row` after the user, or an address book, says who this is.
///
/// A name given is kept against anything mail later says. No name leaves the current one — and
/// when the entry goes back to [`Origin::History`], lets mail rename it again.
pub fn given(mut row: Row, name: Option<&str>, origin: &Origin) -> Row {
    row.contact.origin = origin.clone();
    match clean_name(name) {
        Some(name) => {
            row.contact.name = Some(name);
            row.name_rank = NameRank::Given;
            row.name_at = None;
        }
        None if *origin == Origin::History && row.name_rank == NameRank::Given => {
            row.name_rank = NameRank::Unnamed;
        }
        None => {}
    }
    row
}

fn tally(tally: &mut Tally, at: Timestamp) {
    tally.count = tally.count.saturating_add(1);
    tally.last = tally.last.max(Some(at));
}

/// `log2(2^score + weight · 2^(t / half-life))`, without leaving the logarithm: the sum itself
/// overflows a float within a few centuries of the epoch at this half-life.
pub fn bump(score: Option<f64>, weight: f64, at: Timestamp) -> f64 {
    let days = at.as_second() as f64 / 86_400.0;
    let term = weight.log2() + days / HALF_LIFE_DAYS;
    match score {
        None => term,
        Some(score) => {
            let (hi, lo) = if score >= term {
                (score, term)
            } else {
                (term, score)
            };
            hi + (lo - hi).exp2().ln_1p() / std::f64::consts::LN_2
        }
    }
}

/// Best first: higher score, entries never heard from last, then by address.
pub fn rank(a: &Row, b: &Row) -> Ordering {
    match (a.score, b.score) {
        (Some(x), Some(y)) => y.total_cmp(&x),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
    .then_with(|| a.contact.address.cmp(&b.contact.address))
}

/// The words a prefix may match: the whole address, its local part and its domain as written,
/// and the folded words of the local part and the name, each once.
pub fn key_words(contact: &Contact) -> Vec<String> {
    let (local, domain) = contact
        .address
        .rsplit_once('@')
        .unwrap_or((contact.address.as_str(), ""));
    let mut words = vec![contact.address.clone(), local.to_owned(), domain.to_owned()];
    words.extend(search_tokens(local));
    words.extend(contact.name.iter().flat_map(|n| search_tokens(n)));
    let mut seen: Vec<String> = Vec::new();
    for word in words {
        if !word.is_empty() && !seen.contains(&word) {
            seen.push(word);
        }
    }
    seen
}

/// [`key_words`], space-separated with a space at each end so a match at the start of any word
/// is `instr(keys, ' ' || word)`.
pub fn keys(contact: &Contact) -> String {
    format!(" {} ", key_words(contact).join(" "))
}

/// What someone typed into a recipient field, ready to match against [`keys`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Needle {
    /// Lower-cased and trimmed, for a prefix of an address, local part or domain.
    raw: String,
    /// Folded words, each of which must begin some key: `ren mü` finds "Renée Müller".
    words: Vec<String>,
}

impl Needle {
    pub fn new(typed: &str) -> Self {
        Self {
            raw: typed.trim().to_lowercase(),
            words: search_tokens(typed),
        }
    }

    /// Whether an entry with these [`keys`] matches.
    pub fn matches(&self, keys: &str) -> bool {
        if self.raw.is_empty() {
            return true;
        }
        let keys: Vec<&str> = keys.split_whitespace().collect();
        let begins = |w: &str| keys.iter().any(|k| k.starts_with(w));
        begins(&self.raw) || (!self.words.is_empty() && self.words.iter().all(|w| begins(w)))
    }

    /// Two strings such that every match has `' ' || one of them` somewhere in its keys, for a
    /// store to narrow by before [`Needle::matches`] decides. `None` matches everything.
    pub fn narrow(&self) -> Option<(String, String)> {
        if self.raw.is_empty() {
            return None;
        }
        let word = self.words.first().unwrap_or(&self.raw).clone();
        Some((self.raw.clone(), word))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(day: i64) -> Timestamp {
        Timestamp::from_second(1_700_000_000 + day * 86_400).unwrap()
    }

    fn addr(name: Option<&str>, email: &str) -> Address {
        Address {
            name: name.map(str::to_owned),
            email: email.parse().unwrap(),
        }
    }

    #[test]
    fn addresses_are_normalised_or_refused() {
        const CASES: &[(&str, Option<&str>)] = &[
            (" Ada@Example.TEST ", Some("ada@example.test")),
            ("<bob@x.test>", Some("bob@x.test")),
            ("undisclosed-recipients:;", None),
            ("@x.test", None),
            ("a@", None),
            ("a b@x.test", None),
        ];
        for (input, expected) in CASES {
            assert_eq!(normalise(input).as_deref(), *expected, "{input:?}");
        }
    }

    #[test]
    fn a_name_that_is_empty_or_an_address_is_no_name() {
        const CASES: &[(Option<&str>, Option<&str>)] = &[
            (Some("  Ada   Lovelace "), Some("Ada Lovelace")),
            (Some("\"Bob\""), Some("Bob")),
            (Some("bob@x.test"), None),
            (Some("   "), None),
            (None, None),
        ];
        for (input, expected) in CASES {
            assert_eq!(clean_name(*input).as_deref(), *expected, "{input:?}");
        }
    }

    #[test]
    fn list_headers_are_found_in_the_header_section_only() {
        const CASES: &[(&str, bool)] = &[
            ("From: a@x\r\nList-Id: <l.x.test>\r\n\r\nbody", true),
            ("From: a@x\r\nlist-id:<l.x.test>\r\n\r\n", true),
            ("Precedence: bulk\r\n\r\n", true),
            ("Precedence: first-class\r\n\r\n", false),
            ("X-List-Id-Ish: 1\r\n\r\n", false),
            ("From: a@x\r\n\r\nList-Id: <in the body>\r\n", false),
            (
                "Subject: a\r\n List-Id: folded, not a header\r\n\r\n",
                false,
            ),
        ];
        for (input, expected) in CASES {
            assert_eq!(listed(input.as_bytes()), *expected, "{input:?}");
        }
    }

    #[test]
    fn a_sent_message_writes_to_each_recipient_once_and_not_to_the_sender() {
        let from = addr(Some("Me"), "me@x.test");
        let to = [addr(Some("Ada"), "Ada@x.test"), addr(None, "me@x.test")];
        let cc = [addr(Some("Ada L."), "ada@x.test")];
        let seen = Seen {
            mailbox: MailboxRole::Sent,
            date: at(0),
            from: &from,
            to: &to,
            cc: &cc,
            bcc: &[],
            subject: "hi",
            sender: Kind::Person,
        };
        assert_eq!(
            events(&seen),
            [
                ("me@x.test".to_owned(), Event::Own),
                (
                    "ada@x.test".to_owned(),
                    Event::Written {
                        at: at(0),
                        name: Some("Ada".into())
                    }
                ),
            ]
        );
    }

    #[test]
    fn spam_and_drafts_teach_nothing() {
        let from = addr(None, "a@x.test");
        for mailbox in [MailboxRole::Spam, MailboxRole::Drafts] {
            let seen = Seen {
                mailbox,
                date: at(0),
                from: &from,
                to: &[],
                cc: &[],
                bcc: &[],
                subject: "",
                sender: Kind::Person,
            };
            assert!(events(&seen).is_empty(), "{mailbox:?}");
        }
    }

    #[test]
    fn a_written_name_outranks_a_received_one_and_a_given_one_outranks_both() {
        let row = Row::new("a@x.test");
        let row = apply(
            row,
            None,
            &Event::Written {
                at: at(0),
                name: Some("Typed".into()),
            },
        );
        let row = apply(
            row,
            None,
            &Event::Received {
                at: at(5),
                name: Some("Theirs".into()),
                looks: Kind::Person,
            },
        );
        assert_eq!(row.contact.name.as_deref(), Some("Typed"));
        let row = given(row, Some("Mine"), &Origin::Manual);
        let row = apply(
            row,
            None,
            &Event::Written {
                at: at(9),
                name: Some("Later".into()),
            },
        );
        assert_eq!(row.contact.name.as_deref(), Some("Mine"));
        let row = given(row, None, &Origin::History);
        let row = apply(
            row,
            None,
            &Event::Received {
                at: at(10),
                name: Some("Theirs again".into()),
                looks: Kind::Person,
            },
        );
        assert_eq!(row.contact.name.as_deref(), Some("Theirs again"));
    }

    #[test]
    fn among_names_from_one_source_the_most_recent_wins_whatever_order_they_arrive_in() {
        let row = Row::new("a@x.test");
        let newer = Event::Received {
            at: at(9),
            name: Some("New".into()),
            looks: Kind::Person,
        };
        let older = Event::Received {
            at: at(1),
            name: Some("Old".into()),
            looks: Kind::Person,
        };
        let row = apply(apply(row, None, &newer), None, &older);
        assert_eq!(row.contact.name.as_deref(), Some("New"));
        assert_eq!(row.contact.received.count, 2);
        assert_eq!(row.contact.received.last, Some(at(9)));
    }

    #[test]
    fn writing_once_outranks_receiving_a_few_times_but_not_forever() {
        let wrote = apply(
            Row::new("w@x.test"),
            None,
            &Event::Written {
                at: at(0),
                name: None,
            },
        );
        let heard = |days: &[i64]| {
            days.iter().fold(Row::new("r@x.test"), |row, d| {
                apply(
                    row,
                    None,
                    &Event::Received {
                        at: at(*d),
                        name: None,
                        looks: Kind::Person,
                    },
                )
            })
        };
        assert_eq!(rank(&wrote, &heard(&[0, 1, 2])), Ordering::Less);
        // A year of weekly mail since: the written-to one has decayed past it.
        let weekly: Vec<i64> = (0..52).map(|w| w * 7).collect();
        assert_eq!(rank(&wrote, &heard(&weekly)), Ordering::Greater);
    }

    #[test]
    fn a_bulk_sender_is_hidden_until_written_to_and_the_user_never_is() {
        let bulk = apply(
            Row::new("news@x.test"),
            None,
            &Event::Received {
                at: at(0),
                name: None,
                looks: Kind::Bulk,
            },
        );
        assert!(!bulk.contact.offered());
        let written = apply(
            bulk.clone(),
            None,
            &Event::Written {
                at: at(1),
                name: None,
            },
        );
        assert!(written.contact.offered());
        assert!(given(bulk, None, &Origin::Manual).contact.offered());
        let own = apply(Row::new("me@x.test"), None, &Event::Own);
        assert!(!own.contact.offered());
    }

    #[test]
    fn a_prefix_matches_the_start_of_any_word_of_the_name_or_address() {
        let contact = Contact {
            name: Some("Renée O'Brien-Müller".into()),
            ..Row::new("r.obrien@mail.example.test").contact
        };
        let keys = keys(&contact);
        const CASES: &[(&str, bool)] = &[
            ("", true),
            ("ren", true),
            ("RENEE", true),
            ("mul", true),
            ("müller", true),
            ("brien", true),
            ("obr", true),
            ("r.ob", true),
            ("mail.ex", true),
            ("r.obrien@m", true),
            ("ren mül", true),
            ("ren smith", false),
            ("enée", false),
            ("example", false),
        ];
        for (typed, expected) in CASES {
            let needle = Needle::new(typed);
            assert_eq!(needle.matches(&keys), *expected, "{typed:?} in {keys:?}");
            if *expected && let Some((raw, word)) = needle.narrow() {
                assert!(
                    keys.contains(&format!(" {raw}")) || keys.contains(&format!(" {word}")),
                    "narrowing would drop {typed:?}"
                );
            }
        }
    }

    #[test]
    fn key_words_are_the_words_of_keys() {
        let contact = Contact {
            name: Some("Renée Müller".into()),
            ..Row::new("renee@example.test").contact
        };
        let words = key_words(&contact);
        assert!(words.contains(&"renee@example.test".to_owned()));
        assert!(words.contains(&"example.test".to_owned()));
        assert!(words.contains(&"muller".to_owned()));
        assert_eq!(keys(&contact), format!(" {} ", words.join(" ")));
        let mut once = words.clone();
        once.sort();
        once.dedup();
        assert_eq!(once.len(), words.len(), "each word once");
    }

    #[test]
    fn a_list_header_makes_a_received_sender_bulk_and_nothing_else_does() {
        let listed = b"List-Id: Talk <talk.example.test>\r\n\r\nhi";
        assert_eq!(sender_kind(MailboxRole::Inbox, Some(listed)), Kind::Bulk);
        assert_eq!(sender_kind(MailboxRole::Sent, Some(listed)), Kind::Person);
        assert_eq!(sender_kind(MailboxRole::Inbox, None), Kind::Person);
        assert_eq!(
            sender_kind(MailboxRole::Inbox, Some(b"Subject: hi\r\n\r\n")),
            Kind::Person
        );
    }

    #[test]
    fn a_submission_is_learned_from_its_draft_else_from_its_envelope() {
        let to = [addr(Some("Bob Typed"), "Bob@x.test")];
        let bcc = [addr(None, "hidden@x.test")];
        let draft = Submission {
            to: &to,
            cc: &[],
            bcc: &bcc,
            subject: "Plans",
        };
        let rcpt = vec!["bob@x.test".to_owned(), "hidden@x.test".to_owned()];
        let (print, events) = submitted(Some(draft), "me@x.test", &rcpt, at(1));
        assert_eq!(print, fingerprint([&to, &[]], "Plans"));
        assert_eq!(events.len(), 3, "the sender and two recipients: {events:?}");
        assert!(events.contains(&(
            "bob@x.test".to_owned(),
            Event::Written {
                at: at(1),
                name: Some("Bob Typed".to_owned())
            }
        )));

        let rcpt = vec!["bob@x.test".to_owned(), "not an address".to_owned()];
        let (print, events) = submitted(None, "me@x.test", &rcpt, at(1));
        assert_eq!(print, fingerprint([&[addr(None, "bob@x.test")], &[]], ""));
        assert_eq!(events.len(), 2);

        let (_, none) = submitted(None, "nobody", &rcpt, at(1));
        assert_eq!(none, vec![], "a sender that is no address teaches nothing");
    }

    #[test]
    fn a_sent_copy_and_its_submission_share_a_fingerprint() {
        let a = [addr(Some("Ada"), "Ada@x.test")];
        let b = [addr(None, "b@x.test")];
        assert_eq!(
            fingerprint([&a, &b], "Lunch "),
            fingerprint([&b, &a], "Lunch")
        );
        assert_ne!(
            fingerprint([&a, &[]], "Lunch"),
            fingerprint([&b, &[]], "Lunch")
        );
    }
}
