//! The words a search understands, as one table. [`crate::query`] reads a term by looking it up
//! here and the search field's tips are these rows, so an operator the parser knows is one a
//! person is told about.

use crate::query::Names;
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use mail_domain::{
    Category, DateRange, FileNameMatch, Filter, Hue, MailboxRole, ReadState, Star, TextMatch,
};

/// What an operator or a form is for. The window words each one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum About {
    From,
    To,
    Cc,
    Subject,
    HasAttachment,
    FileName,
    Unread,
    Read,
    Starred,
    Unstarred,
    Pinned,
    Snoozed,
    Muted,
    Flag,
    Kept,
    Vip,
    MailingList,
    In,
    Category,
    Label,
    Before,
    After,
    Newer,
    Older,
    Account,
    Larger,
    Smaller,
    Size,
    Not,
    Either,
    Phrase,
    Pattern,
}

/// One thing a person can be told to type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tip {
    /// What a press puts in the field: `from:`, `is:unread`.
    pub typed: &'static str,
    /// A whole term that works: `from:ada`.
    pub example: &'static str,
    pub about: About,
}

/// How a value after a field is read.
type Reads = fn(&str, &TimeZone, &dyn Names) -> Option<Filter>;

#[derive(Debug, Clone, Copy)]
enum Takes {
    /// Any value the function can read.
    Value(Reads),
    /// One of these words, and no other.
    Word(&'static [&'static str], fn() -> Filter),
}

/// One row of the table: a field, what may follow it, and its tip.
#[derive(Debug, Clone, Copy)]
pub struct Operator {
    /// The field, then its other spellings, without the colon.
    pub fields: &'static [&'static str],
    takes: Takes,
    pub tip: Tip,
}

const fn value(
    fields: &'static [&'static str],
    reads: Reads,
    typed: &'static str,
    example: &'static str,
    about: About,
) -> Operator {
    Operator {
        fields,
        takes: Takes::Value(reads),
        tip: Tip {
            typed,
            example,
            about,
        },
    }
}

/// A row whose whole term is one of `words` after its field; `typed` is its usual spelling.
const fn word(
    fields: &'static [&'static str],
    words: &'static [&'static str],
    filter: fn() -> Filter,
    typed: &'static str,
    about: About,
) -> Operator {
    Operator {
        fields,
        takes: Takes::Word(words, filter),
        tip: Tip {
            typed,
            example: typed,
            about,
        },
    }
}

/// Every operator, most used first.
pub const OPERATORS: &[Operator] = &[
    value(
        &["from"],
        |v, _, _| Some(Filter::From(matched(v))),
        "from:",
        "from:ada",
        About::From,
    ),
    value(
        &["to"],
        |v, _, _| Some(Filter::To(matched(v))),
        "to:",
        "to:bob",
        About::To,
    ),
    // The Cc line alone: `to:` reads everyone the conversation was addressed to, copied or not.
    value(
        &["cc"],
        |v, _, _| Some(Filter::Cc(matched(v))),
        "cc:",
        "cc:carol",
        About::Cc,
    ),
    value(
        &["subject"],
        |v, _, _| Some(Filter::Subject(matched(v))),
        "subject:",
        "subject:lunch",
        About::Subject,
    ),
    word(
        &["has"],
        &["attachment", "attachments", "file"],
        || Filter::HasAttachment,
        "has:attachment",
        About::HasAttachment,
    ),
    value(
        &["filename"],
        filename,
        "filename:",
        "filename:*.pdf",
        About::FileName,
    ),
    word(
        &["is"],
        &["unread"],
        || Filter::Read(ReadState::Unread),
        "is:unread",
        About::Unread,
    ),
    word(
        &["is"],
        &["read"],
        || Filter::Read(ReadState::Read),
        "is:read",
        About::Read,
    ),
    word(
        &["is"],
        &["starred", "flagged"],
        || Filter::Starred(Star::Starred),
        "is:starred",
        About::Starred,
    ),
    word(
        &["is"],
        &["unstarred"],
        || Filter::Starred(Star::Unstarred),
        "is:unstarred",
        About::Unstarred,
    ),
    word(
        &["is"],
        &["pinned"],
        || Filter::Pinned,
        "is:pinned",
        About::Pinned,
    ),
    word(
        &["is"],
        &["snoozed"],
        || Filter::Snoozed,
        "is:snoozed",
        About::Snoozed,
    ),
    word(
        &["is"],
        &["muted"],
        || Filter::Muted,
        "is:muted",
        About::Muted,
    ),
    value(&["flag"], flag, "flag:", "flag:red", About::Flag),
    // Starred or pinned. The one `Or` a term stands for.
    word(
        &["is"],
        &["kept"],
        crate::mailbox_filter::kept_filter,
        "is:kept",
        About::Kept,
    ),
    // Whoever is on the VIP list when the filter is asked, not whoever was when it was typed: a
    // saved view or a rule that says it follows the list.
    word(
        &["is"],
        &["vip", "vips"],
        || Filter::Vip,
        "is:vip",
        About::Vip,
    ),
    word(
        &["is"],
        &["list"],
        || Filter::MailingList,
        "is:list",
        About::MailingList,
    ),
    value(
        &["in"],
        // A value that names no mailbox is not a mailbox filter.
        |v, _, _| v.parse::<MailboxRole>().ok().map(Filter::InMailbox),
        "in:",
        "in:archive",
        About::In,
    ),
    value(&["label"], label, "label:", "label:travel", About::Label),
    // A name that is not one of Gmail's tabs is text, like any unknown value.
    value(
        &["category"],
        |v, _, _| Category::named(v).map(Filter::Category),
        "category:",
        "category:promotions",
        About::Category,
    ),
    // `before` is exclusive and `after` inclusive, matching `DateRange`'s own `>= from` and
    // `< to`: a day named is a whole day, and "before the 25th" should not include it.
    value(
        &["before"],
        |v, zone, _| {
            let to = Some(midnight(v, zone)?);
            Some(Filter::Date(DateRange { from: None, to }))
        },
        "before:",
        "before:2026-01-01",
        About::Before,
    ),
    value(
        &["after"],
        |v, zone, _| {
            let from = Some(midnight(v, zone)?);
            Some(Filter::Date(DateRange { from, to: None }))
        },
        "after:",
        "after:2025-12-25",
        About::After,
    ),
    // Counted back from whenever the filter is asked, so a saved search or a rule means "the
    // last week" each time it runs.
    value(
        &["newer", "newer_than"],
        |v, _, _| span(v).map(Filter::NewerThan),
        "newer:",
        "newer:7d",
        About::Newer,
    ),
    value(
        &["older", "older_than"],
        |v, _, _| span(v).map(Filter::OlderThan),
        "older:",
        "older:2w",
        About::Older,
    ),
    value(
        &["account"],
        account,
        "account:",
        "account:work",
        About::Account,
    ),
    value(
        &["larger"],
        |v, _, _| bytes(v).map(Filter::Larger),
        "larger:",
        "larger:5M",
        About::Larger,
    ),
    value(
        &["smaller"],
        |v, _, _| bytes(v).map(Filter::Smaller),
        "smaller:",
        "smaller:100K",
        About::Smaller,
    ),
    value(&["size"], size, "size:", "size:>1M", About::Size),
];

/// The values of `flag:`, offered once the field is typed. Each is a whole term, one per hue in
/// menu order.
pub const FLAG_COLOURS: [Tip; 7] = [
    colour("flag:red"),
    colour("flag:orange"),
    colour("flag:yellow"),
    colour("flag:green"),
    colour("flag:blue"),
    colour("flag:purple"),
    colour("flag:gray"),
];

const fn colour(typed: &'static str) -> Tip {
    Tip {
        typed,
        example: typed,
        about: About::Flag,
    }
}

/// What a term may be besides a field and its value: how terms are negated, joined and quoted
/// ([`crate::query`]), and the pattern the list's search takes out before them
/// ([`crate::search::extract`]).
pub const FORMS: &[Tip] = &[
    Tip {
        typed: "-",
        example: "-from:newsletter",
        about: About::Not,
    },
    Tip {
        typed: crate::query::OR,
        example: "from:ada OR from:bob",
        about: About::Either,
    },
    Tip {
        typed: "\"",
        example: "\"lunch on friday\"",
        about: About::Phrase,
    },
    Tip {
        typed: "re:/",
        example: "re:/inv[0-9]+/",
        about: About::Pattern,
    },
];

/// Every tip: the operators in the table's order, then the forms.
pub fn tips() -> impl Iterator<Item = Tip> {
    OPERATORS
        .iter()
        .map(|operator| operator.tip)
        .chain(FORMS.iter().copied())
}

/// The search words offered before anything is typed; [`tips`] is all of them.
const USUAL: [&str; 6] = [
    "from:",
    "to:",
    "subject:",
    "has:attachment",
    "is:unread",
    "after:",
];

/// The tips of the few words most searches are made of, in the table's order.
pub fn usual_tips() -> impl Iterator<Item = Tip> {
    tips().filter(|tip| USUAL.contains(&tip.typed))
}

/// The filter `field:value` means, or `None` when the table has no such term.
pub(crate) fn read(field: &str, value: &str, zone: &TimeZone, names: &dyn Names) -> Option<Filter> {
    OPERATORS
        .iter()
        .filter(|operator| {
            operator
                .fields
                .iter()
                .any(|known| known.eq_ignore_ascii_case(field))
        })
        .find_map(|operator| match operator.takes {
            Takes::Value(reads) => reads(value, zone, names),
            Takes::Word(words, filter) => words
                .iter()
                .any(|word| word.eq_ignore_ascii_case(value))
                .then(filter),
        })
}

fn matched(value: &str) -> TextMatch {
    TextMatch::Contains(value.to_owned())
}

fn filename(value: &str, _: &TimeZone, _: &dyn Names) -> Option<Filter> {
    Some(Filter::FileName(match value.strip_prefix("*.") {
        Some(extension) if !extension.is_empty() => FileNameMatch::Extension(extension.to_owned()),
        _ => FileNameMatch::Contains(value.to_owned()),
    }))
}

fn flag(value: &str, _: &TimeZone, _: &dyn Names) -> Option<Filter> {
    Hue::ALL
        .into_iter()
        .find(|hue| hue.as_str().eq_ignore_ascii_case(value))
        .map(Filter::Flag)
}

fn label(value: &str, _: &TimeZone, names: &dyn Names) -> Option<Filter> {
    match names.labels(value).as_slice() {
        // Nothing bears that name: the term becomes text, like any other unknown one.
        [] => None,
        [one] => Some(Filter::HasLabel(*one)),
        // The same word on more than one account. `Or`, because the user meant the word.
        many => Some(Filter::Or(
            many.iter().map(|id| Filter::HasLabel(*id)).collect(),
        )),
    }
}

fn account(value: &str, _: &TimeZone, names: &dyn Names) -> Option<Filter> {
    match names.accounts(value).as_slice() {
        [] => None,
        [one] => Some(Filter::Account(one.clone())),
        many => Some(Filter::Or(
            many.iter().cloned().map(Filter::Account).collect(),
        )),
    }
}

fn size(value: &str, _: &TimeZone, _: &dyn Names) -> Option<Filter> {
    match value.as_bytes().first()? {
        b'>' => bytes(&value[1..]).map(Filter::Larger),
        b'<' => bytes(&value[1..]).map(Filter::Smaller),
        _ => None,
    }
}

/// The start of a named day, in the reader's zone.
///
/// In their zone and not UTC for the reason every date in this project is: "after 2026-09-22"
/// typed in Taipei means after midnight there, which is eight hours before midnight in London.
fn midnight(value: &str, zone: &TimeZone) -> Option<Timestamp> {
    // A value that is no date is no bound, and a midnight past the last instant is none either.
    let date = Date::strptime("%Y-%m-%d", value).ok()?;
    zone.to_timestamp(date.to_datetime(jiff::civil::Time::midnight()))
        // a midnight past the last instant is no bound
        .ok()
}

/// A span typed as a count and a unit: `7d`, `2w`, `3m` (months of thirty days), `1y`. A bare
/// count is days.
fn span(value: &str) -> Option<u32> {
    let value = value.trim();
    let (count, unit) = match value.char_indices().last()? {
        (at, unit) if unit.is_ascii_alphabetic() => (&value[..at], unit.to_ascii_lowercase()),
        _ => (value, 'd'),
    };
    // A count that is not a number is not a span: the term is read as text.
    let count: u32 = count.parse().ok().filter(|n| *n > 0)?;
    let days = match unit {
        'd' => count,
        'w' => count.checked_mul(7)?,
        'm' => count.checked_mul(30)?,
        'y' => count.checked_mul(365)?,
        _ => return None,
    };
    Some(days)
}

/// A size typed as bytes, or with `K`, `M` or `G` (powers of 1024, as sizes are shown): `500`,
/// `100K`, `5M`, `1.5M`.
fn bytes(value: &str) -> Option<u64> {
    let value = value.trim();
    let (number, scale) = match value.char_indices().last()? {
        (at, unit) if unit.is_ascii_alphabetic() => {
            let scale: u64 = match unit.to_ascii_uppercase() {
                'B' => 1,
                'K' => 1024,
                'M' => 1024 * 1024,
                'G' => 1024 * 1024 * 1024,
                _ => return None,
            };
            (&value[..at], scale)
        }
        _ => (value, 1),
    };
    // A whole number, or one with a decimal part, multiplied out in thousandths so `1.5M`
    // needs no float.
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    if whole.is_empty() && fraction.is_empty() {
        return None;
    }
    let whole: u64 = if whole.is_empty() {
        0
    } else {
        // A size that is not a number is not a size: the term is read as text.
        whole.parse().ok()?
    };
    let fraction = format!("{fraction:0<3}");
    // Likewise a fraction that is not digits.
    let thousandths: u64 = fraction.get(..3)?.parse().ok()?;
    whole
        .checked_mul(scale)?
        .checked_add(thousandths.checked_mul(scale)? / 1000)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::{Known, parse_with};
    use mail_domain::id::account_id_from_uuid;

    #[test]
    fn every_hue_is_offered_and_read_as_its_own_flag() {
        let read: Vec<Option<Filter>> = FLAG_COLOURS
            .iter()
            .map(|tip| {
                let (field, value) = tip.typed.split_once(':').unwrap();
                read(field, value, &TimeZone::UTC, &crate::query::unnamed)
            })
            .collect();
        let want: Vec<Option<Filter>> = Hue::ALL.map(|hue| Some(Filter::Flag(hue))).into();
        assert_eq!(read, want);
    }

    /// A tip is only worth showing if typing it does what it says.
    #[test]
    fn every_tip_is_understood() {
        let labels = vec![("travel".to_owned(), mail_domain::LabelId::generate())];
        let accounts = vec![(
            "work@example.com".to_owned(),
            account_id_from_uuid(uuid::Uuid::from_u128(1)),
        )];
        let names = Known {
            labels: &labels,
            accounts: &accounts,
        };
        for tip in tips() {
            if tip.about == About::Pattern {
                let found = crate::search::extract(tip.example).map(|found| found.regex);
                assert!(matches!(found, Ok(Some(_))), "{}", tip.example);
                continue;
            }
            let filter = parse_with(tip.example, &TimeZone::UTC, &names);
            match tip.about {
                About::Not => assert!(matches!(filter, Filter::Not(_)), "{}", tip.example),
                About::Either => assert!(matches!(filter, Filter::Or(_)), "{}", tip.example),
                About::Phrase => assert!(
                    matches!(filter, Filter::Text(TextMatch::Exact(_))),
                    "{}",
                    tip.example
                ),
                _ => assert!(
                    !matches!(filter, Filter::Text(_) | Filter::All),
                    "{} is read as text",
                    tip.example
                ),
            }
        }
    }
}
