//! The one query language. The UI, saved views and search all build a [`Filter`]; nothing
//! else queries the store.

use crate::address::EmailAddress;
use crate::content::{Address, Attachment};
use crate::hue::Hue;
use crate::id::AccountId;
use crate::id::LabelId;
use crate::mailing_list::Via;
use crate::message::ThreadSummary;
use crate::remote::MailboxRef;
use crate::state::{Attachments, MailboxRole, Mute, Pin, ReadState, Snooze, Star};
use jiff::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

mod fold;
mod spell;
mod tokens;
pub use spell::Words;
pub use tokens::search_tokens;

/// How a text clause matches.
///
/// **What these mean depends on the clause holding them**, because the two clause families are
/// backed by different machinery: [`Filter::From`], [`Filter::To`] and [`Filter::Subject`]
/// compare one stored value (SQL `LIKE`), while [`Filter::Text`] queries a tokenized full-text
/// index (SQLite FTS5). A substring query cannot use that index, so `Filter::Text` reads these
/// as word and phrase queries instead. See [`Filter::Text`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum TextMatch {
    /// Substring of the value, ASCII-case-insensitive.
    ///
    /// In [`Filter::Text`]: every word of the needle occurs, as a whole word, somewhere in the
    /// thread's text.
    Contains(String),
    /// The whole value, ASCII-case-insensitive.
    ///
    /// In [`Filter::Text`]: the needle's words occur adjacently and in order within one field —
    /// a phrase query.
    Exact(String),
}

/// How [`Filter::FileName`] reads an attachment's name. ASCII-case-insensitive, as the other
/// clauses over one stored value are.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum FileNameMatch {
    /// The name holds this, anywhere in it.
    Contains(String),
    /// The name ends in a dot and this: `*.pdf`.
    Extension(String),
}

/// A half-open interval, `[from, to)`. Both ends optional.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DateRange {
    pub from: Option<Timestamp>,
    pub to: Option<Timestamp>,
}

/// A predicate over threads.
///
/// Full-text search is [`Filter::Text`] rather than a sibling field, so that
/// `Or(Text(..), From(..))` is expressible at all.
///
/// The leaf variants are *predicates*, not mirrors of the state enums: `Snoozed`, not
/// `Snooze(Snooze)`, because matching against an exact `Until(instant)` is never what anyone
/// wants; `HasAttachment`, not `Attachments(Present { count })`, which would have meant
/// "exactly N attachments".
///
/// Only absolute instants appear here. Relative dates ("last 7 days") are resolved by the UI
/// before the filter is built, so a saved view means the same thing when it is reloaded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "v", rename_all = "snake_case")]
pub enum Filter {
    /// Matches everything. A unified inbox is this, with no `Account` clause.
    All,
    /// Matches nothing. The identity for `Or`.
    Nothing,
    And(Vec<Filter>),
    Or(Vec<Filter>),
    Not(Box<Filter>),
    Account(AccountId),
    /// True when the thread has any message in `role`.
    InMailbox(MailboxRole),
    Read(ReadState),
    Starred(Star),
    HasLabel(LabelId),
    /// True when one of the thread's messages is held in this mailbox **and still filed there
    /// here**. All three of:
    ///
    /// - it has a server address in the mailbox: a `remote_map` row for the account and the
    ///   path exactly as the server spells it;
    /// - its role is what one of its addresses is filed as ([`crate::FolderRoles::filed_as`]),
    ///   so a copy held in two folders is listed in both, archiving it from the inbox leaves it
    ///   in the other folder as the server does, and trashing or marking it spam here takes it
    ///   out of every folder at once (see [`Filed`]);
    /// - no move of it into another folder ([`crate::Op::File`]) is still queued.
    ///
    /// A copy of it into the mailbox that is still queued ([`crate::Op::Copy`]) stands for an
    /// address there until the server answers, weighed by the other two the same way. So does a
    /// queued move into the mailbox, weighed by the role that folder files mail as.
    ///
    /// The address is server truth and is never changed optimistically — it is what the
    /// outbox addresses the message by. The other two are the local intent laid over it, the
    /// way [`Filter::InMailbox`] carries it: a message moved out of a folder view leaves the
    /// listing the moment it is moved, and comes back if the server refuses the move and its
    /// undo is applied. [`Placed`] is that per-message fact, as the store hands it in.
    ///
    /// On an account whose folders are labels (Gmail), [`Filter::HasLabel`] is how a folder
    /// is listed: only `INBOX` and `Sent` are fetched there, so no other path has addresses.
    InFolder(MailboxRef),
    From(TextMatch),
    /// Written by someone at exactly this address (the email alone, never a display name,
    /// compared ASCII-case-insensitively): the thread's newest sender or any of its
    /// [participants](ThreadSummary::participants), so a conversation stays found after
    /// someone else has answered last.
    ///
    /// Not [`Filter::From`], whose needle is also read against the display name: anyone can
    /// write `"ada@example.test" <someone@else.test>` and be found as that address.
    FromAddress(EmailAddress),
    /// True when one of the thread's senders is a VIP: the addresses the store holds in its
    /// VIP list **when the filter is asked**, handed in as [`MatchCtx::vips`]. A saved view or a
    /// rule that says `is:vip` therefore follows the list as it changes, and never keeps the
    /// people who were on it when it was saved. Answered like [`Filter::FromAddress`] for each
    /// of them.
    Vip,
    To(TextMatch),
    /// Copied on one of the thread's messages: a `Cc` address or name fits. Unlike
    /// [`Filter::To`], which reads the thread's merged recipients, this reads the `Cc` line
    /// alone, handed in as [`MatchCtx::cc`].
    Cc(TextMatch),
    Subject(TextMatch),
    /// Full text: subject, participants, snippet, and the plain-text body.
    ///
    /// **This clause matches words, not substrings**, unlike every other [`TextMatch`] clause
    /// here. It is answered by SQLite's FTS5 index, which stores tokens; `LIKE '%needle%'`
    /// cannot use that index, so making the pure function promise substrings would promise
    /// something the store cannot deliver at any acceptable cost. Concretely:
    ///
    /// - [`TextMatch::Contains`] is a **word co-occurrence** query. The needle is tokenized,
    ///   and every one of its tokens must appear as a whole word somewhere in the searched
    ///   text. `Contains("xamp")` does **not** match `example.com`; `Contains("example")`
    ///   does. Tokens need not be adjacent, in order, or even in the same field:
    ///   `Contains("ada lunch")` matches a thread Ada sent with `lunch` in the subject.
    /// - [`TextMatch::Exact`] is a **phrase** query: the needle's tokens, adjacent and in
    ///   order, inside a single field. It is not whole-value equality — against a tokenized
    ///   index of message bodies that would only ever be useful for a one-word subject, and it
    ///   is not expressible as an FTS5 query at all. Phrase is the strictest thing this index
    ///   can honestly answer, and it keeps `Exact` stronger than `Contains`.
    /// - A needle with **no tokens** (empty, or punctuation only) matches **nothing**, for
    ///   both. This is the one place where `Contains("")` is not vacuously true: an FTS5 query
    ///   with no terms cannot be expressed, so there is nothing for the SQL side to agree with.
    /// - Matching folds **case and diacritics** — `resume` matches `Résumé` — because that is
    ///   what `unicode61 remove_diacritics 2` does. The other clauses fold ASCII case only.
    ///   That asymmetry is deliberate; the reason is on `text_fits` in this module.
    Text(TextMatch),
    Date(DateRange),
    HasAttachment,
    /// One of the thread's messages came through a mailing list ([`crate::Via`]). Its negation
    /// is every message known not to have: a thread with a message of unknown origin, and none
    /// known to be a list's, matches neither.
    MailingList,
    /// One of the thread's messages carries a part whose name fits, inline parts included.
    FileName(FileNameMatch),
    /// Snoozed to some future instant.
    Snoozed,
    /// Snoozed, and the instant has passed — the thread is due back in the inbox.
    SnoozeDue,
    Pinned,
    /// Muted.
    Muted,
    /// Flagged in this colour: starred, its newest starred message's flag being of that hue.
    Flag(Hue),
    /// One of the thread's messages is larger than this many bytes ([`message_size`]).
    Larger(u64),
    /// One of the thread's messages is smaller than this many bytes ([`message_size`]).
    Smaller(u64),
    /// The thread's newest message came within this many days of now: [`Filter::Date`] counted
    /// back from whenever the filter is asked, so a saved view or a rule keeps meaning "the last
    /// week" rather than the week it was written in.
    NewerThan(u32),
    /// The thread's newest message is older than this many days: the other side of
    /// [`Filter::NewerThan`].
    OlderThan(u32),
    /// In one of Gmail's inbox categories.
    ///
    /// Only Gmail's server knows: a category is neither a label nor a flag on any message this
    /// client holds, so locally the clause matches nothing, and a server search is what answers
    /// it ([`crate::Category`]).
    Category(Category),
}

impl Filter {
    /// This filter with each relative date fixed against `now`, as a [`Filter::Date`]: what a
    /// server is asked, which has no clause that counts back from its own clock.
    pub fn at(&self, now: Timestamp) -> Filter {
        let each = |fs: &[Filter]| fs.iter().map(|f| f.at(now)).collect();
        match self {
            Filter::And(fs) => Filter::And(each(fs)),
            Filter::Or(fs) => Filter::Or(each(fs)),
            Filter::Not(f) => Filter::Not(Box::new(f.at(now))),
            Filter::NewerThan(days) => Filter::Date(DateRange {
                from: Some(days_before(now, *days)),
                to: None,
            }),
            Filter::OlderThan(days) => Filter::Date(DateRange {
                from: None,
                to: Some(days_before(now, *days)),
            }),
            other => other.clone(),
        }
    }
}

/// `days` whole days before `now`.
fn days_before(now: Timestamp, days: u32) -> Timestamp {
    now - SignedDuration::from_hours(24 * i64::from(days))
}

/// How large a message is, as `larger:` and `smaller:` measure it: the bytes of its text, and
/// each part it carries at the size the part says, whether held or still on the server.
///
/// Not the raw message's bytes: those are a blob only the SQLite store holds, absent while only
/// the headers are here, and short by every attachment a large IMAP message left on the server.
/// This is the same in both stores and in SQL, which is what the parity test holds them to.
///
/// The one definition: [`crate::Message::size`] is this, and the store's `messages.size` column
/// and its SQL ([`Filter::Larger`]) hold what this gives.
pub fn message_size(message: &crate::Message) -> u64 {
    let text = message.body.text().map_or(0, |text| text.len() as u64);
    message
        .attachments
        .iter()
        .fold(text, |sum, part| sum.saturating_add(part.size))
}

/// One of the tabs Gmail sorts its inbox into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Primary,
    Social,
    Promotions,
    Updates,
    Forums,
}

impl Category {
    /// Every category, in the order Gmail shows its tabs.
    pub const ALL: [Category; 5] = [
        Category::Primary,
        Category::Social,
        Category::Promotions,
        Category::Updates,
        Category::Forums,
    ];

    /// The name Gmail's search takes after `category:`.
    pub fn name(self) -> &'static str {
        match self {
            Category::Primary => "primary",
            Category::Social => "social",
            Category::Promotions => "promotions",
            Category::Updates => "updates",
            Category::Forums => "forums",
        }
    }

    /// The category a typed name means, in any case.
    pub fn named(name: &str) -> Option<Category> {
        Category::ALL
            .into_iter()
            .find(|c| c.name().eq_ignore_ascii_case(name))
    }
}

/// Everything [`Filter::fit`] needs in order to decide.
///
/// `corpus` is the full searchable text of the thread, exactly as the store indexes it: every
/// message's subject, sender name and address, and body — not only the newest, and not only the
/// body. It cannot be derived from `summary`, because a [`ThreadSummary`] carries the *oldest*
/// message's subject and the *newest* message's sender, while a thread is searchable through
/// all of them.
///
/// Supplying too little here is a silent parity bug rather than an error: `fit` simply fails to
/// match something the SQL side finds, and search quietly misses a message. A caller that has
/// no corpus passes `None`, and [`Filter::Text`] then sees only the summary fields.
///
/// `folders` is every server address any of the thread's messages has, each with what
/// [`Filter::InFolder`] weighs beside it. A summary does not carry it — it is `remote_map` and
/// the outbox, not message state — so it is handed in beside the summary, like the corpus. A
/// caller that does not have it passes `&[]`, and then no `InFolder` clause matches.
///
/// `sizes` is each of the thread's messages' [`message_size`], for [`Filter::Larger`] and
/// [`Filter::Smaller`]; a caller without them passes `&[]`, and then neither matches.
///
/// `via` is what is known of how each of the thread's messages arrived, for
/// [`Filter::MailingList`]; a caller without it passes `&[]`, and then neither that clause nor its
/// negation matches.
///
/// `cc` is every address on the `Cc` line of any of the thread's messages, for [`Filter::Cc`];
/// a caller without them passes `&[]`, and then it does not match. `vips` is the VIP list's
/// addresses, for [`Filter::Vip`], handed in by whoever holds the list; with none, it does not
/// match. `attachments` is every part of the thread's messages, for [`Filter::FileName`]; a
/// caller without them passes `&[]`, and then it does not match.
#[derive(Debug, Clone, Copy)]
pub struct MatchCtx<'a> {
    pub summary: &'a ThreadSummary,
    pub corpus: Option<&'a str>,
    pub folders: &'a [Placed],
    pub sizes: &'a [u64],
    pub via: &'a [Via],
    pub cc: &'a [Address],
    pub vips: &'a [EmailAddress],
    pub attachments: &'a [Attachment],
    pub now: Timestamp,
}

/// One message's server address, with what decides whether the message is still filed there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    /// Where the server holds it.
    pub mailbox: MailboxRef,
    pub filed: Filed,
    pub leaving: Leaving,
}

/// Whether a message is filed here as one of the places the server holds it is filed.
///
/// A property of the message, not of one address: a copy held in `INBOX` and `Projects` and
/// filed in the inbox is filed as held, and is listed in both folders, because the server lists
/// it in both. Archived here, it is still filed as `Projects` is, and stays there — which is
/// what the server does with an archive, which moves the inbox copy only. Trashed or marked
/// spam, it is filed as neither, and leaves both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Filed {
    /// Its role is [`crate::FolderRoles::filed_as`] of one of its addresses' paths.
    AsHeld,
    /// Filed somewhere none of its addresses is: moved here, and the server not yet caught up.
    Away,
}

/// Whether a move of a message into another folder is queued and not yet settled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Leaving {
    Staying,
    /// A [`crate::Op::File`] into a folder other than this address's is in the outbox.
    Elsewhere,
}

/// What decides where one message is listed, before it is weighed ([`Placed::of_message_copied`]):
/// its server addresses and the moves and copies still queued for it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Placing {
    /// Every mailbox the message has a server address in, by path.
    pub addresses: Vec<MailboxRef>,
    /// The folders the moves still queued for it are taking it to.
    pub moving: Vec<MailboxRef>,
    /// The folders the copies still queued for it are putting it in, each once.
    pub copying: Vec<MailboxRef>,
    /// Whether it is waiting for a sync to find where a move put it, so that work queued for it
    /// is addressed though it has no address yet.
    pub unplaced: bool,
}

impl Placing {
    /// The places the message is listed, filed as `role` on an account whose folders `roles`
    /// names.
    pub fn placed(&self, role: MailboxRole, roles: &crate::FolderRoles) -> Vec<Placed> {
        Placed::of_message_copied(
            role,
            self.addresses.clone(),
            roles,
            &self.moving,
            self.copying.clone(),
        )
    }
}

impl Placed {
    /// Every address of one message filed as `role` here, on an account whose folders `roles`
    /// names, with `moving` the target folders of the `File` moves still queued for it.
    pub fn of_message(
        role: MailboxRole,
        addresses: Vec<MailboxRef>,
        roles: &crate::FolderRoles,
        moving: &[MailboxRef],
    ) -> Vec<Placed> {
        Placed::of_message_copied(role, addresses, roles, moving, Vec::new())
    }

    /// [`Placed::of_message`], and a place in each of `copying`, the folders a copy still
    /// queued for the message is putting it in ([`crate::Op::Copy`]).
    ///
    /// Listed there from the moment it is copied, as a move takes it out of the folder it leaves
    /// at once, and until the server has answered: then by the address the server gave the
    /// copy, or, where it gave none, from the sync of that folder that finds it. Whether it is
    /// filed as held is the message's, weighed against the addresses it has; a place it is only
    /// being copied to is not one of them.
    ///
    /// The folder a queued move is taking it to lists it from that moment too, unless it has been
    /// filed somewhere else since: trashed, say, before the server answered.
    pub fn of_message_copied(
        role: MailboxRole,
        addresses: Vec<MailboxRef>,
        roles: &crate::FolderRoles,
        moving: &[MailboxRef],
        copying: Vec<MailboxRef>,
    ) -> Vec<Placed> {
        let filed = |held: bool| if held { Filed::AsHeld } else { Filed::Away };
        let as_held = filed(addresses.iter().any(|m| roles.filed_as(&m.path) == role));
        let arriving: Vec<MailboxRef> = copying
            .into_iter()
            .filter(|to| !addresses.contains(to))
            .collect();
        let moved = moving
            .iter()
            .filter(|to| !addresses.contains(to) && !arriving.contains(to))
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|to| (to.clone(), filed(roles.filed_as(&to.path) == role)));
        let moved: Vec<(MailboxRef, Filed)> = moved.collect();
        addresses
            .into_iter()
            .chain(arriving)
            .map(|mailbox| (mailbox, as_held))
            .chain(moved)
            .map(|(mailbox, filed)| {
                let leaving = if moving.iter().any(|to| *to != mailbox) {
                    Leaving::Elsewhere
                } else {
                    Leaving::Staying
                };
                Placed {
                    mailbox,
                    filed,
                    leaving,
                }
            })
            .collect()
    }

    /// Whether the message is listed in this mailbox: held there, filed as held, not leaving.
    pub fn filed_here(&self) -> bool {
        self.filed == Filed::AsHeld && self.leaving == Leaving::Staying
    }
}

impl Filter {
    /// Whether this thread matches.
    ///
    /// Returns `bool`, not an enum. The no-`bool` rule is about *state fields*, where a named
    /// variant documents meaning; a predicate's return is neither, and wrapping it costs
    /// `&&`, `!` and `Iterator::filter` at every call site.
    ///
    /// **This function and `mail-store`'s SQL compiler are two implementations of one
    /// semantics and will diverge.** `MemoryStore` is implemented by calling this, and a
    /// proptest asserts `fit(f, ctx) == (id ∈ sql(f))`. If that test is skipped, the bug
    /// ships and presents as "search silently misses a message".
    pub fn fit(&self, ctx: &MatchCtx<'_>) -> bool {
        let s = ctx.summary;
        match self {
            // `And(vec![])` is true and `Or(vec![])` is false: the identities of the two
            // folds, so that `And(xs ++ ys) == And(xs) && And(ys)` holds for empty parts.
            Filter::All => true,
            Filter::Nothing => false,
            Filter::And(fs) => fs.iter().all(|f| f.fit(ctx)),
            Filter::Or(fs) => fs.iter().any(|f| f.fit(ctx)),
            Filter::Not(f) => f.fails(ctx),
            Filter::Account(id) => s.account == *id,
            Filter::InMailbox(role) => s.mailboxes.contains(*role),
            Filter::Read(state) => s.read == *state,
            Filter::Starred(star) => s.star == *star,
            Filter::HasLabel(label) => s.labels.contains(label),
            Filter::InFolder(mailbox) => ctx
                .folders
                .iter()
                .any(|placed| placed.mailbox == *mailbox && placed.filed_here()),
            Filter::From(m) => s.from.as_ref().is_some_and(|from| address_fits(m, from)),
            Filter::FromAddress(email) => sent_by(email, s),
            Filter::Vip => ctx.vips.iter().any(|vip| sent_by(vip, s)),
            Filter::To(m) => to_fits(m, s),
            Filter::Cc(m) => ctx.cc.iter().any(|a| address_fits(m, a)),
            Filter::Subject(m) => text_fits(m, &s.subject),
            Filter::Text(m) => text_search_fits(m, ctx),
            Filter::Date(range) => {
                range.from.is_none_or(|from| s.last_date >= from)
                    && range.to.is_none_or(|to| s.last_date < to)
            }
            Filter::HasAttachment => matches!(s.attachments, Attachments::Present { .. }),
            Filter::MailingList => ctx.via.contains(&Via::List),
            Filter::FileName(m) => ctx.attachments.iter().any(|a| name_fits(m, &a.name)),
            Filter::Snoozed => matches!(s.snooze, Snooze::Until(_)),
            // Implies `Snoozed`: a due thread is still a snoozed thread.
            Filter::SnoozeDue => matches!(s.snooze, Snooze::Until(at) if at <= ctx.now),
            Filter::Pinned => matches!(s.pin, Pin::Rank(_)),
            Filter::Muted => s.mute == Mute::Muted,
            // `flag` means nothing while nothing is starred.
            Filter::Flag(hue) => s.star == Star::Starred && s.flag == *hue,
            Filter::Larger(bytes) => ctx.sizes.iter().any(|size| size > bytes),
            Filter::Smaller(bytes) => ctx.sizes.iter().any(|size| size < bytes),
            Filter::NewerThan(days) => s.last_date >= days_before(ctx.now, *days),
            Filter::OlderThan(days) => s.last_date < days_before(ctx.now, *days),
            // Nothing held says which tab Gmail put a message in.
            Filter::Category(_) => false,
        }
    }

    /// Whether this thread is known not to match: what a `Not` of this filter fits. It differs
    /// from `!fit` only where a message's mailing list is unknown, which is neither.
    fn fails(&self, ctx: &MatchCtx<'_>) -> bool {
        match self {
            Filter::And(fs) => fs.iter().any(|f| f.fails(ctx)),
            Filter::Or(fs) => fs.iter().all(|f| f.fails(ctx)),
            Filter::Not(f) => f.fit(ctx),
            Filter::MailingList => {
                !ctx.via.is_empty() && ctx.via.iter().all(|via| *via == Via::Direct)
            }
            other => !other.fit(ctx),
        }
    }
}

/// Whether `haystack` satisfies `m` as a substring or whole-value match. Used by
/// [`Filter::From`], [`Filter::To`] and [`Filter::Subject`] — **not** by [`Filter::Text`].
///
/// Case folding here is **ASCII-only**: `Contains("RE")` matches `"re: hi"`, but `Exact("É")`
/// does not match `"é"` and `Contains("STRASSE")` does not match `"straße"`.
///
/// **This is the opposite of [`Filter::Text`], which folds diacritics too, and the asymmetry is
/// intended** — it will otherwise read as a bug. The two clause families are answered by
/// different machinery in the store and can only promise what that machinery does:
/// `From`/`To`/`Subject` compile to SQL `LIKE`, whose `upper`/`lower` are ASCII-only unless
/// SQLite is built with ICU, while `Text` compiles to an FTS5 query whose
/// `unicode61 remove_diacritics 2` tokenizer folds both. Aligning them is a change to make on
/// both sides at once, with the parity proptest to prove it — not a one-line fix here.
fn text_fits(m: &TextMatch, haystack: &str) -> bool {
    match m {
        // `Contains("")` matches everything, as `str::contains` does.
        TextMatch::Contains(needle) => haystack
            .to_ascii_lowercase()
            .contains(&needle.to_ascii_lowercase()),
        TextMatch::Exact(value) => haystack.eq_ignore_ascii_case(value),
    }
}

/// Whether an attachment's name satisfies `m`.
fn name_fits(m: &FileNameMatch, name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    match m {
        FileNameMatch::Contains(needle) => name.contains(&needle.to_ascii_lowercase()),
        FileNameMatch::Extension(extension) => name
            .strip_suffix(&extension.to_ascii_lowercase())
            .is_some_and(|stem| stem.ends_with('.')),
    }
}

/// Whether an address satisfies `m`, matching the display name and the email address
/// separately — so `Exact` means "this whole name" or "this whole address", never the
/// rendered `Name <email>` form, which no store column holds.
fn address_fits(m: &TextMatch, addr: &Address) -> bool {
    text_fits(m, &addr.email) || addr.name.as_deref().is_some_and(|name| text_fits(m, name))
}

/// Whether the thread's full-text corpus satisfies `m`, as a word or phrase query.
///
/// The semantics, and why they are not substring semantics, are documented on [`Filter::Text`].
/// This is the half of the pair that has to agree with `messages_fts`; it is written to be
/// read beside the SQL compiler, not beside [`text_fits`].
fn text_search_fits(m: &TextMatch, ctx: &MatchCtx<'_>) -> bool {
    let (TextMatch::Contains(raw) | TextMatch::Exact(raw)) = m;
    let needle = search_tokens(raw);
    // No terms, no query. Not vacuously true: FTS5 cannot express an empty MATCH, so a
    // vacuous truth here would be a divergence the SQL side could not reproduce.
    if needle.is_empty() {
        return false;
    }
    let fields = text_corpus(ctx);
    match m {
        // Co-occurrence, not adjacency, and not confined to one field: `a AND b` in FTS5.
        TextMatch::Contains(_) => {
            let haystack: Vec<String> = fields.iter().flat_map(|f| search_tokens(f)).collect();
            needle.iter().all(|token| haystack.contains(token))
        }
        // Adjacency within one field: `"a b"` in FTS5.
        TextMatch::Exact(_) => fields.iter().any(|f| {
            search_tokens(f)
                .windows(needle.len())
                .any(|run| run == needle.as_slice())
        }),
    }
}

/// The fields [`Filter::Text`] searches.
///
/// `participants` is every sender in the thread, so a thread stays findable by an older
/// sender that `summary.from` has scrolled past — and it is also what the store's per-message
/// FTS rows hold, which is what the parity proptest compares against. The snippet is a prefix
/// of the newest body: including it can only find what a full body search would have found,
/// never something else, so it is safe to search when `corpus` is `None`.
fn text_corpus<'a>(ctx: &MatchCtx<'a>) -> Vec<&'a str> {
    let s = ctx.summary;
    let mut fields = Vec::with_capacity(4 + 2 * (s.participants.len() + s.recipients.len()));
    fields.push(s.subject.as_str());
    fields.push(s.snippet.as_str());
    if let Some(from) = &s.from {
        push_address(&mut fields, from);
    }
    for participant in &s.participants {
        push_address(&mut fields, participant);
    }
    // Who it was addressed to, as well as who wrote it: the store indexes each message's `To`
    // and `Cc`, and this is the union of those. Never `Bcc` — `ThreadSummary` leaves it out.
    for recipient in &s.recipients {
        push_address(&mut fields, recipient);
    }
    fields.extend(ctx.corpus);
    fields
}

fn push_address<'a>(fields: &mut Vec<&'a str>, addr: &'a Address) {
    fields.push(addr.email.as_str());
    if let Some(name) = addr.name.as_deref() {
        fields.push(name);
    }
}

/// Whether `email` wrote in the thread: its newest sender, or any sender it has had.
fn sent_by(email: &EmailAddress, summary: &ThreadSummary) -> bool {
    summary
        .from
        .as_ref()
        .is_some_and(|from| from.email == *email)
        || summary.participants.iter().any(|p| p.email == *email)
}

/// Whether a [`Filter::To`] clause matches: whether anyone the thread was addressed to fits.
///
/// Against `recipients`, never `participants`. Matching senders would answer "did this person
/// write here?" rather than "was this addressed to them?", and fire on threads the user was
/// never a recipient of. The store compiles `To` against `thread_summary.recipients`, the same
/// union, which is what the parity proptest holds it to.
fn to_fits(m: &TextMatch, summary: &ThreadSummary) -> bool {
    summary.recipients.iter().any(|a| address_fits(m, a))
}
