//! Table-driven coverage of [`Filter::fit`], one case per semantic decision.
//!
//! `ThreadSummary` values are built as struct literals rather than through
//! `ThreadSummary::derive`: these cases are about the predicate, not about the derivation,
//! and they must not fail for the derivation's reason.

use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::id::account_id_from_uuid;
use mail_domain::{
    Address, Attachments, DateRange, Filter, Hue, LabelId, MailboxRole, MailboxSet, MatchCtx, Mute,
    Pin, ReadState, Snooze, Star, TextMatch, ThreadId, ThreadSummary,
};
use uuid::Uuid;

fn acct_account_a() -> AccountId {
    account_id_from_uuid(Uuid::from_u128(0xA))
}
fn acct_account_b() -> AccountId {
    account_id_from_uuid(Uuid::from_u128(0xB))
}
const LABEL_WORK: LabelId = LabelId::from_uuid(Uuid::from_u128(0x10));
const LABEL_HOME: LabelId = LabelId::from_uuid(Uuid::from_u128(0x11));

/// A fixed instant. No `Utc::now()` anywhere, so a failure reproduces.
fn ts(rfc3339: &str) -> Timestamp {
    rfc3339.parse().expect("fixture timestamp is well-formed")
}

fn now() -> Timestamp {
    ts("2024-01-15T00:00:00Z")
}

fn addr(name: Option<&str>, email: &str) -> Address {
    Address {
        name: name.map(str::to_owned),
        email: email.parse().unwrap(),
    }
}

/// The one summary builder: a plausible base thread, with `tweak` applied to it.
///
/// Base: account A, subject `"Lunch on Friday"`, snippet `"Sounds good, see you at the cafe"`,
/// from `Ada Lovelace <ada@example.com>`, last date 2024-01-10, unread, unstarred, in
/// `Inbox`+`Sent`, labelled `work`, no attachments, not snoozed, not pinned.
fn summary(tweak: impl FnOnce(&mut ThreadSummary)) -> ThreadSummary {
    let mut s = ThreadSummary {
        id: ThreadId::from_uuid(Uuid::from_u128(0x100)),
        account: acct_account_a(),
        subject: "Lunch on Friday".to_owned(),
        snippet: "Sounds good, see you at the cafe".to_owned(),
        from: Some(addr(Some("Ada Lovelace"), "ada@example.com")),
        participants: vec![
            addr(Some("Ada Lovelace"), "ada@example.com"),
            addr(Some("Bob Stone"), "bob@example.org"),
        ],
        last_date: ts("2024-01-10T12:00:00Z"),
        message_count: 2,
        mailboxes: MailboxSet::only(MailboxRole::Inbox).with(MailboxRole::Sent),
        labels: vec![LABEL_WORK],
        ..mail_domain::testing::summary()
    };
    tweak(&mut s);
    s
}

#[derive(Debug)]
struct Case {
    name: &'static str,
    filter: Filter,
    summary: ThreadSummary,
    body: Option<&'static str>,
    now: Timestamp,
    want: bool,
}

impl Case {
    /// A case against the base summary, with no body text, at the fixed `now`.
    fn new(name: &'static str, filter: Filter, want: bool) -> Self {
        Case {
            name,
            filter,
            summary: summary(|_| {}),
            body: None,
            now: now(),
            want,
        }
    }

    fn on(mut self, tweak: impl FnOnce(&mut ThreadSummary)) -> Self {
        tweak(&mut self.summary);
        self
    }

    fn body(mut self, text: &'static str) -> Self {
        self.body = Some(text);
        self
    }

    fn at(mut self, now: Timestamp) -> Self {
        self.now = now;
        self
    }
}

fn contains(s: &str) -> TextMatch {
    TextMatch::Contains(s.to_owned())
}

fn exact(s: &str) -> TextMatch {
    TextMatch::Exact(s.to_owned())
}

fn not(f: Filter) -> Filter {
    Filter::Not(Box::new(f))
}

fn cases() -> Vec<Case> {
    vec![
        // ---------------------------------------------------------------- constants
        Case::new("All matches", Filter::All, true),
        // `All` has no non-matching thread by construction; its negation is the counterpart.
        Case::new("Not(All) matches nothing", not(Filter::All), false),
        Case::new("Nothing matches nothing", Filter::Nothing, false),
        Case::new("Not(Nothing) matches", not(Filter::Nothing), true),
        // ---------------------------------------------------------------- connectives
        Case::new(
            "And of two truths",
            Filter::And(vec![Filter::All, Filter::All]),
            true,
        ),
        Case::new(
            "And with one falsehood",
            Filter::And(vec![Filter::All, Filter::Nothing]),
            false,
        ),
        // Identity of `all`: an empty conjunction is true.
        Case::new("empty And is true", Filter::And(vec![]), true),
        Case::new(
            "Or with one truth",
            Filter::Or(vec![Filter::Nothing, Filter::All]),
            true,
        ),
        Case::new(
            "Or of two falsehoods",
            Filter::Or(vec![Filter::Nothing, Filter::Nothing]),
            false,
        ),
        // Identity of `any`: an empty disjunction is false.
        Case::new("empty Or is false", Filter::Or(vec![]), false),
        Case::new(
            "Not inverts a non-match",
            not(Filter::Account(acct_account_b())),
            true,
        ),
        Case::new("Not(Not(All)) is All", not(not(Filter::All)), true),
        Case::new(
            "Not(Not(Nothing)) is Nothing",
            not(not(Filter::Nothing)),
            false,
        ),
        Case::new(
            "Not(Not(Not(All))) is false",
            not(not(not(Filter::All))),
            false,
        ),
        Case::new(
            "nested Not under And",
            Filter::And(vec![not(Filter::Nothing), not(not(Filter::All))]),
            true,
        ),
        // ---------------------------------------------------------------- account
        Case::new("Account matches", Filter::Account(acct_account_a()), true),
        Case::new(
            "Account of another account",
            Filter::Account(acct_account_b()),
            false,
        ),
        // ---------------------------------------------------------------- mailbox
        Case::new(
            "InMailbox hits a role in the union",
            Filter::InMailbox(MailboxRole::Inbox),
            true,
        ),
        Case::new(
            "InMailbox hits the second role in the union",
            Filter::InMailbox(MailboxRole::Sent),
            true,
        ),
        Case::new(
            "InMailbox misses a role not in the union",
            Filter::InMailbox(MailboxRole::Spam),
            false,
        ),
        Case::new(
            "InMailbox on an empty set",
            Filter::InMailbox(MailboxRole::Inbox),
            false,
        )
        .on(|s| s.mailboxes = MailboxSet::empty()),
        // ---------------------------------------------------------------- flags
        Case::new(
            "Read(Unread) on an unread thread",
            Filter::Read(ReadState::Unread),
            true,
        ),
        Case::new(
            "Read(Read) on an unread thread",
            Filter::Read(ReadState::Read),
            false,
        ),
        Case::new(
            "Read(Read) on a read thread",
            Filter::Read(ReadState::Read),
            true,
        )
        .on(|s| s.read = ReadState::Read),
        Case::new(
            "Starred(Unstarred) on an unstarred thread",
            Filter::Starred(Star::Unstarred),
            true,
        ),
        Case::new(
            "Starred(Starred) on an unstarred thread",
            Filter::Starred(Star::Starred),
            false,
        ),
        Case::new(
            "Starred(Starred) on a starred thread",
            Filter::Starred(Star::Starred),
            true,
        )
        .on(|s| s.star = Star::Starred),
        // ---------------------------------------------------------------- labels
        Case::new("HasLabel present", Filter::HasLabel(LABEL_WORK), true),
        Case::new("HasLabel absent", Filter::HasLabel(LABEL_HOME), false),
        Case::new(
            "HasLabel on an unlabelled thread",
            Filter::HasLabel(LABEL_WORK),
            false,
        )
        .on(|s| s.labels.clear()),
        // ---------------------------------------------------------------- from
        Case::new(
            "From contains part of the email",
            Filter::From(contains("ada@")),
            true,
        ),
        Case::new(
            "From contains part of the display name",
            Filter::From(contains("lovelace")),
            true,
        ),
        Case::new(
            "From exact on the whole email",
            Filter::From(exact("ADA@example.com")),
            true,
        ),
        Case::new(
            "From exact on the whole display name",
            Filter::From(exact("ada lovelace")),
            true,
        ),
        Case::new(
            "From exact on a prefix of the email is not a match",
            Filter::From(exact("ada")),
            false,
        ),
        Case::new(
            "From misses a different sender",
            Filter::From(contains("bob@example.org")),
            false,
        ),
        Case::new(
            "From against a nameless sender",
            Filter::From(contains("lovelace")),
            false,
        )
        .on(|s| s.from = Some(addr(None, "ada@example.com"))),
        // ---------------------------------------------------------------- to
        // `To` is unsatisfiable from a summary alone; see `to_fits` in filter.rs. Both of
        // these would match if `To` consulted participants or fell back to "always true".
        Case::new(
            "To never matches, even a real participant",
            Filter::To(exact("bob@example.org")),
            false,
        ),
        Case::new(
            "To never matches, even the empty substring",
            Filter::To(contains("")),
            false,
        ),
        Case::new(
            "Not(To) is therefore always true",
            not(Filter::To(contains(""))),
            true,
        ),
        // ---------------------------------------------------------------- subject
        Case::new(
            "Subject contains, case-insensitively",
            Filter::Subject(contains("LUNCH")),
            true,
        ),
        Case::new(
            "Subject exact, case-insensitively",
            Filter::Subject(exact("lunch on friday")),
            true,
        ),
        Case::new(
            "Subject exact on a substring is not a match",
            Filter::Subject(exact("Lunch")),
            false,
        ),
        Case::new("Subject misses", Filter::Subject(contains("dinner")), false),
        // ---------------------------------------------------------------- text: scope
        Case::new(
            "Text hits the subject",
            Filter::Text(contains("friday")),
            true,
        ),
        Case::new(
            "Text hits the sender's name",
            Filter::Text(contains("Lovelace")),
            true,
        ),
        Case::new(
            "Text hits the sender's email",
            Filter::Text(contains("example.com")),
            true,
        ),
        Case::new(
            "Text hits the snippet",
            Filter::Text(contains("cafe")),
            true,
        ),
        // `Text` searches every participant; `From` is the newest sender only. Adjacent, so
        // the difference in scope between the two clauses stays pinned.
        Case::new(
            "Text consults participants, not just the newest sender",
            Filter::Text(contains("bob")),
            true,
        ),
        Case::new(
            "From consults only the newest sender",
            Filter::From(contains("bob")),
            false,
        ),
        // The same needle, present only in the body: absent with `None`, found with `Some`.
        Case::new(
            "Text with body_text None does not see the body",
            Filter::Text(contains("quarterly")),
            false,
        ),
        Case::new(
            "Text with body_text Some sees the body",
            Filter::Text(contains("quarterly")),
            true,
        )
        .body("The quarterly report is attached."),
        Case::new(
            "Text misses everywhere, body absent",
            Filter::Text(contains("zeppelin")),
            false,
        ),
        Case::new(
            "Text misses everywhere, body present",
            Filter::Text(contains("zeppelin")),
            false,
        )
        .body("The quarterly report is attached."),
        // ---------------------------------------------------------------- text: whole words
        // The case this semantics exists for: a partial word is not a full-text hit, because
        // an FTS5 index cannot answer one.
        Case::new(
            "Text Contains does NOT match a partial word",
            Filter::Text(contains("xamp")),
            false,
        ),
        Case::new(
            "Text Contains matches the whole word",
            Filter::Text(contains("example")),
            true,
        ),
        // ... while the LIKE-backed clauses still do match a partial word. Adjacent, on
        // purpose: this is the asymmetry a reader will otherwise call a bug.
        Case::new(
            "From Contains still matches a partial word",
            Filter::From(contains("xamp")),
            true,
        ),
        Case::new(
            "Subject Contains still matches across a word boundary",
            Filter::Subject(contains("unch on fri")),
            true,
        ),
        Case::new(
            "Text Contains does not match across a word boundary",
            Filter::Text(contains("unch on fri")),
            false,
        ),
        Case::new(
            "Text Contains does not match a word prefix",
            Filter::Text(contains("frida")),
            false,
        ),
        Case::new(
            "Text Contains does not match a word with a suffix added",
            Filter::Text(contains("fridays")),
            false,
        ),
        Case::new(
            "Text folds case like every other clause",
            Filter::Text(contains("LUNCH")),
            true,
        ),
        Case::new(
            "Text splits on punctuation, so a bare word in an address matches",
            Filter::Text(contains("ada")),
            true,
        ),
        // ---------------------------------------------------------------- text: multi-token
        // Multi-token `Contains` is CO-OCCURRENCE: order, adjacency and field are all free.
        Case::new(
            "Text Contains matches two words out of order",
            Filter::Text(contains("friday lunch")),
            true,
        ),
        Case::new(
            "Text Contains matches two words from different fields",
            Filter::Text(contains("lovelace friday")),
            true,
        ),
        Case::new(
            "Text Contains needs every word, not any",
            Filter::Text(contains("lunch dinner")),
            false,
        ),
        Case::new(
            "Text Contains tokenizes the needle on punctuation too",
            Filter::Text(contains("ada@example.com")),
            true,
        ),
        // Multi-token `Exact` is a PHRASE: adjacent, in order, within one field.
        Case::new(
            "Text Exact matches an adjacent in-order phrase",
            Filter::Text(exact("lunch on friday")),
            true,
        ),
        Case::new(
            "Text Exact matches a phrase inside a longer field",
            Filter::Text(exact("on friday")),
            true,
        ),
        Case::new(
            "Text Exact rejects the same words out of order",
            Filter::Text(exact("friday on lunch")),
            false,
        ),
        Case::new(
            "Text Exact rejects non-adjacent words",
            Filter::Text(exact("lunch friday")),
            false,
        ),
        Case::new(
            "Text Exact does not span two fields",
            Filter::Text(exact("friday sounds")),
            false,
        ),
        Case::new(
            "Text Exact of one word is a whole-word match, not whole-value",
            Filter::Text(exact("lunch")),
            true,
        ),
        Case::new(
            "Text Exact of one word still needs the whole word",
            Filter::Text(exact("lunc")),
            false,
        ),
        Case::new(
            "Text Exact matches a phrase in a display name",
            Filter::Text(exact("ada lovelace")),
            true,
        ),
        // `Exact` implies `Contains` for the same needle.
        Case::new(
            "Text Exact implies Text Contains",
            Filter::And(vec![
                Filter::Text(exact("lunch on friday")),
                Filter::Text(contains("lunch on friday")),
            ]),
            true,
        ),
        // ---------------------------------------------------------------- text: no tokens
        // A needle with no tokens matches nothing, for both — FTS5 has no empty MATCH. This is
        // the one place `Contains("")` is not vacuously true, so both readings sit adjacent.
        Case::new(
            "Text Contains with an empty needle matches nothing",
            Filter::Text(contains("")),
            false,
        ),
        Case::new(
            "Subject Contains with an empty needle still matches everything",
            Filter::Subject(contains("")),
            true,
        ),
        Case::new(
            "Text Exact with an empty needle matches nothing",
            Filter::Text(exact("")),
            false,
        ),
        Case::new(
            "Text with a punctuation-only needle matches nothing",
            Filter::Text(contains("!!! --- ???")),
            false,
        ),
        Case::new(
            "Not(Text(empty)) is therefore true",
            not(Filter::Text(contains(""))),
            true,
        ),
        // ---------------------------------------------------------------- date
        Case::new(
            "Date inside the range",
            Filter::Date(DateRange {
                from: Some(ts("2024-01-01T00:00:00Z")),
                to: Some(ts("2024-02-01T00:00:00Z")),
            }),
            true,
        ),
        // Half-open `[from, to)`: the lower bound is included.
        Case::new(
            "Date exactly at `from` is included",
            Filter::Date(DateRange {
                from: Some(ts("2024-01-10T12:00:00Z")),
                to: Some(ts("2024-02-01T00:00:00Z")),
            }),
            true,
        ),
        // ... and the upper bound is excluded.
        Case::new(
            "Date exactly at `to` is excluded",
            Filter::Date(DateRange {
                from: Some(ts("2024-01-01T00:00:00Z")),
                to: Some(ts("2024-01-10T12:00:00Z")),
            }),
            false,
        ),
        Case::new(
            "Date one second before `to` is included",
            Filter::Date(DateRange {
                from: None,
                to: Some(ts("2024-01-10T12:00:01Z")),
            }),
            true,
        ),
        Case::new(
            "Date one second after `from` is excluded",
            Filter::Date(DateRange {
                from: Some(ts("2024-01-10T12:00:01Z")),
                to: None,
            }),
            false,
        ),
        Case::new(
            "Date with an open upper bound",
            Filter::Date(DateRange {
                from: Some(ts("2024-01-01T00:00:00Z")),
                to: None,
            }),
            true,
        ),
        Case::new(
            "Date with an open lower bound",
            Filter::Date(DateRange {
                from: None,
                to: Some(ts("2024-02-01T00:00:00Z")),
            }),
            true,
        ),
        Case::new(
            "Date fully open matches everything",
            Filter::Date(DateRange::default()),
            true,
        ),
        Case::new(
            "Date entirely before the thread",
            Filter::Date(DateRange {
                from: Some(ts("2023-01-01T00:00:00Z")),
                to: Some(ts("2023-02-01T00:00:00Z")),
            }),
            false,
        ),
        Case::new(
            "Date is measured against last_date, not now",
            Filter::Date(DateRange {
                from: Some(ts("2024-01-14T00:00:00Z")),
                to: None,
            }),
            false,
        ),
        // ---------------------------------------------------------------- attachments
        Case::new(
            "HasAttachment with attachments",
            Filter::HasAttachment,
            true,
        )
        .on(|s| s.attachments = Attachments::Present { count: 2 }),
        Case::new(
            "HasAttachment with a single attachment",
            Filter::HasAttachment,
            true,
        )
        .on(|s| s.attachments = Attachments::Present { count: 1 }),
        Case::new("HasAttachment with none", Filter::HasAttachment, false),
        // ---------------------------------------------------------------- snooze
        Case::new("Snoozed into the future", Filter::Snoozed, true)
            .on(|s| s.snooze = Snooze::Until(ts("2024-02-01T00:00:00Z"))),
        Case::new(
            "Snoozed into the past is still snoozed",
            Filter::Snoozed,
            true,
        )
        .on(|s| s.snooze = Snooze::Until(ts("2024-01-01T00:00:00Z"))),
        Case::new("Snoozed when inactive", Filter::Snoozed, false),
        Case::new(
            "SnoozeDue when the instant has passed",
            Filter::SnoozeDue,
            true,
        )
        .on(|s| s.snooze = Snooze::Until(ts("2024-01-14T23:59:59Z"))),
        // Boundary: `t <= now` is due. Exactly at `now` counts.
        Case::new("SnoozeDue exactly at now", Filter::SnoozeDue, true)
            .on(|s| s.snooze = Snooze::Until(now())),
        Case::new("SnoozeDue one second after now", Filter::SnoozeDue, false)
            .on(|s| s.snooze = Snooze::Until(ts("2024-01-15T00:00:01Z"))),
        Case::new("SnoozeDue when inactive", Filter::SnoozeDue, false),
        // `SnoozeDue` implies `Snoozed`: the same thread satisfies both.
        Case::new(
            "SnoozeDue implies Snoozed",
            Filter::And(vec![Filter::SnoozeDue, Filter::Snoozed]),
            true,
        )
        .on(|s| s.snooze = Snooze::Until(now())),
        Case::new(
            "due-ness moves with now, not with the thread",
            Filter::SnoozeDue,
            true,
        )
        .on(|s| s.snooze = Snooze::Until(ts("2024-01-15T00:00:01Z")))
        .at(ts("2024-03-01T00:00:00Z")),
        // ---------------------------------------------------------------- pin
        Case::new("Pinned with a rank", Filter::Pinned, true).on(|s| s.pin = Pin::Rank(1_000)),
        Case::new("Pinned with rank zero", Filter::Pinned, true).on(|s| s.pin = Pin::Rank(0)),
        Case::new("Pinned when unpinned", Filter::Pinned, false),
        Case::new("Muted when muted", Filter::Muted, true).on(|s| s.mute = Mute::Muted),
        Case::new("Muted when not", Filter::Muted, false),
        Case::new(
            "Flag of the colour it is starred in",
            Filter::Flag(Hue::Blue),
            true,
        )
        .on(|s| {
            s.star = Star::Starred;
            s.flag = Hue::Blue;
        }),
        Case::new("Flag of another colour", Filter::Flag(Hue::Red), false).on(|s| {
            s.star = Star::Starred;
            s.flag = Hue::Blue;
        }),
        Case::new("Flag with nothing starred", Filter::Flag(Hue::Red), false),
        // ---------------------------------------------------------------- case folding
        // ASCII-only folding, asserted rather than assumed. See `text_fits` in filter.rs.
        Case::new(
            "an accented needle folds only its ASCII half: É does not reach é",
            Filter::Subject(contains("ÉCOLE DE PARIS")),
            false,
        )
        .on(|s| s.subject = "école de paris".to_owned()),
        Case::new(
            "the ASCII part of a non-ASCII subject still folds",
            Filter::Subject(contains("COLE DE PARIS")),
            true,
        )
        .on(|s| s.subject = "École de Paris".to_owned()),
        Case::new(
            "non-ASCII characters match themselves",
            Filter::Subject(contains("École")),
            true,
        )
        .on(|s| s.subject = "École de Paris".to_owned()),
        Case::new(
            "non-ASCII case is NOT folded: É does not match é",
            Filter::Subject(exact("École")),
            false,
        )
        .on(|s| s.subject = "école".to_owned()),
        Case::new(
            "non-ASCII exact matches when the case already agrees",
            Filter::Subject(exact("école")),
            true,
        )
        .on(|s| s.subject = "école".to_owned()),
        Case::new(
            "ß is not folded to ss",
            Filter::Subject(contains("STRASSE")),
            false,
        )
        .on(|s| s.subject = "Straße".to_owned()),
        Case::new(
            "Turkish dotless i is not folded to ASCII i",
            Filter::Subject(exact("ISTANBUL")),
            false,
        )
        .on(|s| s.subject = "İstanbul".to_owned()),
        Case::new(
            "an empty Exact matches only an empty field",
            Filter::Subject(exact("")),
            false,
        ),
        Case::new(
            "an empty Exact matches an empty subject",
            Filter::Subject(exact("")),
            true,
        )
        .on(|s| s.subject.clear()),
        // ------------------------------------------------- folding: Text vs the rest
        // The intended asymmetry, pinned in adjacent pairs: `Text` folds diacritics because
        // FTS5's `remove_diacritics 2` does; `Subject`/`From`/`To` do not, because SQL `LIKE`
        // does not. Neither is a bug; both are load-bearing for the parity proptest.
        Case::new(
            "Text folds diacritics: resume finds Résumé",
            Filter::Text(contains("resume")),
            true,
        )
        .on(|s| s.subject = "Résumé for Ada".to_owned()),
        Case::new(
            "Subject does NOT fold diacritics: resume misses Résumé",
            Filter::Subject(contains("resume")),
            false,
        )
        .on(|s| s.subject = "Résumé for Ada".to_owned()),
        Case::new(
            "Subject matches Résumé written out in full",
            Filter::Subject(contains("Résumé")),
            true,
        )
        .on(|s| s.subject = "Résumé for Ada".to_owned()),
        Case::new(
            "Text folds the needle as well as the field",
            Filter::Text(contains("RÉSUMÉ")),
            true,
        )
        .on(|s| s.subject = "resume for ada".to_owned()),
        Case::new(
            "Text phrases fold too",
            Filter::Text(exact("resume for ada")),
            true,
        )
        .on(|s| s.subject = "Résumé for Ada".to_owned()),
        // Decomposed input: `e` + U+0301 is one token, not two.
        Case::new(
            "Text folds decomposed accents",
            Filter::Text(contains("resume")),
            true,
        )
        .on(|s| s.subject = "Re\u{301}sume\u{301} for Ada".to_owned()),
        Case::new(
            "Subject sees the combining mark and misses",
            Filter::Subject(contains("resume")),
            false,
        )
        .on(|s| s.subject = "Re\u{301}sume\u{301} for Ada".to_owned()),
        // A letter with no ASCII base is not "an accented s": neither clause folds ß, and
        // SQLite does not either. The documented limit, asserted.
        Case::new(
            "Text does not fold ß to ss either",
            Filter::Text(contains("strasse")),
            false,
        )
        .on(|s| s.subject = "Straße 7".to_owned()),
        Case::new(
            "Text matches ß written as itself",
            Filter::Text(contains("straße")),
            true,
        )
        .on(|s| s.subject = "Straße 7".to_owned()),
        // Non-Latin scripts tokenize and case-fold; they are simply not transliterated.
        Case::new(
            "Text tokenizes a non-Latin subject",
            Filter::Text(contains("Москва")),
            true,
        )
        .on(|s| s.subject = "письмо из москвы: москва".to_owned()),
        Case::new(
            "Text still needs the whole non-Latin word",
            Filter::Text(contains("моск")),
            false,
        )
        .on(|s| s.subject = "письмо из москвы: москва".to_owned()),
    ]
}

/// `is:list` and its negation over each thread's messages: unknown is neither, at any depth.
#[test]
fn a_mailing_list_clause_and_its_negation_leave_the_unknown_out() {
    use mail_domain::Via::{Direct, List, Unknown};
    let not = |f: Filter| Filter::Not(Box::new(f));
    let s = summary(|_| {});
    // (the messages, is:list, -is:list)
    let cases: [(&[mail_domain::Via], bool, bool); 6] = [
        (&[List], true, false),
        (&[Direct, Direct], false, true),
        (&[Direct, List], true, false),
        (&[Unknown], false, false),
        (&[Direct, Unknown], false, false),
        (&[], false, false),
    ];
    for (via, yes, no) in cases {
        let ctx = MatchCtx {
            summary: &s,
            corpus: None,
            folders: &[],
            sizes: &[],
            via,
            cc: &[],
            vips: &[],
            attachments: &[],
            now: now(),
        };
        let listed = Filter::MailingList;
        assert_eq!(listed.fit(&ctx), yes, "{via:?}");
        assert_eq!(not(listed.clone()).fit(&ctx), no, "{via:?}");
        assert_eq!(not(not(listed.clone())).fit(&ctx), yes, "{via:?}");
        let either = Filter::Or(vec![listed.clone(), Filter::Nothing]);
        assert_eq!(not(either).fit(&ctx), no, "{via:?}");
        let both = Filter::And(vec![listed, Filter::All]);
        assert_eq!(not(both).fit(&ctx), no, "{via:?}");
    }
}

#[test]
fn fit_decides_every_case() {
    for case in cases() {
        let ctx = MatchCtx {
            summary: &case.summary,
            corpus: case.body,
            folders: &[],
            sizes: &[],
            via: &[],
            cc: &[],
            vips: &[],
            attachments: &[],
            now: case.now,
        };
        assert_eq!(
            case.filter.fit(&ctx),
            case.want,
            "case {:?}: expected fit == {}, filter = {:?}",
            case.name,
            case.want,
            case.filter,
        );
    }
}

/// `Filter::To` matches a thread's `recipients`: To and Cc only, never Bcc.
#[test]
fn to_matches_thread_recipients() {
    let s = summary(|s| {
        s.recipients = vec![
            Address {
                name: Some("Ada Lovelace".into()),
                email: "ada@example.test".parse().unwrap(),
            },
            Address {
                name: None,
                email: "team@example.test".parse().unwrap(),
            },
        ];
    });
    fn ctx(sum: &ThreadSummary) -> MatchCtx<'_> {
        MatchCtx {
            summary: sum,
            corpus: None,
            folders: &[],
            sizes: &[],
            via: &[],
            cc: &[],
            vips: &[],
            attachments: &[],
            now: now(),
        }
    }

    assert!(Filter::To(TextMatch::Contains("team@".into())).fit(&ctx(&s)));
    assert!(
        Filter::To(TextMatch::Contains("lovelace".into())).fit(&ctx(&s)),
        "a display name is addressable too"
    );
    assert!(!Filter::To(TextMatch::Contains("nobody@".into())).fit(&ctx(&s)));
    assert!(Filter::To(TextMatch::Exact("ada@example.test".into())).fit(&ctx(&s)));
    // Substring, not word-match: To goes through SQL LIKE, unlike Filter::Text.
    assert!(Filter::To(TextMatch::Contains("eam@exa".into())).fit(&ctx(&s)));

    let empty = summary(|s| s.recipients = Vec::new());
    assert!(!Filter::To(TextMatch::Contains("ada".into())).fit(&ctx(&empty)));
}

/// Free text finds a thread by who it was addressed to, not only by who wrote in it.
#[test]
fn text_matches_thread_recipients() {
    let s = summary(|s| {
        s.recipients = vec![Address {
            name: Some("Grace Hopper".into()),
            email: "grace@navy.test".parse().unwrap(),
        }];
    });
    let ctx = MatchCtx {
        summary: &s,
        corpus: None,
        folders: &[],
        sizes: &[],
        via: &[],
        cc: &[],
        vips: &[],
        attachments: &[],
        now: now(),
    };
    assert!(Filter::Text(TextMatch::Contains("hopper".into())).fit(&ctx));
    assert!(Filter::Text(TextMatch::Contains("navy".into())).fit(&ctx));
    assert!(!Filter::Text(TextMatch::Contains("babbage".into())).fit(&ctx));
}

/// [`Filter::InFolder`] asks where the thread's messages are on the server and whether they are
/// still filed as held there, which a summary does not carry: it is answered from
/// `MatchCtx::folders`, built here for each case's messages as a store builds it.
#[test]
fn in_folder_matches_a_message_held_there_and_filed_as_held() {
    use mail_domain::{FolderRoles, MailboxRef, Placed};
    let at = |account: AccountId, path: &str| MailboxRef {
        account,
        path: path.to_owned(),
    };
    let roles = FolderRoles(vec![("Trash".to_owned(), MailboxRole::Trash)]);
    let projects = at(acct_account_a(), "Projects/2026");
    let inbox = at(acct_account_a(), "INBOX");
    // One message: its role here, its addresses, and the folders queued moves take it into.
    struct M(MailboxRole, Vec<MailboxRef>, Vec<&'static str>);
    use MailboxRole::{Archive, Inbox, Spam, Trash};
    let cases: Vec<(&str, Vec<M>, Filter, bool)> = vec![
        (
            "a message there",
            vec![M(Archive, vec![projects.clone()], vec![])],
            Filter::InFolder(projects.clone()),
            true,
        ),
        (
            "no address anywhere: composed here, or never synced",
            vec![M(Archive, vec![], vec![])],
            Filter::InFolder(projects.clone()),
            false,
        ),
        (
            "another folder",
            vec![M(Inbox, vec![inbox.clone()], vec![])],
            Filter::InFolder(projects.clone()),
            false,
        ),
        (
            "the same path on another account is another mailbox",
            vec![M(
                Archive,
                vec![at(acct_account_b(), "Projects/2026")],
                vec![],
            )],
            Filter::InFolder(projects.clone()),
            false,
        ),
        (
            "a path is spelled exactly: a parent is not its children",
            vec![M(Archive, vec![projects.clone()], vec![])],
            Filter::InFolder(at(acct_account_a(), "Projects")),
            false,
        ),
        (
            "a path is spelled exactly: case is the server's",
            vec![M(Archive, vec![projects.clone()], vec![])],
            Filter::InFolder(at(acct_account_a(), "projects/2026")),
            false,
        ),
        (
            "non-ASCII paths are compared decoded",
            vec![M(
                Archive,
                vec![at(acct_account_a(), "收件匣/報告")],
                vec![],
            )],
            Filter::InFolder(at(acct_account_a(), "收件匣/報告")),
            true,
        ),
        (
            "a copy in the inbox and a folder, filed in the inbox, is listed in the folder too",
            vec![M(Inbox, vec![inbox.clone(), projects.clone()], vec![])],
            Filter::InFolder(projects.clone()),
            true,
        ),
        (
            "archived from the inbox: gone from INBOX, still in the folder",
            vec![M(Archive, vec![inbox.clone(), projects.clone()], vec![])],
            Filter::InFolder(projects.clone()),
            true,
        ),
        (
            "archived from the inbox, with no other copy: its INBOX address stays, the listing does not",
            vec![M(Archive, vec![inbox.clone()], vec![])],
            Filter::InFolder(inbox.clone()),
            false,
        ),
        (
            "trashed: out of every folder it was in",
            vec![M(Trash, vec![inbox.clone(), projects.clone()], vec![])],
            Filter::InFolder(projects.clone()),
            false,
        ),
        (
            "marked spam from a folder view",
            vec![M(Spam, vec![projects.clone()], vec![])],
            Filter::InFolder(projects.clone()),
            false,
        ),
        (
            "moved to another folder, and the move not yet confirmed",
            vec![M(Archive, vec![projects.clone()], vec!["Elsewhere"])],
            Filter::InFolder(projects.clone()),
            false,
        ),
        (
            "moved into the folder, and the move not yet confirmed",
            vec![M(Archive, vec![inbox.clone()], vec!["Projects/2026"])],
            Filter::InFolder(projects.clone()),
            true,
        ),
        (
            "moved into the folder and trashed since",
            vec![M(Trash, vec![inbox.clone()], vec!["Projects/2026"])],
            Filter::InFolder(projects.clone()),
            false,
        ),
        (
            "moved into the folder it is already in: not leaving it",
            vec![M(Archive, vec![projects.clone()], vec!["Projects/2026"])],
            Filter::InFolder(projects.clone()),
            true,
        ),
        (
            "a role folder's own role: held in Trash and filed as Trash",
            vec![M(Trash, vec![at(acct_account_a(), "Trash")], vec![])],
            Filter::InFolder(at(acct_account_a(), "Trash")),
            true,
        ),
        (
            "one message of the thread still there is enough",
            vec![
                M(Trash, vec![projects.clone()], vec![]),
                M(Archive, vec![projects.clone()], vec![]),
            ],
            Filter::InFolder(projects.clone()),
            true,
        ),
        (
            "and it composes like any other clause",
            vec![M(Archive, vec![projects.clone()], vec![])],
            Filter::And(vec![
                Filter::InFolder(projects.clone()),
                not(Filter::InMailbox(MailboxRole::Inbox)),
            ]),
            false,
        ),
    ];
    let s = summary(|_| {});
    for (name, messages, filter, want) in cases {
        let folders: Vec<Placed> = messages
            .into_iter()
            .flat_map(|M(role, addresses, moving)| {
                let moving: Vec<MailboxRef> = moving
                    .into_iter()
                    .map(|path| at(acct_account_a(), path))
                    .collect();
                Placed::of_message(role, addresses, &roles, &moving)
            })
            .collect();
        let ctx = MatchCtx {
            summary: &s,
            corpus: None,
            folders: &folders,
            sizes: &[],
            via: &[],
            cc: &[],
            vips: &[],
            attachments: &[],
            now: now(),
        };
        assert_eq!(filter.fit(&ctx), want, "{name}: {filter:?}");
    }
}

/// A copy still queued into a folder lists the message there, as an address would: filed as the
/// addresses it has, and not while a move of it elsewhere is queued too.
#[test]
fn a_queued_copy_lists_the_message_in_its_folder() {
    use mail_domain::{FolderRoles, MailboxRef, Placed};
    let at = |path: &str| MailboxRef {
        account: acct_account_a(),
        path: path.to_owned(),
    };
    let roles = FolderRoles::default();
    let inbox = at("INBOX");
    let projects = at("Projects");
    // (case, role, addresses, moves queued, listed in Projects once copied there)
    type Case<'a> = (&'a str, MailboxRole, Vec<MailboxRef>, Vec<MailboxRef>, bool);
    let cases: Vec<Case> = vec![
        (
            "in the inbox, copied",
            MailboxRole::Inbox,
            vec![inbox.clone()],
            vec![],
            true,
        ),
        (
            "and a move elsewhere queued after it",
            MailboxRole::Inbox,
            vec![inbox.clone()],
            vec![at("Elsewhere")],
            false,
        ),
        // Trashed here: filed as none of its addresses, so in none of its folders.
        (
            "in Trash here",
            MailboxRole::Trash,
            vec![inbox.clone()],
            vec![],
            false,
        ),
    ];
    let s = summary(|_| {});
    for (case, role, addresses, moving, want) in cases {
        let none = Placed::of_message(role, addresses.clone(), &roles, &moving);
        let copied =
            Placed::of_message_copied(role, addresses, &roles, &moving, vec![projects.clone()]);
        let fits = |folders: &[Placed]| {
            Filter::InFolder(projects.clone()).fit(&MatchCtx {
                summary: &s,
                corpus: None,
                folders,
                sizes: &[],
                via: &[],
                cc: &[],
                vips: &[],
                attachments: &[],
                now: now(),
            })
        };
        assert!(!fits(&none), "{case}: listed with no copy queued");
        assert_eq!(fits(&copied), want, "{case}");
    }
}

/// Saved views are stored as JSON. A new clause is a new tag, and every old one reads as before.
#[test]
fn in_folder_is_an_additive_clause_in_a_saved_view() {
    use mail_domain::MailboxRef;
    let filter = Filter::InFolder(MailboxRef {
        account: acct_account_a(),
        path: "Projects/2026".to_owned(),
    });
    let json = serde_json::to_string(&filter).unwrap();
    assert!(json.starts_with(r#"{"kind":"in_folder","v":{"#), "{json}");
    assert_eq!(serde_json::from_str::<Filter>(&json).unwrap(), filter);
    let old = r#"{"kind":"in_mailbox","v":"inbox"}"#;
    assert_eq!(
        serde_json::from_str::<Filter>(old).unwrap(),
        Filter::InMailbox(MailboxRole::Inbox)
    );
}

/// `FromAddress` is the address alone, whatever name it is written under, and any sender of the
/// thread: the one who wrote last, or one who wrote earlier.
#[test]
fn from_address_is_an_address_of_any_sender_and_never_a_name() {
    let fits = |filter: &Filter, s: &ThreadSummary| {
        filter.fit(&MatchCtx {
            summary: s,
            corpus: None,
            folders: &[],
            sizes: &[],
            via: &[],
            cc: &[],
            vips: &[],
            attachments: &[],
            now: now(),
        })
    };
    let ada = Filter::FromAddress("ADA@example.com".parse().unwrap());
    let base = summary(|_| {});
    assert!(fits(&ada, &base), "the newest sender, in any case");
    // Bob answered last; Ada wrote earlier and is still a sender of the thread.
    let answered = summary(|s| s.from = Some(addr(Some("Bob Stone"), "bob@example.org")));
    assert!(fits(&ada, &answered), "an earlier sender");
    // Someone writes under the name of an address that is not theirs.
    let spoofed = summary(|s| {
        s.from = Some(addr(Some("ada@example.com"), "mallory@example.test"));
        s.participants = s.from.iter().cloned().collect();
    });
    assert!(!fits(&ada, &spoofed), "a display name is not an address");
    assert!(
        fits(&Filter::From(exact("ada@example.com")), &spoofed),
        "`from:` still reads the name, which is the difference"
    );
    assert!(!fits(
        &Filter::FromAddress("ada@example".parse().unwrap()),
        &base
    ));
}

/// `Vip` asks the list handed in when it is asked: the same filter, a different list, a different
/// answer, and by any sender of the thread.
#[test]
fn vip_follows_the_list_it_is_asked_with() {
    let fits = |s: &ThreadSummary, vips: &[mail_domain::EmailAddress]| {
        Filter::Vip.fit(&MatchCtx {
            summary: s,
            corpus: None,
            folders: &[],
            sizes: &[],
            via: &[],
            cc: &[],
            vips,
            attachments: &[],
            now: now(),
        })
    };
    let base = summary(|_| {});
    let ada = ["ada@example.com".parse().unwrap()];
    let bob = ["bob@example.org".parse().unwrap()];
    assert!(fits(&base, &ada), "the newest sender is a VIP");
    assert!(fits(&base, &bob), "a sender who is not the newest");
    assert!(!fits(&base, &["carol@example.test".parse().unwrap()]));
    assert!(!fits(&base, &[]), "nobody is a VIP");
}

/// `Cc` reads the Cc line only; `To` reads everyone addressed, copied or not.
#[test]
fn cc_matches_the_copied_addresses_and_not_the_recipients() {
    let s = summary(|s| {
        s.recipients = vec![
            addr(None, "bob@example.org"),
            addr(None, "carol@example.org"),
        ]
    });
    let copied = [addr(Some("Carol"), "carol@example.org")];
    let fits = |filter: Filter, cc: &[Address]| {
        filter.fit(&MatchCtx {
            summary: &s,
            corpus: None,
            folders: &[],
            sizes: &[],
            via: &[],
            cc,
            vips: &[],
            attachments: &[],
            now: now(),
        })
    };
    assert!(fits(Filter::Cc(contains("carol")), &copied));
    assert!(
        fits(Filter::Cc(contains("CAROL")), &copied),
        "ASCII case folded"
    );
    assert!(fits(Filter::Cc(exact("carol@example.org")), &copied));
    assert!(
        !fits(Filter::Cc(contains("bob")), &copied),
        "bob was addressed, not copied"
    );
    assert!(fits(Filter::To(contains("bob")), &copied), "to: reads both");
    assert!(
        !fits(Filter::Cc(contains("carol")), &[]),
        "no Cc line, no match"
    );
}
