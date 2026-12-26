//! A draft's life on the page, against the client: load, save, park, send, and take a send back.
//!
//! Every write goes through `mail_core::client::compose`, the module the command line uses, so the window and
//! `mailo send` cannot disagree about what a draft is.

use dioxus::prelude::*;
use jiff::{Timestamp, tz::TimeZone};
use mail_core::client::Client;
use mail_core::client::Vault;
use mail_core::client::compose::Leaves;
use mail_domain::*;
use mail_logic::picture::PictureSize;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use super::page::{Guard, Lacking, Page, Phase, Saved, When, Wire};
use super::protection::Protection;
use super::recipients::commit_typed;
use super::seal::SealBar;
use mail_ui_kit::lines::List;
use mail_ui_model::settings::{ComposeSettings, MessageFormat};

/// The token of the window a draft is on screen in, and of the view drawing it there: each dead
/// once its owner has gone.
type Shown = (Weak<()>, Weak<()>);

/// What a window has done with its drafts, kept with its client ([`Client::local`]): two clients
/// each have their own, and it goes with the client.
#[derive(Debug, Default)]
struct Ledger {
    /// Counts the pages taken, so each is later than every one before ([`stamp`]).
    stamps: AtomicU64,
    /// The stamp of the page each draft was last written from. Held while a write is made, so
    /// writes of one draft go one at a time and in the order their pages were taken. Held across
    /// the awaits of that write, so it waits rather than blocks.
    written: Arc<tokio::sync::Mutex<BTreeMap<DraftId, u64>>>,
    /// Where each draft is on screen ([`claim`]).
    shown: Mutex<BTreeMap<DraftId, Shown>>,
    /// The picture size each draft was last queued to send at. The draft keeps its pictures as
    /// attached and the size is the page's choice, so a send taken back and queued again
    /// ([`pictures_queued`]) asks here rather than send at full size. Held as long as the client
    /// is, as a page is: after a restart a draft sends its pictures as attached, as it always has.
    queued: Mutex<BTreeMap<DraftId, PictureSize>>,
    /// When each draft's copy was last queued for the server ([`keep_on_server`]).
    kept: Mutex<Kept>,
    words: Mutex<Words>,
}

/// What is known of the drafts under the pages, for the case one is gone while open: a fetch put
/// a newer one in its place, or it was removed elsewhere.
#[derive(Debug, Default)]
struct Words {
    /// Each draft as it was last read or written.
    last: BTreeMap<DraftId, Draft>,
    /// The drafts this client discarded, whose pages are not written back.
    discarded: BTreeSet<DraftId>,
    /// The draft a page's unsaved words went to when its own was gone.
    moved: BTreeMap<DraftId, DraftId>,
}

impl Words {
    /// The draft the words of `draft`'s page are in now.
    fn at(&self, mut draft: DraftId) -> DraftId {
        // Each move is to a new draft, so the chain ends.
        while let Some(next) = self.moved.get(&draft) {
            draft = *next;
        }
        draft
    }

    /// What `draft` last was, for a page of its unsaved words to be written from if it is gone.
    fn apart(&self, draft: DraftId) -> Option<Draft> {
        if self.discarded.contains(&draft) {
            return None;
        }
        self.last.get(&draft).cloned()
    }

    fn read(&mut self, stored: &Draft) {
        self.discarded.remove(&stored.id);
        self.last.insert(stored.id, stored.clone());
    }

    /// `stored` was written for the draft `asked`.
    fn wrote(&mut self, asked: DraftId, stored: &Draft) {
        if stored.id != asked {
            self.moved.insert(asked, stored.id);
        }
        self.read(stored);
    }
}

impl Ledger {
    async fn written(&self) -> tokio::sync::MutexGuard<'_, BTreeMap<DraftId, u64>> {
        self.written.lock().await
    }

    fn queued_at(&self) -> MutexGuard<'_, BTreeMap<DraftId, PictureSize>> {
        self.queued.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn words(&self) -> MutexGuard<'_, Words> {
        self.words.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn stamp(&self) -> u64 {
        self.stamps.fetch_add(1, Ordering::Relaxed) + 1
    }
}

fn ledger(client: &Client) -> Arc<Ledger> {
    client.local()
}

/// The stored draft was read: what a page of it is written from should it be gone.
pub(super) fn note(client: &Client, stored: &Draft) {
    ledger(client).words().read(stored);
}

/// The draft the words of `draft`'s page are in: `draft`, unless it was gone when they were
/// written.
pub(super) fn moved(client: &Client, draft: DraftId) -> DraftId {
    ledger(client).words().at(draft)
}

/// Whether this client discarded `draft`.
pub(super) fn discarded(client: &Client, draft: DraftId) -> bool {
    ledger(client).words().discarded.contains(&draft)
}

/// Ready a page that was put aside to be written on again, exactly as it was left.
pub fn resume(page: &mut Page) {
    page.phase = Phase::Writing;
    // A new body element numbers the surface's input from zero again.
    page.wire = Wire {
        seq: 0,
        composing: None,
    };
}

/// A view's hold on a draft: while one is alive, no other window draws that draft, so two copies
/// of a page never write over each other.
#[derive(Debug, Clone)]
pub struct Claim(Arc<()>);

impl PartialEq for Claim {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Claim `draft` for a view in the window `window` is the token of. `None` while a view in
/// another window holds it.
pub fn claim(client: &Client, draft: DraftId, window: &Arc<()>) -> Option<Claim> {
    let ledger = ledger(client);
    let mut shown = ledger.shown.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((held_by, view)) = shown.get(&draft)
        && view.strong_count() > 0
        && held_by
            .upgrade()
            .is_some_and(|other| !Arc::ptr_eq(&other, window))
    {
        return None;
    }
    let view = Arc::new(());
    shown.insert(draft, (Arc::downgrade(window), Arc::downgrade(&view)));
    Some(Claim(view))
}

/// Write `page` as it stands now, in a task of the client's that neither its view nor its window
/// can cancel: for a view going away, with the window or without it. Nothing waits for it here;
/// the client's stop does. A page with nothing unsaved writes nothing, and a draft that has been
/// queued meanwhile is left as it was sent.
pub fn flush(client: &Client, page: &Page) {
    if page.phase != Phase::Writing || page.saved != Saved::Dirty {
        return;
    }
    let ledger = ledger(client);
    let stamp = ledger.stamp();
    let (draft, taken) = (page.draft, page.clone());
    let now = Timestamp::now();
    let turn = async move {
        let mut written = Arc::clone(&ledger.written).lock_owned().await;
        if written.get(&draft).is_some_and(|last| *last > stamp) {
            return None;
        }
        written.insert(draft, stamp);
        Some(written)
    };
    let ledger = self::ledger(client);
    let (at, apart) = {
        let words = ledger.words();
        let at = words.at(draft);
        (at, words.apart(at))
    };
    client.compose().save_behind(
        at,
        turn,
        apart,
        move |base| taken.apply_to(base, now),
        move |stored| ledger.words().wrote(at, stored),
    );
}

/// The page for `draft`, built from the stored draft, written as [`format_of`] says under
/// `compose`.
pub async fn load(client: &Client, draft: DraftId, compose: &ComposeSettings) -> Option<Page> {
    // A draft the client cannot read has no page to open.
    let stored = client.stored().draft(draft).await.ok()?;
    note(client, &stored);
    let attached = client.compose().attached_to(&stored).await;
    let inline = client.compose().inline_parts(&stored).await;
    // Nobody is suggested until something is typed: the book is asked then, for that text.
    let mut page = Page::opened(&stored, Vec::new(), attached, &inline);
    super::signoff::adopt(client, &mut page).await;
    page.format = format_of(client, &stored, &page.session.doc, compose).await;
    // A draft whose send failed says why where it is written again.
    if let SendState::Failed { retry, reason } = &stored.state
        && let Some((why, _)) = super::pill::not_sent(retry, reason)
    {
        page.notice = Some(why);
    }
    Some(page)
}

/// What `draft`, whose document is `doc`, is written as. A draft that kept formatting was written
/// rich and stays so. One with none but its signature's is a new one, or as good as plain text. It
/// is written as `compose.format` says, or, for a reply while `compose.reply_same_format` is on, as
/// the message it answers was, when that message's body is here to say.
pub(crate) async fn format_of(
    client: &Client,
    draft: &Draft,
    doc: &mail_logic::editor::Doc,
    compose: &ComposeSettings,
) -> MessageFormat {
    if draft.html.is_some() && !mail_logic::signature::unformatted(doc) {
        return MessageFormat::Rich;
    }
    let written = match draft.in_reply_to {
        Some(answered) => client.compose().written_as(answered).await,
        None => None,
    };
    let original = written.map(|written| match written {
        mail_core::client::compose::Written::Rich => MessageFormat::Rich,
        mail_core::client::compose::Written::Plain => MessageFormat::Plain,
    });
    compose.format_for(original)
}

/// Write the page to its draft. The dot goes clean only when the client took it.
pub async fn save(client: &Client, page: &mut Page, now: Timestamp) -> Result<Draft, String> {
    // Taken with the page, before anything is awaited: a page flushed while this one waits to be
    // written is the later of the two, and is written after it.
    let taken = stamp(client);
    let edited = match save_stamped(client, page, taken, now).await? {
        Some(edited) => edited,
        // A later page of this draft was written first, which holds these words and more.
        None => client
            .stored()
            .draft(moved(client, page.draft))
            .await
            .map_err(|e| e.to_string())?,
    };
    page.saved = Saved::Clean;
    Ok(edited)
}

/// [`save`] for the page on screen: written as it is taken, and the dot goes clean only if
/// nothing was typed while the client took it. The page is borrowed only between awaits.
pub async fn save_shown(
    client: &Client,
    mut page: Signal<Page>,
    now: Timestamp,
) -> Result<Draft, String> {
    let mut taken = page.peek().clone();
    let edited = save(client, &mut taken, now).await?;
    if page.peek().edits == taken.edits {
        page.write().saved = taken.saved;
    }
    Ok(edited)
}

/// A page taken now, to be written by [`save_stamped`]: each is later than every one before.
pub fn stamp(client: &Client) -> u64 {
    ledger(client).stamp()
}

/// Write `page`, as it was when `stamp` was taken, to its draft, off the thread that draws:
/// autosave's. `None` when a page taken later was written first, by a save of the page's own,
/// which a page taken earlier must not undo. The page's dot is the caller's to clear.
pub async fn save_stamped(
    client: &Client,
    page: &Page,
    stamp: u64,
    now: Timestamp,
) -> Result<Option<Draft>, String> {
    let ledger = ledger(client);
    let mut written = ledger.written().await;
    if written.get(&page.draft).is_some_and(|last| *last > stamp) {
        return Ok(None);
    }
    let edited = put(client, page, now).await?;
    written.insert(page.draft, stamp);
    Ok(Some(edited))
}

/// How large the pictures of `draft`'s last queued send were to go.
pub(crate) fn pictures_queued(client: &Client, draft: DraftId) -> PictureSize {
    ledger(client)
        .queued_at()
        .get(&draft)
        .copied()
        .unwrap_or_default()
}

/// Discard `draft` from the client, as every discard of this client does: under the lock the
/// writes hold, so an autosave already writing finishes first, and recorded as written by a page
/// taken now, so an autosave of a page taken before the discard is refused ([`save_stamped`]'s
/// `None`) rather than writing the draft back.
///
/// The record stays: dropped, it would let that autosave through. A page taken after it, as
/// one is after the discard's Undo puts the draft back, is later and writes as ever.
pub async fn discard(
    client: &Client,
    draft: DraftId,
) -> Result<String, mail_core::client::CallError> {
    let ledger = ledger(client);
    let mut written = ledger.written().await;
    let at = ledger.words().at(draft);
    let done = client.compose().discard(at).await?;
    for draft in [draft, at] {
        written.insert(draft, ledger.stamp());
        ledger.words().discarded.insert(draft);
    }
    Ok(done)
}

/// How long a draft being written goes between copies kept on the server, at most one each: a
/// copy is an upload of the whole message, attachments and all, and the server copy is for
/// finishing the draft elsewhere, not a keystroke log. Closing or parking the page keeps one at
/// once, whenever the last was.
pub const KEEP_EVERY: jiff::SignedDuration = jiff::SignedDuration::from_secs(30);

/// When each draft's copy was last queued for the server, so autosave asks for one no more often
/// than [`KEEP_EVERY`].
#[derive(Debug, Default)]
pub struct Kept(BTreeMap<DraftId, Timestamp>);

/// Whether an autosave asks for a copy, or the page is going and one is kept regardless.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keeping {
    /// Autosave's: at most one per [`KEEP_EVERY`].
    WhenDue,
    /// Closing or parking the page: now.
    Now,
}

impl Kept {
    /// Whether a copy of `draft` is to be queued at `now`, noting that it is when it is.
    pub fn due(&mut self, draft: DraftId, now: Timestamp, keeping: Keeping) -> bool {
        let due = keeping == Keeping::Now
            || self
                .0
                .get(&draft)
                .is_none_or(|last| now.duration_since(*last) >= KEEP_EVERY);
        if due {
            self.0.insert(draft, now);
        }
        due
    }
}

/// Queue the draft's copy for the server's Drafts mailbox, as `keeping` says
/// ([`mail_core::client::testing::core::compose::keep_on_server`]), in place of one still waiting. Whether one was.
///
/// Under the lock the writes hold, so a copy is made of the draft as the last save left it, and
/// never of one a discard has just taken away.
pub async fn keep_on_server(
    client: &Client,
    draft: DraftId,
    now: Timestamp,
    keeping: Keeping,
) -> Result<bool, String> {
    let ledger = ledger(client);
    let _written = ledger.written().await;
    let due = ledger
        .kept
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .due(draft, now, keeping);
    if !due {
        return Ok(false);
    }
    match client.compose().keep_on_server(draft, now).await {
        Ok(queued) => Ok(queued),
        // Discarded or sent from somewhere else meanwhile: there is nothing to keep.
        Err(why) if *why.fault() == mail_core::client::Fault::NoDraft => Ok(false),
        Err(why) => Err(why.to_string()),
    }
}

/// Write `page` over its stored draft in one transaction, which refuses one on its way or sent.
/// Unsaved words whose draft is gone become a draft of their own, which is what is returned;
/// a draft discarded here, or a page with nothing unsaved, is not written back.
async fn put(client: &Client, page: &Page, now: Timestamp) -> Result<Draft, String> {
    let ledger = ledger(client);
    let (at, apart) = {
        let words = ledger.words();
        let at = words.at(page.draft);
        let apart = (page.saved == Saved::Dirty)
            .then(|| words.apart(at))
            .flatten();
        (at, apart)
    };
    let taken = page.clone();
    let stored = client
        .compose()
        .rewrite(at, apart, move |base| taken.apply_to(base, now))
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| mail_ui_model::copy::empty::DRAFT_GONE.to_owned())?;
    ledger.words().wrote(at, &stored);
    Ok(stored)
}

/// What became of a page put aside.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Aside {
    /// Its words are kept in this draft, to be listed where drafts put aside are.
    Kept(DraftId),
    /// Nothing was put in it ([`Draft::untouched`]): closing a composer opened by mistake leaves
    /// no draft behind.
    Thrown,
    /// It was queued, sent or removed while its view was going: nothing is put aside.
    Left,
}

/// Save a page its view has left, as it was when `stamp` was taken, and keep a copy of it on the
/// server, or throw its draft away when nothing was put in it. A page that changed nothing
/// writes nothing and uploads nothing.
pub async fn set_aside(
    client: &Client,
    page: &Page,
    stamp: u64,
    now: Timestamp,
) -> Result<Aside, String> {
    let gone_or_sent = async || match client.stored().draft(moved(client, page.draft)).await {
        Ok(stored) => !matches!(stored.state, SendState::Editing | SendState::Failed { .. }),
        Err(why) => *why.fault() == mail_core::client::Fault::NoDraft,
    };
    let saved = match page.saved {
        Saved::Dirty => match save_stamped(client, page, stamp, now).await {
            Ok(saved) => saved,
            Err(_) if gone_or_sent().await => return Ok(Aside::Left),
            Err(why) => return Err(why),
        },
        Saved::Opened | Saved::Clean if gone_or_sent().await => return Ok(Aside::Left),
        Saved::Opened | Saved::Clean => None,
    };
    let draft = moved(client, page.draft);
    let stored = match saved {
        Some(saved) => saved,
        None => client
            .stored()
            .draft(draft)
            .await
            .map_err(|e| e.to_string())?,
    };
    // An empty draft another device began is that device's to throw away.
    if stored.untouched() && !client.compose().fetched(draft).await {
        discard(client, draft).await.map_err(|e| e.to_string())?;
        return Ok(Aside::Thrown);
    }
    // Leaving the page keeps a copy on the server now, however recently autosave kept one.
    if page.saved != Saved::Opened
        && let Err(why) = keep_on_server(client, draft, now, Keeping::Now).await
    {
        log::warn!("the draft's copy on the server was not queued: {why}");
    }
    Ok(Aside::Kept(draft))
}

/// Whether the warning bar's "Send anyway" was pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anyway {
    No,
    Yes,
}

/// What a press of Send did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sent {
    /// A guard stopped it. Nothing was queued.
    Stopped,
    /// Queued. It may leave at `due`; until then Undo takes it back. `grace` is how long Undo was
    /// given, which the pill's ring counts down from.
    Queued {
        draft: DraftId,
        due: Timestamp,
        when: When,
        grace: jiff::SignedDuration,
    },
    /// Saved and cleared to go, and to be signed or encrypted, or have its pictures made smaller,
    /// first. That reads the keyring and may ask for a passphrase, or decodes every picture, so
    /// the caller does it off the thread that draws, with [`queue_reminding`]. `going` is when it
    /// leaves, the wait a send that leaves now was given when Send was pressed, and its pictures'
    /// size; `remind` is the reminder's time, if one was asked for.
    Sealing {
        going: Going,
        remind: Option<Timestamp>,
    },
}

/// How a queued send goes: when it leaves, the wait Undo is given before one that leaves now,
/// and how large its pictures are sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Going {
    pub leaves: Leaves,
    pub grace: jiff::SignedDuration,
    pub pictures: PictureSize,
}

/// When and where a send is made: the moment, the zone its times are shown in, and the clock
/// they are read on.
#[derive(Clone, Copy)]
pub struct Dated<'a> {
    pub now: Timestamp,
    pub zone: &'a TimeZone,
    pub clock: mail_logic::when::HourCycle,
}

impl std::fmt::Debug for Dated<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Dated").finish_non_exhaustive()
    }
}

/// What the guards of a send settled: when it leaves, and its reminder's time, if one was asked
/// for.
type Planned = (Leaves, Option<Timestamp>);

/// The guards of a send, on `page`: no recipients shakes the To row, an empty subject or a
/// mentioned attachment with nothing attached ([`Lacking`]) shows the warning bar once, and a
/// draft too large says so. `None` when one
/// stopped the send; else when it leaves, and its reminder's time. A time or a reminder that has
/// gone is refused in the page's words.
fn plan(
    page: &mut Page,
    anyway: Anyway,
    grace: jiff::SignedDuration,
    dated: &Dated<'_>,
) -> Result<Option<Planned>, String> {
    let Dated { now, zone, clock } = *dated;
    if !commit_typed(page, List::To)
        || !commit_typed(page, List::Cc)
        || !commit_typed(page, List::Bcc)
    {
        return Ok(None);
    }
    if page.to.is_empty() && page.cc.is_empty() && page.bcc.is_empty() {
        let count = match page.guard {
            Guard::NoRecipient(count) => count + 1,
            _ => 1,
        };
        page.guard = Guard::NoRecipient(count);
        return Ok(None);
    }
    if anyway == Anyway::No
        && let Some(lacking) = Lacking::of(&page.session.doc, page.attached.len(), &page.subject)
    {
        page.guard = Guard::Warn(lacking);
        return Ok(None);
    }
    // Larger than its server takes: said before Send, and held once, for Send Anyway or a
    // smaller picture size.
    if anyway == Anyway::No && super::sizing::over(page).is_some() {
        page.guard = Guard::TooLarge;
        return Ok(None);
    }
    page.guard = Guard::Clear;
    // A time that has gone is refused before anything is written, in the page's words.
    let leaves = super::later::leaves(page.when, now, zone, clock)?;
    // And a reminder that would come before the message leaves, the same way.
    let leaving = match leaves {
        Leaves::Now => now + grace,
        Leaves::At(at) => at,
    };
    let remind = page.remind.due(leaving, zone, clock)?;
    Ok(Some((leaves, remind)))
}

/// Send, if the guards allow it ([`plan`]), and a draft OpenPGP or S/MIME cannot sign or encrypt
/// as it asks says why in the warning bar. A plain draft is queued here, with `secrets` as the
/// keyring; a draft to be sealed comes back as [`Sent::Sealing`]. A send that leaves now waits
/// `grace` first ([`grace`]).
///
/// The page is borrowed only between awaits, so what is typed while the draft is written is not
/// lost.
pub async fn send(
    client: &Client,
    secrets: &Vault,
    mut page: Signal<Page>,
    anyway: Anyway,
    grace: jiff::SignedDuration,
    dated: Dated<'_>,
) -> Result<Sent, String> {
    let now = dated.now;
    let planned = plan(&mut page.write(), anyway, grace, &dated)?;
    let Some((leaves, remind)) = planned else {
        return Ok(Sent::Stopped);
    };
    let saved = save_shown(client, page, now).await?;
    // The draft the page was on is gone, and the words are in one of their own: what Send was
    // pressed on is not what is there now.
    if saved.id != page.peek().draft {
        page.write().notice = Some(mail_ui_model::copy::empty::DRAFT_KEPT_APART.to_owned());
        return Ok(Sent::Stopped);
    }
    let (protection, pictures) = {
        let page = page.peek();
        (page.protection, page.pictures)
    };
    if protection != Protection::None {
        let bar = super::seal::sealable(client, &saved, now).await?;
        page.write().seal_bar = bar.clone();
        if bar != SealBar::Clear {
            return Ok(Sent::Stopped);
        }
        page.write().seal_bar = SealBar::Sealing;
        return Ok(Sent::Sealing {
            going: Going {
                leaves,
                grace,
                pictures,
            },
            remind,
        });
    }
    page.write().seal_bar = SealBar::Clear;
    // Pictures made smaller are decoded and encoded again, which is no work for the thread that
    // draws: queued the way a sealed send is, with nothing to say while it is done.
    if pictures != PictureSize::Actual {
        return Ok(Sent::Sealing {
            going: Going {
                leaves,
                grace,
                pictures,
            },
            remind,
        });
    }
    let due = queue_reminding(
        client,
        secrets,
        mail_core::client::pgp::no_passphrase,
        saved.id,
        Going {
            leaves,
            grace,
            pictures: PictureSize::Actual,
        },
        remind,
        now,
    )
    .await
    .map_err(mail_ui_kit::remedy::told)?;
    Ok(folded(&mut page.write(), due, grace))
}

/// [`queue_reminding`] with no reminder, as the sealing tests queue.
#[cfg(any(test, feature = "testing"))]
pub async fn queue(
    client: &Client,
    secrets: &Vault,
    ask: impl Fn(email_crypto::openpgp::Fingerprint) -> Option<String> + Send + Sync + 'static,
    draft: DraftId,
    leaves: Leaves,
    now: Timestamp,
) -> Result<Timestamp, mail_core::client::compose::SendError> {
    let going = Going {
        leaves,
        grace: jiff::SignedDuration::from_secs(5),
        pictures: PictureSize::Actual,
    };
    queue_reminding(client, secrets, ask, draft, going, None, now).await
}

/// Queue the saved draft to leave as `going.leaves` says, after `going.grace` when that is now,
/// signed and encrypted as it asks, with `ask` for its OpenPGP key's passphrase. Returns when it may leave, or why not, typed: a key that
/// stayed locked is [`mail_core::client::compose::SendError::locked`]. For a draft to be sealed this reads
/// the keyring, and the window awaits it off the frame.
///
/// `remind` is held as the message's follow-up reminder until it has left (`mail_logic::follow_up`);
/// with none, a reminder an earlier send of the draft held goes. Its pictures go at `going.pictures`,
/// made smaller as the bytes are frozen unless that is [`PictureSize::Actual`].
pub(crate) async fn queue_reminding(
    client: &Client,
    secrets: &Vault,
    ask: impl Fn(email_crypto::openpgp::Fingerprint) -> Option<String> + Send + Sync + 'static,
    draft: DraftId,
    Going {
        leaves,
        grace,
        pictures,
    }: Going,
    remind: Option<Timestamp>,
    now: Timestamp,
) -> Result<Timestamp, mail_core::client::compose::SendError> {
    // The reminder is held in the commit that queues the send, so the two stand or fall together.
    let (leaves, due, at) = match leaves {
        // Right away is the grace period and Undo.
        Leaves::Now => (Leaves::Now, now + grace, now + grace),
        Leaves::At(at) => (Leaves::At(at), at, now),
    };
    client
        .compose()
        .queue_reminding(secrets, ask, (draft, pictures), (leaves, remind), at)
        .await?;
    match pictures {
        PictureSize::Actual => ledger(client).queued_at().remove(&draft),
        size => ledger(client).queued_at().insert(draft, size),
    };
    Ok(due)
}

/// The page once its draft is queued to leave at `due`, after `grace`: folding away.
pub fn folded(page: &mut Page, due: Timestamp, grace: jiff::SignedDuration) -> Sent {
    page.seal_bar = SealBar::Clear;
    page.phase = Phase::Folding;
    page.float = super::page::Float::Closed;
    Sent::Queued {
        draft: page.draft,
        due,
        when: page.when,
        grace,
    }
}

/// Undo a send: the queued submission is withdrawn and the draft is editable again.
pub(crate) async fn unsend(
    client: &Client,
    draft: DraftId,
    now: Timestamp,
) -> Result<Draft, String> {
    client
        .compose()
        .unsend(draft, now)
        .await
        .map_err(mail_ui_kit::remedy::told)
}
