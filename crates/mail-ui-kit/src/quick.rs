//! What narrows the list, chosen from the Filter button's menu: Unread, Starred and Has
//! Attachments, a span of dates, and in a search one account or one mailbox.
//!
//! None of it is state of its own: each is a search operator the window already reads
//! (`is:unread`, `newer:7d`, `in:sent`), and choosing one writes it into the search line, where
//! the header shows it as the chip it is. A line made of nothing but the first three and dates
//! does not search: it narrows the place the list is in, so Unread in the Inbox is the unread
//! mail of the Inbox ([`narrows`], and [`crate::view::Shell::narrowing`]). Any other word or
//! operator in the line makes it a search of all mail, which these then hold as they hold any
//! search.

use crate::view::{OwnPlace, Place, PlaceId};
use jiff::civil::Date;
use mail_domain::{AccountId, DateRange, Filter, Hue, LabelId};
use mail_logic::query::Names;
use mail_logic::search::{terms_like, with_term, without_terms_like};
use mail_ui_model::copy;

/// One of the three that are on or off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Toggle {
    Unread,
    Starred,
    Attachments,
}

impl Toggle {
    /// Every toggle, in the order the menu lists them.
    pub const ALL: [Toggle; 3] = [Toggle::Unread, Toggle::Starred, Toggle::Attachments];

    /// The search term the toggle is: what typing it into the search asks for.
    pub fn term(self) -> &'static str {
        match self {
            Toggle::Unread => "is:unread",
            Toggle::Starred => "is:starred",
            Toggle::Attachments => "has:attachment",
        }
    }

    /// What the toggle keeps: its term, read as a search reads it.
    pub fn filter(self) -> Filter {
        mail_logic::query::parse_with(
            self.term(),
            &jiff::tz::TimeZone::UTC,
            &mail_logic::query::unnamed,
        )
    }

    /// Its words in the menu.
    pub fn label(self) -> &'static str {
        match self {
            Toggle::Unread => copy::controls::FILTER_UNREAD,
            Toggle::Starred => copy::controls::FILTER_STARRED,
            Toggle::Attachments => copy::controls::FILTER_ATTACHMENTS,
        }
    }

    /// Whether the search `line` holds the toggle's term.
    pub fn is_on(self, line: &str) -> bool {
        mail_logic::search::has_term(line, self.term())
    }

    /// `line` with the toggle's term added at its end, or taken out of wherever it stands.
    pub fn flip(self, line: &str) -> String {
        mail_logic::search::toggle_term(line, self.term())
    }
}

/// The toggles the search `line` holds, in the menu's order.
pub fn on(line: &str) -> Vec<Toggle> {
    Toggle::ALL
        .into_iter()
        .filter(|toggle| toggle.is_on(line))
        .collect()
}

/// A span of dates the menu offers, up to now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Span {
    Today,
    Week,
    Month,
    Year,
}

impl Span {
    /// Every span, in the order the menu lists them.
    pub const ALL: [Span; 4] = [Span::Today, Span::Week, Span::Month, Span::Year];

    /// The search term the span is, on the day `today`.
    pub fn term(self, today: Date) -> String {
        match self {
            Span::Today => format!("after:{today}"),
            Span::Week => "newer:7d".to_owned(),
            Span::Month => "newer:30d".to_owned(),
            Span::Year => "newer:1y".to_owned(),
        }
    }

    /// Its words in the menu.
    pub fn label(self) -> &'static str {
        match self {
            Span::Today => copy::menus::DATE_TODAY,
            Span::Week => copy::menus::DATE_WEEK,
            Span::Month => copy::menus::DATE_MONTH,
            Span::Year => copy::menus::DATE_YEAR,
        }
    }

    /// Whether the search `line` is held to this span, on the day `today`.
    pub fn is_on(self, line: &str, today: Date) -> bool {
        mail_logic::search::has_term(line, &self.term(today))
    }

    /// `line` held to this span in place of any other dates, or to no dates if it was this one.
    pub fn flip(self, line: &str, today: Date) -> String {
        let without = without_terms_like(line, &mail_logic::query::unnamed, is_date);
        if self.is_on(line, today) {
            without
        } else {
            with_term(&without, &self.term(today))
        }
    }
}

/// An end of a span of dates with a day of the person's own choosing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    /// That day and later.
    After,
    /// Earlier than that day.
    Before,
}

impl Edge {
    /// Whether `term` is a date that bounds this end.
    fn bounds(self, term: &Filter) -> bool {
        match self {
            Edge::After => matches!(
                term,
                Filter::NewerThan(_) | Filter::Date(DateRange { from: Some(_), .. })
            ),
            Edge::Before => matches!(
                term,
                Filter::OlderThan(_) | Filter::Date(DateRange { to: Some(_), .. })
            ),
        }
    }

    /// `line` with `day` at this end, in place of any date there.
    pub fn set(self, line: &str, day: Date) -> String {
        let without =
            without_terms_like(line, &mail_logic::query::unnamed, |term| self.bounds(term));
        let field = match self {
            Edge::After => "after",
            Edge::Before => "before",
        };
        with_term(&without, &format!("{field}:{day}"))
    }

    /// Whether the search `line` has a day at this end, which a [`Span`] is not.
    pub fn is_on(self, line: &str, today: Date) -> bool {
        let dates =
            |line: &str| terms_like(line, &mail_logic::query::unnamed, |term| self.bounds(term));
        let spans: Vec<Filter> = Span::ALL
            .iter()
            .flat_map(|span| dates(&span.term(today)))
            .collect();
        dates(line).iter().any(|date| !spans.contains(date))
    }
}

/// The mailboxes In offers, in the sidebar's order, each by its name and the term it is searched
/// by. Drafts are not conversations, and no search lists them.
pub const MAILBOXES: [(&str, &str); 5] = [
    (copy::titles::INBOX, "in:inbox"),
    (copy::titles::ARCHIVE, "in:archive"),
    (copy::titles::SENT, "in:sent"),
    (copy::titles::SPAM, "in:spam"),
    (copy::titles::TRASH, "in:trash"),
];

/// The search for what `place` holds, `names` being the labels a search knows. `None` for one no
/// search finds: drafts, which are not conversations, a folder, a saved view, and the lists kept
/// by what was done rather than by what the mail is.
pub fn search_of(place: &Place, labels: &[(String, LabelId)]) -> Option<String> {
    let term = match &place.id {
        PlaceId::Own(own) => match own {
            OwnPlace::Inbox => "in:inbox",
            OwnPlace::Archive => "in:archive",
            OwnPlace::Sent => "in:sent",
            OwnPlace::Spam => "in:spam",
            OwnPlace::Trash => "in:trash",
            OwnPlace::Starred => "is:starred",
            OwnPlace::Snoozed => "is:snoozed",
            OwnPlace::Pinned => "is:pinned",
            OwnPlace::Vips => "is:vip",
            OwnPlace::Drafts | OwnPlace::Scheduled | OwnPlace::Waiting | OwnPlace::History => {
                return None;
            }
        },
        PlaceId::Label(id) => {
            return labels
                .iter()
                .find(|(_, label)| label == id)
                .map(|(name, _)| format!("label:{}", quoted(name)));
        }
        PlaceId::Folder(_) | PlaceId::View(_) => return None,
    };
    Some(term.to_owned())
}

/// The most of a passage a search is made of: enough to find it by.
const PASSAGE: usize = 100;

/// The search for `words` as they stand in a message: a phrase, or the one word. `None` when they
/// hold nothing to search for.
pub fn passage(words: &str) -> Option<String> {
    let mut line = String::new();
    for word in words.split_whitespace().map(|word| word.replace('"', "")) {
        if !line.is_empty() {
            if line.len() + word.len() > PASSAGE {
                break;
            }
            line.push(' ');
        }
        line.push_str(&word);
    }
    let line = line.trim();
    line.chars()
        .any(char::is_alphanumeric)
        // Quoted even when it is one word, which might otherwise be read as an operator.
        .then(|| format!("\"{line}\""))
}

/// `name` as the value of an operator: in quotes where it has a space in it.
fn quoted(name: &str) -> String {
    let name = name.replace('"', "");
    match name.contains(char::is_whitespace) {
        true => format!("\"{name}\""),
        false => name,
    }
}

/// `line` held to the mailbox `term` names in place of any other, or to none if it was that one.
pub fn flip_mailbox(line: &str, term: &str) -> String {
    let without = without_terms_like(line, &mail_logic::query::unnamed, is_mailbox);
    if mail_logic::search::has_term(line, term) {
        without
    } else {
        with_term(&without, term)
    }
}

/// The search term for the account at `address`.
pub fn account_term(address: &str) -> String {
    format!("account:{address}")
}

/// The accounts the search `line` is held to.
pub fn accounts(line: &str, names: &dyn Names) -> Vec<AccountId> {
    terms_like(line, names, is_account)
        .into_iter()
        .filter_map(|term| match term {
            Filter::Account(id) => Some(id),
            _ => None,
        })
        .collect()
}

/// `line` held to `account`, at `address`, in place of any other, or to none if it was that one.
pub fn flip_account(line: &str, account: &AccountId, address: &str, names: &dyn Names) -> String {
    let without = without_terms_like(line, names, is_account);
    if accounts(line, names).contains(account) {
        without
    } else {
        with_term(&without, &account_term(address))
    }
}

fn is_date(term: &Filter) -> bool {
    matches!(
        term,
        Filter::NewerThan(_) | Filter::OlderThan(_) | Filter::Date(_)
    )
}

fn is_mailbox(term: &Filter) -> bool {
    matches!(term, Filter::InMailbox(_))
}

fn is_account(term: &Filter) -> bool {
    matches!(term, Filter::Account(_))
}

fn is_toggle(term: &Filter) -> bool {
    Toggle::ALL
        .into_iter()
        .any(|toggle| toggle.filter() == *term)
}

fn is_flag(term: &Filter) -> bool {
    matches!(term, Filter::Flag(_))
}

/// Whether the menu is where `term` is chosen and let go.
fn is_offered(term: &Filter) -> bool {
    is_toggle(term) || is_flag(term) || is_date(term) || is_mailbox(term) || is_account(term)
}

/// The search term for a flag of `hue`.
fn flag_term(hue: Hue) -> String {
    format!("flag:{}", hue.as_str())
}

/// Whether the search `line` is held to flags of `hue`.
pub fn is_flagged(line: &str, hue: Hue) -> bool {
    mail_logic::search::has_term(line, &flag_term(hue))
}

/// `line` held to flags of `hue` in place of any other colour, or to none if it was that one.
pub fn flip_flag(line: &str, hue: Hue) -> String {
    let without = without_terms_like(line, &mail_logic::query::unnamed, is_flag);
    if is_flagged(line, hue) {
        without
    } else {
        with_term(&without, &flag_term(hue))
    }
}

/// Whether the search `line` says itself where it looks: an account or a mailbox.
pub fn says_where(line: &str, names: &dyn Names) -> bool {
    !terms_like(line, names, |term| is_mailbox(term) || is_account(term)).is_empty()
}

/// Whether the search `line` holds anything the menu offers: the list is narrowed.
pub fn is_active(line: &str, names: &dyn Names) -> bool {
    !terms_like(line, names, is_offered).is_empty()
}

/// `line` with everything the menu offers taken out and the rest of it as typed.
pub fn cleared(line: &str, names: &dyn Names) -> String {
    without_terms_like(line, names, is_offered)
}

/// Whether the search `line` is made of toggles, a flag colour and dates alone, and so narrows the place rather
/// than searching all mail.
pub fn narrows(line: &str) -> bool {
    mail_logic::search::only_terms_like(line, |term| {
        is_toggle(term) || is_flag(term) || is_date(term)
    })
}

/// The toggles, flag colour and dates `line` holds as one narrowing of their own. `None` while there is none.
pub fn filter(line: &str) -> Option<Filter> {
    let mut held: Vec<Filter> = on(line).into_iter().map(Toggle::filter).collect();
    held.extend(terms_like(line, &mail_logic::query::unnamed, |term| {
        is_flag(term) || is_date(term)
    }));
    match held.len() {
        0 => None,
        1 => held.pop(),
        _ => Some(Filter::And(held)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::{ReadState, Star};
    use mail_logic::query::unnamed;

    /// The toggles a line holds are joined with `And` in the menu's order however they were
    /// turned on; none leaves nothing to narrow by.
    #[test]
    fn the_toggles_in_a_line_are_one_narrowing() {
        let line = |toggles: &[Toggle]| {
            toggles
                .iter()
                .fold(String::new(), |line, toggle| toggle.flip(&line))
        };
        let unread = || Filter::Read(ReadState::Unread);
        let starred = || Filter::Starred(Star::Starred);
        let cases: [(&str, &[Toggle], Option<Filter>); 5] = [
            ("none", &[], None),
            ("unread", &[Toggle::Unread], Some(unread())),
            (
                "attachments then unread",
                &[Toggle::Attachments, Toggle::Unread],
                Some(Filter::And(vec![unread(), Filter::HasAttachment])),
            ),
            (
                "all three",
                &[Toggle::Starred, Toggle::Attachments, Toggle::Unread],
                Some(Filter::And(vec![
                    unread(),
                    starred(),
                    Filter::HasAttachment,
                ])),
            ),
            (
                "unread twice is off",
                &[Toggle::Unread, Toggle::Unread],
                None,
            ),
        ];
        for (name, toggles, want) in cases {
            let line = line(toggles);
            assert_eq!(filter(&line), want, "{name}: {line:?}");
            assert_eq!(is_active(&line, &unnamed), want.is_some(), "{name}");
        }
    }

    /// Clearing takes the toggles out and leaves the words and the other operators; only a line
    /// of toggles narrows a place.
    #[test]
    fn clearing_leaves_the_rest_and_only_toggles_narrow() {
        assert_eq!(
            cleared(
                "is:unread lunch from:ada has:attachment newer:7d in:sent",
                &unnamed
            ),
            "lunch from:ada"
        );
        assert_eq!(
            on("x is:starred y is:unread"),
            [Toggle::Unread, Toggle::Starred]
        );
        assert!(narrows("is:unread has:attachment"));
        assert!(!narrows("is:unread lunch"));
        assert!(!narrows(""));
        assert!(narrows("is:unread newer:7d"));
        assert!(!narrows("in:sent"));
    }

    /// One flag colour at a time: it narrows the place, and a second press lets it go.
    #[test]
    fn a_flag_colour_takes_the_other_s_place() {
        let red = flip_flag("is:unread", Hue::Red);
        assert_eq!(red, "is:unread flag:red");
        assert!(narrows(&red) && is_active(&red, &unnamed) && is_flagged(&red, Hue::Red));
        let blue = flip_flag(&red, Hue::Blue);
        assert_eq!(blue, "is:unread flag:blue");
        assert_eq!(
            filter(&blue),
            Some(Filter::And(vec![
                Filter::Read(ReadState::Unread),
                Filter::Flag(Hue::Blue),
            ]))
        );
        assert_eq!(flip_flag(&blue, Hue::Blue), "is:unread");
        assert_eq!(cleared("lunch flag:blue", &unnamed), "lunch");
    }

    /// A span takes the place of whatever dates the line had, and is let go by a second press; a
    /// day of one's own replaces only its own end.
    #[test]
    fn dates_take_each_other_s_place() {
        let today = jiff::civil::date(2026, 9, 23);
        let other = jiff::civil::date(2026, 9, 1);
        let week = Span::Week.flip("lunch older:2w after:2026-01-01", today);
        assert_eq!(week, "lunch newer:7d");
        assert!(Span::Week.is_on(&week, today));
        assert!(!Edge::After.is_on(&week, today));
        let ended = Edge::Before.set(&week, other);
        assert!(Edge::Before.is_on(&ended, today) && !Edge::After.is_on(&ended, today));
        assert_eq!(Span::Week.flip(&week, today), "lunch");
        assert_eq!(Span::Today.flip("", today), "after:2026-09-23");

        let after = Edge::After.set(&week, other);
        assert_eq!(after, "lunch after:2026-09-01");
        assert!(Edge::After.is_on(&after, today));
        let both = Edge::Before.set(&after, today);
        assert_eq!(both, "lunch after:2026-09-01 before:2026-09-23");
        assert_eq!(
            Edge::Before.set(&both, other),
            "lunch after:2026-09-01 before:2026-09-01"
        );
    }

    /// What was selected is searched for as the phrase it is, its own quotes and line ends out of
    /// it, and no longer than is needed.
    #[test]
    fn a_passage_is_searched_for_as_a_phrase() {
        let cases = [
            ("lunch", Some("\"lunch\"")),
            ("  lunch on\n  \"Friday\" ", Some("\"lunch on Friday\"")),
            ("from:ada", Some("\"from:ada\"")),
            (" -- \n", None),
            ("", None),
        ];
        for (words, want) in cases {
            assert_eq!(passage(words).as_deref(), want, "{words:?}");
        }
        let long = passage(&"word ".repeat(200)).expect("a passage");
        assert!(long.len() <= PASSAGE + 2, "{}", long.len());
    }

    /// A place's search finds that place: read back, it is the filter of its name.
    #[test]
    fn a_place_is_searched_by_the_term_that_means_it() {
        let travel = LabelId::from_uuid(uuid::Uuid::from_u128(7));
        let labels = [("My Travel".to_owned(), travel)];
        for place in crate::view::default_places() {
            let Some(line) = search_of(&place, &labels) else {
                continue;
            };
            assert!(
                mail_logic::search::only_terms_like(&line, |_| true),
                "{line} is not one operator"
            );
        }
        let label = Place {
            id: PlaceId::Label(travel),
            name: "My Travel".to_owned(),
            source: crate::view::Source::Mail(Filter::HasLabel(travel)),
            unread: None,
        };
        let line = search_of(&label, &labels).expect("a label is searched by its name");
        assert_eq!(line, "label:\"My Travel\"");
        let names = mail_logic::query::Known {
            labels: &labels,
            accounts: &[],
        };
        assert_eq!(
            terms_like(&line, &names, |_| true),
            [Filter::HasLabel(travel)]
        );
    }

    /// One mailbox and one account at a time, the same press letting it go.
    #[test]
    fn a_mailbox_and_an_account_are_one_at_a_time() {
        assert_eq!(flip_mailbox("lunch in:inbox", "in:sent"), "lunch in:sent");
        assert_eq!(flip_mailbox("lunch in:sent", "in:sent"), "lunch");

        let id = |n| mail_domain::id::account_id_from_uuid(uuid::Uuid::from_u128(n));
        let known = [
            ("a@x.test".to_owned(), id(1)),
            ("b@x.test".to_owned(), id(2)),
        ];
        let names = mail_logic::query::Known {
            labels: &[],
            accounts: &known,
        };
        let one = flip_account("lunch", &id(1), "a@x.test", &names);
        assert_eq!(one, "lunch account:a@x.test");
        assert_eq!(accounts(&one, &names), [id(1)]);
        let two = flip_account(&one, &id(2), "b@x.test", &names);
        assert_eq!(two, "lunch account:b@x.test");
        assert_eq!(flip_account(&two, &id(2), "b@x.test", &names), "lunch");
        assert!(is_active(&two, &names));
        assert!(says_where(&two, &names));
        assert!(says_where("lunch in:sent", &names));
        assert!(!says_where("lunch is:unread", &names));
        assert_eq!(cleared(&two, &names), "lunch");
    }
}
