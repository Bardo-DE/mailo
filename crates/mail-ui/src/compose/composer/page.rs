//! What the composer page holds: the draft's properties, the editor session, and the state of
//! the page around them. Pure: nothing here reads the client or a clock.

use mail_ui_kit::kept::Keeping;
use mail_ui_kit::lines::List;
use std::collections::BTreeMap;
use std::sync::Arc;

use jiff::{Timestamp, tz::TimeZone};
use mail_domain::AccountId;
use mail_domain::EmailAddress;
use mail_domain::{
    Address, BlobHash, DeliveryReport, Draft, DraftId, IdentityId, PendingAttachment, Priority,
    ReceiptRequest, SignatureId,
};
use mail_logic::compose::Myself;
use mail_logic::picture::PictureSize;
use mail_logic::when::HourCycle;
use mail_ui_model::settings::MessageFormat;

use mail_core::client::compose::{Carried, Kept, doc_of};
use mail_logic::editor::{Doc, Node, Person, Pos, Range, Session};

/// Whether the page stands alone in the reader column or sits under a thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageKind {
    /// A new message or a forward: a page of its own.
    New,
    /// A reply, drawn under the conversation it answers.
    Reply,
}

/// The hour of the morning [`When::Tomorrow`] sends at, which its label says.
const TOMORROW_HOUR: i8 = 8;
/// The hour [`When::Monday`] sends at.
const MONDAY_HOUR: i8 = 9;

/// The day `at` falls on in `zone`, as the end of a named time's menu row writes it: `Sat 26 Dec`.
pub(super) fn day_of(at: Timestamp, zone: &TimeZone) -> String {
    at.to_zoned(zone.clone()).strftime("%a %-d %b").to_string()
}

/// What the page says over its body, until it is put away.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// Something asked of the page was not done, and why.
    Failed(String),
    /// Something the person is told, with nothing wrong.
    Told(String),
}

/// When Send sends. A scheduled send is held in the outbox until then.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    Now,
    Tomorrow,
    Monday,
    /// A time picked in Choose Time….
    At(Timestamp),
}

impl When {
    /// The choices the Sends menu names. [`When::At`] is typed, not listed.
    pub const ALL: [When; 3] = [When::Now, When::Tomorrow, When::Monday];

    /// What the Sends menu calls a choice, worded the way the snooze menu words its times, the
    /// hour as `clock` writes it: `Tomorrow 08:00`, or `Tomorrow 8:00 AM`.
    pub fn label(self, clock: HourCycle) -> String {
        let at = |hour: i8| {
            let time = jiff::civil::date(2000, 1, 1)
                .at(hour, 0, 0, 0)
                .to_zoned(TimeZone::UTC)
                .expect("every hour exists on a day in UTC");
            mail_logic::when::time_of_day(&time, clock)
        };
        match self {
            When::Now => "Now".to_owned(),
            When::Tomorrow => format!("Tomorrow {}", at(TOMORROW_HOUR)),
            When::Monday => format!("Monday {}", at(MONDAY_HOUR)),
            When::At(_) => super::later::PICK_LABEL.to_owned(),
        }
    }

    /// What the Sends row says: the choice's name, or for a picked time, that time.
    pub fn shown(self, now: Timestamp, zone: &TimeZone, clock: HourCycle) -> String {
        match self {
            When::At(at) => mail_ui_kit::menus::when_words(at, now, zone, clock),
            _ => self.label(clock),
        }
    }

    /// The menu key.
    pub fn key(self) -> &'static str {
        match self {
            When::Now => "now",
            When::Tomorrow => "tomorrow",
            When::Monday => "monday",
            When::At(_) => super::later::PICK_KEY,
        }
    }

    pub(crate) fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|when| when.key() == key)
    }

    /// The moment a scheduled send is due, in `zone`. `None` for right away.
    pub fn due(self, now: Timestamp, zone: &TimeZone) -> Option<Timestamp> {
        let local = now.to_zoned(zone.clone()).date();
        let (day, hour) = match self {
            When::Now => return None,
            When::At(at) => return Some(at),
            When::Tomorrow => (local.tomorrow().ok()?, TOMORROW_HOUR),
            When::Monday => {
                let ahead = 7 - local.weekday().to_monday_zero_offset();
                (
                    local.checked_add(jiff::Span::new().days(ahead)).ok()?,
                    MONDAY_HOUR,
                )
            }
        };
        // A clock reading the zone skips is no time at all; a repeated one is its first.
        let at = zone.to_ambiguous_zoned(day.at(hour, 0, 0, 0));
        if matches!(at.offset(), jiff::tz::AmbiguousOffset::Gap { .. }) {
            return None;
        }
        at.earlier().ok().map(|at| at.timestamp())
    }
}

/// Whether the Cc or the Bcc row is drawn. Hidden until it is asked for (its key, or its word
/// at the end of the To row), or someone is on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowShown {
    Hidden,
    Shown,
}

/// The one floating thing open on the page, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Float {
    Closed,
    /// The `/` menu. `anchor` is where the `/` is; the query runs from after it to the caret.
    Slash {
        anchor: Pos,
        active: usize,
    },
    /// The `@` menu, anchored the same way.
    Mention {
        anchor: Pos,
        active: usize,
    },
    /// The `:` menu: emoji whose names start as typed. `anchor` is where the `:` is.
    Emoji {
        anchor: Pos,
        active: usize,
    },
    /// The bubble's link field, with what has been typed.
    Link(String),
    /// The bubble's row of text colours.
    Colour,
    /// One of the bubble's menus: Turn into, Text Size or Paragraph.
    FormatMenu,
    /// The ⋮⋮ menu of the object at this node.
    Object(usize),
    /// Send from.
    From,
    /// The Sends row's menu: when to send, "Now" first.
    Sends,
    /// The Security row's menu: how it is signed or encrypted, "None" first.
    Protection,
    /// Choose Time… for the send, from Send ▾ or the Sends row.
    PickTime,
    /// The Remind row's menu: whether to be reminded if nobody answers, "Off" first.
    Remind,
    /// Choose Time… for the reminder, from Send ▾ or the Remind row.
    PickRemind,
    /// The Receipt row's menu: "Requested" or "Off".
    Receipt,
    /// The Priority row's menu.
    Priority,
    /// The Delivery row's menu.
    Delivery,
    /// The Signature row's menu: "None", then the identity's signatures.
    Signature,
    /// Send ▾: every choice about the message (`foot.rs`).
    SendMenu,
    /// The emoji picker, opened from the `/` menu at the caret.
    EmojiPicker,
    /// Picture Size, at the attachment strip: how large the pictures are sent.
    Pictures,
    /// "Save as template…", with the name typed so far.
    SaveTemplate(String),
    /// The templates, at the caret.
    Templates(Listing),
    /// People matching what is typed in a recipient field.
    People {
        list: List,
        active: usize,
    },
}

/// What stopped the last Send, if anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Guard {
    Clear,
    /// No recipients: the To field is marked invalid. The count says which refusal this is, so a
    /// second press is a new one.
    NoRecipient(u32),
    /// The message lacks something it looks meant to have: said once, for Send anyway.
    Warn(Lacking),
    /// The message is larger than its server takes.
    TooLarge,
}

/// What a message about to be sent is without, worth a warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lacking {
    /// An attachment is mentioned and none is attached.
    File,
    /// The subject is empty, or only space.
    Subject,
    Both,
}

impl Lacking {
    /// What a message of `doc`, with `files` attached to it and `subject` over it, is without.
    pub fn of(doc: &Doc, files: usize, subject: &str) -> Option<Lacking> {
        let file = files == 0 && mail_logic::editor::missing_attachment(doc);
        match (file, subject.trim().is_empty()) {
            (false, false) => None,
            (true, false) => Some(Lacking::File),
            (false, true) => Some(Lacking::Subject),
            (true, true) => Some(Lacking::Both),
        }
    }
}

/// Whether the page's changes are in the client. Drawn as a small mark in the page's bar
/// ([`keeping`]); a save that fails says so through `notice`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Saved {
    /// As it was opened: the fingerprint of the draft, or none for one nothing was put in.
    Opened(Option<BlobHash>),
    /// Everything on the page is in the client, written by this page: the fingerprint of the draft
    /// it was written as.
    Clean(BlobHash),
    /// Changed since the last save.
    Dirty,
}

/// What the page's mark says: of a page `saved` so, whose stored draft is `kept` there.
pub fn keeping(saved: Saved, kept: Option<Kept>) -> Keeping {
    match (saved, kept) {
        (Saved::Dirty, _) => Keeping::Changed,
        (Saved::Opened(None), _) => Keeping::Nothing,
        // The answer for words since changed says nothing of these.
        (Saved::Opened(Some(says)) | Saved::Clean(says), Some(Kept::OnServer(there)))
            if says == there =>
        {
            Keeping::OnServer
        }
        (Saved::Opened(Some(_)) | Saved::Clean(_), _) => Keeping::Saved,
    }
}

/// Writing, or folding away after Send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Writing,
    Folding,
    /// Parked, sent or discarded: going away, with nothing left to keep.
    Closed,
}

/// The folded original on a reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fold {
    Folded,
    Open,
}

/// Where the surface's input has reached the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wire {
    /// The last input the surface handed over, numbered in order.
    pub seq: u64,
    /// Between `compositionstart` and `compositionend`: where the composition began. While set,
    /// nothing changes the document, so nothing re-renders the paragraph the IME is writing in.
    pub composing: Option<Range>,
}

/// What is typed in a recipient field that is not an address, once it was meant to become one:
/// the field was left, Enter was pressed, or Send. The field marks itself with why, and Send
/// waits; typing in the field again takes the mark off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Misread {
    pub list: List,
    pub why: String,
    /// Which refusal this is, so a second one is announced again.
    pub count: u32,
}

/// The pictures the body shows, by the `Content-ID` its images name them with (`cid:…`), each
/// as the `data:` URI it is drawn from. Apart from the document, which holds only the names, and
/// never emptied while the page is open, so an undo that brings an image back finds it here.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Images(BTreeMap<mail_domain::ContentId, Arc<str>>);

impl Images {
    /// The draft's images, from its parts as `mail_core::client::testing::core::compose::inline_parts` reads them: those
    /// a reader draws inline (`mail_domain::embeddable`); any other is not drawn.
    pub fn of(parts: &[mail_domain::mime::ParsedPart]) -> Self {
        let mut images = Images::default();
        for part in parts {
            if let mail_domain::Inline::Embedded { cid } = &part.inline {
                images.insert(cid, &part.mime, &part.bytes);
            }
        }
        images
    }

    /// Draw the image `cid` from `bytes` of type `mime`, when it is a type drawn inline.
    pub fn insert(&mut self, cid: &mail_domain::ContentId, mime: &mime::Mime, bytes: &[u8]) {
        use base64::Engine as _;
        let Some(mime) = mail_domain::embeddable(mime) else {
            return;
        };
        let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
        let uri = format!("data:{mime};base64,{encoded}");
        self.0.insert(cid.clone(), Arc::from(uri));
    }

    /// The `data:` URI the image `cid` is drawn from.
    pub fn get(&self, cid: &mail_domain::ContentId) -> Option<&str> {
        self.0.get(cid).map(|uri| &**uri)
    }
}

/// The names alone: a `data:` URI is the size of its picture.
impl std::fmt::Debug for Images {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_set().entries(self.0.keys()).finish()
    }
}

/// What picking a template from the list at the caret does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Listing {
    /// Starts the message from it.
    Start,
    /// Puts it in at the caret.
    Insert,
    /// Opens it to be changed.
    Edit,
}

/// Where what is written on a page goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keeps {
    /// A draft, written as it is typed.
    Draft,
    /// A signature's words, kept by Settings, with no draft under the page.
    Signature,
    /// A template being edited, kept when it is saved, with no draft under the page.
    Template,
}

/// A picture of a page with no draft under it, which has nowhere else to keep its bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    pub cid: mail_domain::ContentId,
    /// One of the media types a body shows (`mail_domain::embeddable`).
    pub mime: &'static str,
    pub name: String,
    pub bytes: Arc<[u8]>,
}

/// Files that came with one edit of the body, a template's: on the draft while the edit stands,
/// off it while the edit is undone. The tag of the edit is where this is in [`Page::brought`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Brought {
    /// As the strip lists them.
    pub listed: Vec<Carried>,
    /// As the draft holds them, pictures in the body among them.
    pub parts: Vec<PendingAttachment>,
}

/// Whether two parts of a draft are the same one: a picture by its id, a file by bytes and name.
fn same_part(one: &PendingAttachment, other: &PendingAttachment) -> bool {
    match &one.cid {
        Some(cid) => other.cid.as_ref() == Some(cid),
        None => other.cid.is_none() && one.blob == other.blob && one.name == other.name,
    }
}

/// The composer page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub keeps: Keeps,
    /// The pictures of a page with no draft under it, every one it has shown; empty on a draft's.
    pub held: Vec<Held>,
    pub draft: DraftId,
    pub kind: PageKind,
    pub from: AccountId,
    /// Which of the account's addresses the draft leaves from: its own or an alias, whose
    /// signatures the Signature row offers.
    pub identity: IdentityId,
    /// Which of the identity's signatures is on the page, when one is and is as it was kept.
    pub signature: Option<SignatureId>,
    /// Whether the identity has a signature at all: with none, `/` offers no Signature row.
    pub signable: bool,
    /// The signature's nodes, its separator first, as the page was given them: what is under the
    /// separator and differs from these, the person wrote. Empty with no signature known.
    pub signed_as: Vec<Node>,
    /// Where Settings puts a copy to the person on a message as it starts, so that one address
    /// there is not something they wrote.
    pub copied: Option<Myself>,
    /// What edits of the body brought with them, for undo and redo to take off and put back.
    pub brought: Vec<Brought>,
    pub subject: String,
    pub to: Vec<Person>,
    pub cc: Vec<Person>,
    pub bcc: Vec<Person>,
    /// What is typed into the To, Cc and Bcc fields and not yet a chip.
    pub typed_to: String,
    pub typed_cc: String,
    pub typed_bcc: String,
    pub cc_row: RowShown,
    pub bcc_row: RowShown,
    pub when: When,
    /// Whether Send asks to be reminded if nobody answers, and when.
    pub remind: super::remind::Remind,
    /// Whether the message asks its recipients for a read receipt.
    pub receipt: ReceiptRequest,
    /// How urgent the message says it is: Send ▾ › Priority.
    pub priority: Priority,
    /// Whether the submission asks for delivery reports: Send ▾ › Request Delivery Receipt.
    pub delivery: DeliveryReport,
    /// What the message is written as. Plain sends the text alone, with no HTML part, and draws
    /// no formatting bubble. Settled when the page opens (`life::load`), from `compose.format` and,
    /// for a reply, the message it answers.
    pub format: MessageFormat,
    /// How the message is signed or encrypted when it is sent: OpenPGP or S/MIME, never both.
    pub protection: super::protection::Protection,
    /// What stands between that and Send, in the warning bar.
    pub seal_bar: super::seal::SealBar,
    /// What the draft carries, as `(name, size)`.
    pub attached: Vec<Carried>,
    /// The pictures the body's images are drawn from.
    pub images: Images,
    /// The message a forward passes on with its HTML, as the draft keeps it; `None` once it has
    /// been left out.
    pub original: Option<mail_domain::Original>,
    /// That message read, to be drawn under the body.
    pub passed: Option<mail_ui_kit::composing::Passed>,
    /// How large the pictures it carries are sent. The draft keeps them as attached; this is
    /// applied as the message is frozen at Send.
    pub pictures: PictureSize,
    /// How large the message is at each picture size, and the most its account sends, once its
    /// files have been weighed: `None` until then, and the page says nothing of its size.
    pub weight: Option<super::sizing::Measured>,
    pub session: Session,
    /// A selection that is not collapsed. The bubble shows while it is set.
    pub selection: Option<Range>,
    pub wire: Wire,
    /// Paragraphs whose DOM an IME wrote, keyed by node index. Bumping the generation gives the
    /// paragraph a new key, so Dioxus builds it fresh instead of patching what the IME left.
    pub fresh: BTreeMap<usize, u64>,
    pub float: Float,
    pub guard: Guard,
    pub saved: Saved,
    /// Bumped on every change, so a debounced save can tell whether it is still the latest.
    pub edits: u64,
    pub phase: Phase,
    pub quoted: Fold,
    /// The plain text the message will carry, shown under the body from Send ▾ › Show Plain Text.
    pub plain: Fold,
    /// The contact book's suggestions for what is being typed now — in To, in Cc, or after an
    /// `@` — best first. Asked again on each keystroke; the fields and `@` never type at once.
    pub people: Vec<Person>,
    /// The contact groups offered above [`Page::people`] for what is typed in To or Cc, each
    /// already expanded to its members.
    pub groups: Vec<mail_core::client::contacts::groups::Offer>,
    /// The text of To or Cc that [`Page::people`] and [`Page::groups`] were found for. The menu
    /// stands while the book is asked about what was typed since.
    pub offered_for: String,
    /// The list whose Return or Tab came before the book's answer: its first row is taken when
    /// it comes, unless something else is typed there first.
    pub awaiting: Option<List>,
    pub misread: Option<Misread>,
    pub notice: Option<Notice>,
}

impl Page {
    /// The page for `draft`, with `people` to suggest and `attached` to list, and no pictures
    /// to draw its images from.
    #[cfg(any(test, feature = "testing"))]
    pub fn of(draft: &Draft, people: Vec<Person>, attached: Vec<Carried>) -> Self {
        Self::opened(draft, people, attached, &[])
    }

    /// [`Page::of`], the body's images drawn from `inline`, the draft's own pictures
    /// (`mail_core::client::testing::core::compose::inline_parts`).
    pub fn opened(
        draft: &Draft,
        people: Vec<Person>,
        attached: Vec<Carried>,
        inline: &[mail_domain::mime::ParsedPart],
    ) -> Self {
        let kind = if draft.in_reply_to.is_some() {
            PageKind::Reply
        } else {
            PageKind::New
        };
        let cc: Vec<Person> = draft.cc.iter().map(person).collect();
        let bcc: Vec<Person> = draft.bcc.iter().map(person).collect();
        let shown = |list: &[Person]| {
            if list.is_empty() {
                RowShown::Hidden
            } else {
                RowShown::Shown
            }
        };
        Self {
            keeps: Keeps::Draft,
            held: Vec::new(),
            draft: draft.id,
            kind,
            from: draft.account.clone(),
            identity: draft.identity,
            signature: None,
            signable: false,
            signed_as: Vec::new(),
            copied: None,
            brought: Vec::new(),
            subject: draft.subject.clone(),
            to: draft.to.iter().map(person).collect(),
            cc_row: shown(&cc),
            bcc_row: shown(&bcc),
            cc,
            bcc,
            typed_to: String::new(),
            typed_cc: String::new(),
            typed_bcc: String::new(),
            when: When::Now,
            remind: super::remind::Remind::Off,
            receipt: draft.receipt,
            priority: draft.priority,
            delivery: draft.delivery,
            // A draft that kept HTML was written rich; one with none is settled by the caller,
            // who knows the settings and what it answers.
            format: MessageFormat::Rich,
            protection: super::protection::Protection::of(draft),
            seal_bar: super::seal::SealBar::Clear,
            attached,
            images: Images::of(inline),
            original: draft.original.clone(),
            passed: None,
            pictures: PictureSize::Actual,
            weight: None,
            session: Session::with(doc_of(draft, inline)),
            selection: None,
            wire: Wire {
                seq: 0,
                composing: None,
            },
            fresh: BTreeMap::new(),
            float: Float::Closed,
            guard: Guard::Clear,
            saved: Saved::Opened(Some(draft.fingerprint())),
            edits: 0,
            phase: Phase::Writing,
            quoted: Fold::Folded,
            plain: Fold::Folded,
            people,
            groups: Vec::new(),
            offered_for: String::new(),
            awaiting: None,
            misread: None,
            notice: None,
        }
    }

    /// Why what is typed in `list` is not an address, while it is marked so.
    pub fn misread(&self, list: List) -> Option<&Misread> {
        self.misread.as_ref().filter(|misread| misread.list == list)
    }

    /// Something changed: the next debounced save has work.
    pub fn touch(&mut self) {
        self.saved = Saved::Dirty;
        self.edits = self.edits.wrapping_add(1);
        self.recheck_warning();
    }

    /// What the warning is about may have been put right: it names what is still lacking, or goes.
    pub fn recheck_warning(&mut self) {
        if let Guard::Warn(_) = self.guard {
            self.guard = Lacking::of(&self.session.doc, self.attached.len(), &self.subject)
                .map_or(Guard::Clear, Guard::Warn);
        }
    }

    /// The draft as this page would client it, over `base` so everything the page does not show
    /// (the identity, what it replies to) is whatever the client says.
    pub fn apply_to(&self, base: &Draft, now: Timestamp) -> Draft {
        let doc = &self.session.doc;
        let (openpgp, smime) = self.protection.fields();
        let mut attachments = base.attachments.clone();
        for (tag, brought) in self.brought.iter().enumerate() {
            for part in &brought.parts {
                let had = attachments.iter().any(|had| same_part(had, part));
                if !self.session.log.holds(tag) {
                    attachments.retain(|had| !same_part(had, part));
                } else if !had {
                    attachments.push(part.clone());
                }
            }
        }
        Draft {
            attachments,
            to: self.to.iter().filter_map(address).collect(),
            cc: self.cc.iter().filter_map(address).collect(),
            bcc: self.bcc.iter().filter_map(address).collect(),
            subject: self.subject.clone(),
            text: mail_logic::editor::to_flowed(doc),
            html: match self.format {
                MessageFormat::Rich => Some(mail_logic::editor::to_html(doc)),
                MessageFormat::Plain => None,
            },
            receipt: self.receipt,
            priority: self.priority,
            delivery: self.delivery,
            original: self.original.clone(),
            automatic: false,
            openpgp,
            smime,
            updated: now,
            ..base.clone()
        }
    }

    /// After an edit, an undo or a redo: list the files of the edits that stand, and no others.
    pub fn follow_history(&mut self) {
        let mut changed = false;
        for (tag, brought) in self.brought.iter().enumerate() {
            let stands = self.session.log.holds(tag);
            for file in &brought.listed {
                let at = self.attached.iter().position(|had| had == file);
                match (stands, at) {
                    (true, None) => self.attached.push(file.clone()),
                    (false, Some(at)) => {
                        self.attached.remove(at);
                    }
                    (true, Some(_)) | (false, None) => continue,
                }
                changed = true;
            }
        }
        if changed {
            self.touch();
            self.recheck_warning();
        }
    }

    /// `file` was taken off by hand: no undo or redo brings it back.
    pub fn let_go(&mut self, file: &Carried) {
        for brought in &mut self.brought {
            brought.listed.retain(|had| had != file);
            brought
                .parts
                .retain(|part| part.blob != file.blob || part.name != file.name);
        }
    }

    /// Ask for delivery reports, or stop asking.
    pub(crate) fn toggle_delivery(&mut self) {
        self.delivery = match self.delivery {
            DeliveryReport::Unrequested => DeliveryReport::Requested,
            DeliveryReport::Requested => DeliveryReport::Unrequested,
        };
        self.touch();
    }

    /// Say the message is this urgent.
    pub(crate) fn set_priority(&mut self, priority: Priority) {
        if self.priority != priority {
            self.priority = priority;
            self.touch();
        }
    }

    /// Ask for a read receipt, or stop asking.
    pub(crate) fn toggle_receipt(&mut self) {
        self.receipt = match self.receipt {
            ReceiptRequest::Unrequested => ReceiptRequest::Requested,
            ReceiptRequest::Requested => ReceiptRequest::Unrequested,
        };
        self.touch();
    }

    /// The recipients of `list`.
    pub(crate) fn list_mut(&mut self, list: List) -> &mut Vec<Person> {
        match list {
            List::To => &mut self.to,
            List::Cc => &mut self.cc,
            List::Bcc => &mut self.bcc,
        }
    }

    /// [`Page::saved`], with what is typed in a recipient field and not yet a person counted as a
    /// change.
    pub fn standing(&self) -> Saved {
        let typed = [&self.typed_to, &self.typed_cc, &self.typed_bcc];
        if typed.iter().any(|typed| !typed.trim().is_empty()) {
            Saved::Dirty
        } else {
            self.saved
        }
    }

    /// The text typed into `list`'s field.
    pub(crate) fn typed_mut(&mut self, list: List) -> &mut String {
        match list {
            List::To => &mut self.typed_to,
            List::Cc => &mut self.typed_cc,
            List::Bcc => &mut self.typed_bcc,
        }
    }

    /// The recipients of `list`, to read.
    pub fn list(&self, list: List) -> &[Person] {
        match list {
            List::To => &self.to,
            List::Cc => &self.cc,
            List::Bcc => &self.bcc,
        }
    }

    /// The text typed into `list`'s field, to read.
    pub fn typed(&self, list: List) -> &str {
        match list {
            List::To => &self.typed_to,
            List::Cc => &self.typed_cc,
            List::Bcc => &self.typed_bcc,
        }
    }

    /// Draw the Cc or the Bcc row, as its key or its word at the end of the To row asks. To is
    /// always drawn.
    pub fn reveal(&mut self, list: List) {
        match list {
            List::To => {}
            List::Cc => self.cc_row = RowShown::Shown,
            List::Bcc => self.bcc_row = RowShown::Shown,
        }
    }

    /// Whether `list`'s row is drawn: To always, Cc and Bcc once revealed or while someone is on
    /// them.
    pub(crate) fn row_shown(&self, list: List) -> bool {
        match list {
            List::To => true,
            List::Cc => self.cc_row == RowShown::Shown || !self.cc.is_empty(),
            List::Bcc => self.bcc_row == RowShown::Shown || !self.bcc.is_empty(),
        }
    }

    /// The key a paragraph renders under: its index, plus a generation once an IME wrote it.
    pub fn node_key(&self, index: usize) -> String {
        match self.fresh.get(&index) {
            Some(generation) => format!("n{index}g{generation}"),
            None => format!("n{index}"),
        }
    }
}

/// A person from an address. A bare address is named by its local part.
pub fn person(address: &Address) -> Person {
    let name = match address.name.as_deref().map(str::trim) {
        Some(name) if !name.is_empty() => name.to_owned(),
        _ => address.email.local().to_owned(),
    };
    Person {
        name,
        address: address.email.to_string(),
    }
}

/// The address a person chip stands for. `None` for a chip that is no address: every chip is made
/// from one, so none is dropped in practice.
pub fn address(person: &Person) -> Option<Address> {
    let email: EmailAddress = person.address.parse().ok()?;
    Some(Address {
        name: Some(person.name.clone()).filter(|name| !name.is_empty() && name != email.local()),
        email,
    })
}
