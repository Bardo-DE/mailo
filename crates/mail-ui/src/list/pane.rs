//! The list pane.
//!
//! The search box, what the pane says when it has nothing to show, the rows, and the way to
//! ask for another page. Split from [`super::app`]. The queries stay in
//! `App`; this reads the memos it is handed rather than cloning their answers in the parent.

use crate::list::css;
use crate::list::page::{Dated, ListMore};
use crate::list::row::ListRow;
use crate::list::row::listed::{Drafted, Listed, due_place};
use crate::list::server_search::{Asked, found_threads};
use crate::list::view_groups::group_list;
use dioxus::prelude::*;
use mail_core::client::fetch::Link;
use mail_domain::AccountId;
use mail_domain::*;
use mail_logic::history::Opened;
use mail_ui_kit::common::classed;
use mail_ui_kit::data::{AccountRow, PAGE, syncs_nothing};
use mail_ui_kit::fetching::{Fetching, HasRows, ListFace, broken_why, list_face};
use mail_ui_kit::list_search::{Marking, RowHit, Scope, attached_hit, row_hit};
use mail_ui_kit::motion::{Ghost, Toast};
use mail_ui_kit::need::Need;
use mail_ui_kit::ops::{Writes, open_composer};
use mail_ui_kit::picks::PickBar;
use mail_ui_kit::press::on_primary;
use mail_ui_kit::provider_chip::AccountMark;
use mail_ui_kit::reauth::{SIGN_IN, SignAgain};
use mail_ui_kit::style as shared;
use mail_ui_kit::view::{Nothing, OwnPlace, PlaceId, Rows, Shell, Whole};
use mail_ui_kit::widgets::thread_height::{ThreadLines, thread_card_gap, thread_card_height};
use mail_ui_model::copy;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use ui_components::components::chrome::toolbar::view::Toolbar;
use ui_components::components::content::label::{Label, LabelStyle};
use ui_components::components::controls::button_model::{Bezel, ImagePosition};
use ui_components::components::lists::virtual_list::{RowHeight, VirtualList};
use ui_components::components::overlays::empty_state::EmptyForm;
use ui_components::prelude::*;
use ui_components::style::tokens::control_size::ControlSize;

mod first_sync;
pub mod quick;
mod status;
mod unsent;

use self::first_sync::FirstSyncRows;
use self::quick::{FilterButton, QuickRow};
use self::status::ListProgress;

/// A `SectionHeader`'s height: its eyebrow line and its padding (27.05 px drawn).
const HEADING_PITCH: f32 = 27.0;

/// How tall an item is: a row with `lines` of text, or a heading (`None`). Each is held to its
/// height (`style/list.css`), so a font that sets a line a fraction taller cannot push the rows
/// off the offsets the window is computed from. A row's is the UI kit's card `ThreadRow` with its
/// lines of text and the gap under it, both computed from the UI kit's own tokens, so a change to its
/// type scale moves the pitch with it. A row is as tall as what it draws: one with no snippet
/// leaves no gap where a snippet would be.
fn pitch(lines: Option<ThreadLines>) -> f32 {
    match lines {
        Some(lines) => thread_card_height(lines).0 + thread_card_gap().0,
        None => HEADING_PITCH,
    }
}

/// The rows the list mounts beyond the viewport, on each side. The `VirtualDom` fixtures
/// have no layout, so a viewport there is never measured and would show the overscan alone: they
/// ask for every row to be mounted ([`mount_every_row`]), and the windowing itself is tested on
/// Blitz.
const OVERSCAN: usize = 12;

/// How many rows below the viewport the list has left when it asks for the next page: a couple
/// of screens, so a fling reaches the page already read instead of the end of the list.
const PAGE_AHEAD: usize = 60;

static EVERY_ROW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(cfg!(test));

/// Mount every row of every list in this process: for fixtures that render without a layout.
pub fn mount_every_row() {
    EVERY_ROW.store(true, std::sync::atomic::Ordering::Relaxed);
}

fn overscan() -> usize {
    if EVERY_ROW.load(std::sync::atomic::Ordering::Relaxed) {
        usize::MAX / 2
    } else {
        OVERSCAN
    }
}

/// What a list item is, by identity: the same key on every render, so the UI kit's `VirtualList` keeps a
/// row where it is, plays an exit for one that stops being listed and an entrance for a new one.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Slot {
    /// A draft, by its id.
    Draft(String),
    /// A conversation in a search's top results.
    Top(ThreadId),
    /// A conversation in the date-ordered rows.
    Thread(ThreadId),
    /// A message in the date-ordered rows, while the place lists a message to a row.
    Message(MessageId),
    /// A band's title.
    Band(String),
    /// The heading over a search's top results.
    TopHeading,
    /// The heading over what a search of the server found.
    ServerHeading,
    /// A conversation a search of the server found that the list does not already hold.
    Server(ThreadId),
}

/// What the list holds to draw its items: each row's data and each heading's element, by key. A
/// row's element is made by [`Held::draw`] only when the list mounts it, so listing another page
/// costs the rows that page shows, not every row listed.
#[derive(Default)]
struct Held {
    rows: std::collections::HashMap<Slot, (Listed, bool)>,
    headings: std::collections::HashMap<Slot, Element>,
}

impl Held {
    /// `slot`'s element: a heading's as made, a row's by `make` from its data.
    fn draw(&self, slot: &Slot, make: impl FnOnce(Listed, bool) -> Element) -> Element {
        if let Some(heading) = self.headings.get(slot) {
            return heading.clone();
        }
        match self.rows.get(slot) {
            Some((listed, selection)) => make(listed.clone(), *selection),
            None => rsx! {},
        }
    }
}

/// A row of the date-ordered list: a conversation, or one message of it while the place lists a
/// message to a row. Grouped as its summary is ([`group_list`]).
struct Row {
    summary: ThreadSummary,
    message: Option<MessageId>,
    /// In History, when the conversation was opened: what it is banded by and what its row says.
    opened: Option<jiff::Timestamp>,
}

impl std::borrow::Borrow<ThreadSummary> for Row {
    fn borrow(&self) -> &ThreadSummary {
        &self.summary
    }
}

impl Dated for Row {
    fn date(&self) -> jiff::Timestamp {
        self.opened.unwrap_or(self.summary.last_date)
    }
}

/// `threads` as rows, each with its message when `messages` names one for every row, and with
/// when it was opened where `opened`, History's listing, holds it.
fn rows_of(threads: Vec<ThreadSummary>, messages: &[MessageId], opened: &[Opened]) -> Vec<Row> {
    let opened: HashMap<ThreadId, jiff::Timestamp> =
        opened.iter().map(|one| (one.thread, one.at)).collect();
    let singles = !messages.is_empty() && messages.len() == threads.len();
    threads
        .into_iter()
        .enumerate()
        .map(|(at, summary)| Row {
            opened: opened.get(&summary.id).copied(),
            summary,
            message: singles.then(|| messages[at]),
        })
        .collect()
}

/// The page depth that reads a whole list: no list holds more rows than it asks for.
const WHOLE: u32 = u32::MAX / PAGE;

/// The rows a list has read, and how far it is with them.
#[derive(Clone, Copy)]
pub(crate) struct Read {
    pub more: Memo<bool>,
    pub paging: Memo<bool>,
    pub current: Memo<bool>,
    pub threads: Memo<Vec<ThreadSummary>>,
    pub messages: Memo<Vec<MessageId>>,
}

/// Do `what` to the whole list, not only the pages read: now if every row of it is, else once
/// it is read to its end.
pub(crate) fn on_whole_list(
    mut shell: Signal<Shell>,
    mut pages: Signal<u32>,
    read: Read,
    what: Whole,
) {
    // Rows that still answer the last question are not this one's, however many there are.
    if (read.more)() || (read.paging)() || !(read.current)() {
        shell.write().want_whole(what);
        pages.set(WHOLE);
    } else {
        on_listed(shell, &read.threads.peek(), &read.messages.peek(), what);
    }
}

/// `what`, done to `threads`, the whole list, each row its message of `messages` where the
/// place lists a message to a row.
fn on_listed(
    mut shell: Signal<Shell>,
    threads: &[ThreadSummary],
    messages: &[MessageId],
    what: Whole,
) {
    match what {
        Whole::SelectAll => {
            let ids: Vec<ThreadId> = threads.iter().map(|row| row.id).collect();
            shell.write().pick_all(&ids);
        }
        Whole::OpenLast => open_at(shell, threads, messages, threads.len().saturating_sub(1)),
    }
}

/// Open row `at` of `threads`, as a plain click on it does; where the list and the reader are not
/// shown together, only stand on it.
fn open_at(mut shell: Signal<Shell>, threads: &[ThreadSummary], messages: &[MessageId], at: usize) {
    let Some(row) = threads.get(at) else {
        return;
    };
    let message = messages.get(at).filter(|_| messages.len() == threads.len());
    if shell.peek().walks() {
        shell.write().rest_on(On::of(row.id, message.copied()));
        return;
    }
    match message {
        Some(message) => {
            shell.write().open_message(row.id, *message, at);
        }
        _ => shell.write().open(row.id),
    }
}

/// The conversations and drafts for wherever the shell is looking.
#[component]
pub fn ThreadList(
    shell: Signal<Shell>,
    pages: Signal<u32>,
    threads: Memo<Vec<ThreadSummary>>,
    /// Which message each of `threads` is, while the place lists a message to a row.
    messages: Memo<Vec<MessageId>>,
    /// In History, the listing `threads` are of, with when each was opened.
    opened: Memo<Option<Arc<[Opened]>>>,
    drafts: Memo<Vec<Draft>>,
    nothing: Memo<Nothing>,
    more: Memo<bool>,
    marking: Memo<Marking>,
    /// A search's top results, drawn above the date-ordered rows.
    top: Memo<Vec<ThreadSummary>>,
    /// Whether the next page has been asked for and is on its way.
    paging: Memo<bool>,
    /// Whether the rows answer the question asked now (`list_query::ListView::current`).
    current: Memo<bool>,
    /// Whether the sidebar is folded away; while it is, the header offers the way back.
    side: mail_ui_kit::side::Side,
    /// Which question the rows answer (`list_query::ListView::asked`).
    question: ReadSignal<u64>,
    /// Whether the client could not read the rows (`list_query::ListView::failed`).
    failed: Memo<bool>,
) -> Element {
    let every = mail_ui_kit::live::use_live(|| mail_core::client::query::Accounts);
    let rows = use_memo(move || {
        every
            .read()
            .value()
            .map(|accounts| mail_ui_kit::data::rows_of(accounts))
            .unwrap_or_default()
    });
    // What waited for the whole list is done once it is read to its end.
    use_effect(move || {
        if shell.read().wanted.is_none() || paging() || more() || !current() {
            return;
        }
        let what = shell.write().take_wanted();
        if let Some(what) = what {
            // Read, not peeked: a memo peeked is not brought up to what has just been drawn.
            on_listed(shell, &threads(), &messages(), what);
        }
    });
    // Each account's server asked for a searched line, and what it answered.
    let asked = use_signal(Vec::<Asked>::new);
    // What the servers found for the line shown that the list does not already hold, newest
    // first, as the client has each conversation now: kept read by the client, never looked up
    // here.
    let hits = use_memo(move || {
        let line = marking.read().line.clone();
        if line.is_empty() {
            return Vec::new();
        }
        let listed: Vec<ThreadId> = threads.read().iter().map(|t| t.id).collect();
        found_threads(&asked.read(), &shell.read().listed_scope(), &line, &listed)
    });
    let summaries =
        mail_ui_kit::live::use_live(move || mail_core::client::query::Summaries(hits()));
    // Only the hits asked for now: while the answer to a new line is read, the last one's is
    // not drawn under it.
    let found = use_memo(move || {
        let wanted = hits.read();
        summaries
            .read()
            .value()
            .map(|summaries| {
                summaries
                    .iter()
                    .filter(|summary| wanted.contains(&summary.id))
                    .cloned()
                    .collect::<Vec<ThreadSummary>>()
            })
            .unwrap_or_default()
    });
    let place = shell
        .read()
        .places
        .get(shell.read().selected)
        .map(|place| mail_ui_kit::view::place_name(place).to_owned())
        .unwrap_or_else(|| copy::titles::INBOX.to_owned());
    // Which place is listed, for what its empty list says. The Inbox's when nothing is chosen.
    let place_id = shell
        .read()
        .places
        .get(shell.read().selected)
        .map_or(PlaceId::Own(OwnPlace::Inbox), |place| place.id.clone());
    let names: BTreeMap<LabelId, String> = shell
        .read()
        .labels
        .iter()
        .map(|(name, id)| (*id, name.clone()))
        .collect();
    // Local folders are never synced: with only them in view the ⋯ has no Sync Now.
    let quiet = syncs_nothing(&rows(), shell.read().shown.space());
    // Said by the links of the accounts in view, and said of nothing when they have none.
    let fetching = try_consume_context::<Fetching>();
    let links: Vec<Link> = fetching
        .map(|fetching| {
            fetching
                .links_in_view(&shell.read())
                .into_iter()
                .map(|(_, link)| link)
                .collect()
        })
        .unwrap_or_default();
    let link_refs: Vec<&Link> = links.iter().collect();
    let accounts = rows();
    let highlight = marking.read().highlight.clone();
    let attached = marking.read().attached.clone();
    let listed = shell.read().listed_scope();
    // A row names its account only while the list shows more than one.
    let several = accounts
        .iter()
        .filter(|row| listed.shows(row.id.clone()))
        .count()
        > 1;
    // While a search is shown, each account in view with a server offers to search it from the
    // header. The offer stands as long as there is a line; the server is asked by itself only
    // once the local pages have run out.
    let line = marking.read().line.clone();
    let servers: Vec<(AccountId, String)> = if line.is_empty() {
        Vec::new()
    } else {
        accounts
            .iter()
            .filter(|row| listed.shows(row.id.clone()))
            .filter(|row| {
                row.syncing != mail_core::client::Syncing::Paused
                    && row.plan.incoming.caps().searchable
            })
            .map(|row| (row.id.clone(), row.shown()))
            .collect()
    };
    let automatic: Vec<(AccountId, String)> = if more() { Vec::new() } else { servers.clone() };
    crate::list::server_search::use_server_search(&line, &automatic, asked);
    let server_rows = found();
    // What is drafted, each read once for every row listed: the conversations with a reply that
    // has not left, and in Drafts, where each draft is kept.
    let replies = mail_ui_kit::live::use_live(move || {
        mail_core::client::query::UnsentReplies(shell.read().listing(PAGE).scope)
    });
    let sends = mail_ui_kit::live::use_live(move || {
        mail_core::client::query::Unsent(shell.read().listing(PAGE).scope)
    });
    let kept = mail_ui_kit::live::use_live(move || {
        let listing = shell.read().listing(PAGE);
        mail_core::client::query::DraftsKept(match listing.rows {
            Rows::Drafts => listing.scope,
            _ => mail_ui_kit::space::Scope::Accounts(Vec::new()),
        })
    });

    let state = use_hook(mail_ui_kit::motion::motion);
    let shown = rows_of(
        threads(),
        &messages.read(),
        opened.read().as_deref().unwrap_or_default(), // No listing outside History.
    );
    let keys: Vec<ThreadId> = shown.iter().map(|row| row.summary.id).collect();
    let picking = !shell.read().picked.chosen(&keys).is_empty();
    // What the header is: the selection's while anything is picked, else the search's while one
    // narrows the list and the panel is down, else the place's own.
    let head = if picking {
        Head::Picking
    } else {
        match crate::list::bar::affordance(&shell.read().search, &shell.read().bar) {
            // Toggles alone do not search: the line says it is the place that is narrowed.
            crate::list::bar::Affordance::Searching(_) if shell.read().narrowing().is_some() => {
                Head::Searching(Said {
                    text: place.clone(),
                    bad: false,
                })
            }
            crate::list::bar::Affordance::Searching(_) => {
                let looked: Vec<String> = accounts
                    .iter()
                    .filter(|row| listed.shows(row.id.clone()))
                    .map(AccountRow::shown)
                    .collect();
                Head::Searching(searched(
                    &marking.read().scope,
                    &place,
                    &looked,
                    accounts.len(),
                ))
            }
            crate::list::bar::Affordance::Idle => Head::Idle,
        }
    };
    let head_class = head.class();
    // Picked, or open with nothing picked: asked of the shell against what is listed. A
    // message's row is the open one only while it is the message the reader shows.
    let selection_of = |id: ThreadId, message: Option<MessageId>| {
        let current = shell.read();
        match message {
            Some(message) if !current.picked.any(&keys) => {
                current.on_row() == Some(On::Message(id, message))
            }
            _ => current.is_selected(id, &keys),
        }
    };
    if let Some(state) = state {
        let mut order = state.order;
        order.set(keys.clone());
        let mut messages = state.messages;
        messages.set(shown.iter().filter_map(|row| row.message).collect());
    }
    // The list's items, top to bottom: drafts, a search's top results, then the bands, then
    // what a search of the server found that the list does not hold. Only what a row's height
    // and place need is worked out here, for every row; what it draws (its model, its dress, its
    // element) is worked out by `row` for the rows the list mounts, so a new page costs the
    // rows it shows rather than every row listed.
    let mut order: Vec<Slot> = Vec::new();
    let mut held = Held::default();
    // Each row's lines, by its key: what its pitch is computed from. A heading has none.
    let snippets = shell.read().snippets.is_on();
    let mut lines: std::collections::HashMap<Slot, ThreadLines> = std::collections::HashMap::new();
    let composing = shell.read().composing;
    // Drawn again as a snooze runs out, which changes nothing a row is read from.
    let _ = mail_ui_kit::live::moved_for(mail_core::client::Watch::CLOCK);
    let now = jiff::Timestamp::now();
    let hours = mail_ui_kit::clock::hours();
    // Every row, a conversation or a draft, is the one `ListRow`, drawn from its `RowModel`.
    let mut push_row = |slot: Slot, listed: Listed, selection: bool, order: &mut Vec<Slot>| {
        lines.insert(slot.clone(), listed.lines(snippets));
        order.push(slot.clone());
        held.rows.insert(slot, (listed, selection));
    };
    // A draft is selected while its composer is open, or the keyboard rests on it.
    let resting = shell.read().draft_cursor.or(composing);
    for draft in drafts() {
        let selection = resting == Some(draft.id);
        let slot = Slot::Draft(draft.id.to_string());
        push_row(slot, Listed::Draft(draft), selection, &mut order);
    }
    let mut mail_row = |slot: Slot, row: Row, order: &mut Vec<Slot>| {
        let selection = selection_of(row.summary.id, row.message);
        let listed = match (row.message, row.opened) {
            (Some(message), _) => Listed::Message(row.summary, message),
            (None, Some(at)) => Listed::Opened(row.summary, at),
            (None, None) => Listed::Thread(row.summary),
        };
        push_row(slot, listed, selection, order);
    };
    let conversation = |summary: ThreadSummary| Row {
        summary,
        message: None,
        opened: None,
    };
    let strip = top();
    if !strip.is_empty() {
        let slot = Slot::TopHeading;
        order.push(slot.clone());
        held.headings.insert(slot, rsx! { div { class: css::band, SectionHeader { title: copy::headers::TOP_RESULTS.to_owned() } } });
        for summary in strip {
            mail_row(Slot::Top(summary.id), conversation(summary), &mut order);
        }
    }
    for band in group_list(
        shown,
        &shell.read().grouping(),
        shell.read().date_order(),
        &names,
        jiff::Timestamp::now(),
        &jiff::tz::TimeZone::system(),
    ) {
        if let Some(title) = band.title {
            let slot = Slot::Band(title.clone());
            order.push(slot.clone());
            held.headings.insert(
                slot,
                rsx! { div { class: css::band, SectionHeader { title } } },
            );
        }
        for row in band.threads {
            let slot = match row.message {
                Some(message) => Slot::Message(message),
                None => Slot::Thread(row.summary.id),
            };
            mail_row(slot, row, &mut order);
        }
    }
    if !server_rows.is_empty() {
        let slot = Slot::ServerHeading;
        order.push(slot.clone());
        held.headings.insert(slot, rsx! { div { class: css::band, SectionHeader { title: copy::headers::FROM_SERVER.to_owned() } } });
        for summary in server_rows {
            mail_row(Slot::Server(summary.id), conversation(summary), &mut order);
        }
    }
    let draft_at = resting.filter(|resting| drafts().iter().any(|draft| draft.id == *resting));
    let cursor = match shell.read().on_row() {
        _ if draft_at.is_some() => draft_at.map(|draft| Slot::Draft(draft.to_string())),
        Some(On::Message(_, message)) if order.contains(&Slot::Message(message)) => {
            Some(Slot::Message(message))
        }
        on => on.map(|on| Slot::Thread(on.thread())),
    };
    // Home and End are the list's ends, loaded or not. The arrows are the window's
    // (`ui::app`), so the list is given no `onselect` to move by.
    let onkeydown = move |event: KeyboardEvent| {
        if !event.modifiers().is_empty() || !event.default_action_enabled() {
            return;
        }
        match event.key().to_string().as_str() {
            "Home" => open_at(shell, &threads.peek(), &messages.peek(), 0),
            "End" => {
                let read = Read {
                    more,
                    paging,
                    current,
                    threads,
                    messages,
                };
                on_whole_list(shell, pages, read, Whole::OpenLast);
            }
            _ => return,
        }
        event.prevent_default();
        event.stop_propagation();
    };
    // Page Up and Page Down go a screenful on from the cursor, as the list measures one, and do
    // there what an arrow does. A heading landed on is passed over to the row under it.
    let paged = order.clone();
    let on_page = move |slot: Slot| {
        let row = paged
            .iter()
            .skip_while(|one| **one != slot)
            .find(|one| !matches!(one, Slot::Band(_) | Slot::TopHeading | Slot::ServerHeading));
        let mut shell = shell;
        match row {
            Some(Slot::Thread(thread)) => {
                let at = threads.peek().iter().position(|row| row.id == *thread);
                if let Some(at) = at {
                    open_at(shell, &threads.peek(), &messages.peek(), at);
                }
            }
            Some(Slot::Message(message)) => {
                let at = messages.peek().iter().position(|one| one == message);
                if let Some(at) = at {
                    open_at(shell, &threads.peek(), &messages.peek(), at);
                }
            }
            Some(Slot::Top(thread) | Slot::Server(thread)) => {
                if shell.peek().walks() {
                    shell.write().rest_on(On::Conversation(*thread));
                } else {
                    shell.write().open(*thread);
                }
            }
            Some(Slot::Draft(key)) => {
                let found = drafts()
                    .iter()
                    .find(|draft| draft.id.to_string() == *key)
                    .map(|draft| draft.id);
                shell.write().draft_cursor = found;
            }
            Some(Slot::Band(_) | Slot::TopHeading | Slot::ServerHeading) | None => {}
        }
    };
    // Return on a draft opens it: the arrows only rest there, and keep the keyboard.
    let pick_slot = move |slot: Slot| {
        let Slot::Draft(key) = slot else {
            // Return on a conversation's row stood on opens it.
            let mut shell = shell;
            shell.write().reopen();
            return;
        };
        let found = drafts()
            .iter()
            .find(|draft| draft.id.to_string() == key)
            .map(|draft| draft.id);
        if let Some(draft) = found {
            spawn(async move {
                let client = mail_ui_kit::live::client();
                #[expect(
                    clippy::let_underscore_must_use,
                    reason = "a refusal is the composer's to say (`open_composer` logs it)"
                )]
                let _ = open_composer(&client, shell, Writes::Draft(draft)).await;
            });
        }
    };
    // Windowed: only the rows near the viewport are mounted, so a folder of ten thousand draws as
    // cheaply as one of twenty. Each item's height is known before it is drawn — a mail or draft
    // row, or a heading — and each is held to it (`style/list.css`).
    let keys = order;
    let replies = replies.read().value().cloned();
    let kept = kept.read().value().cloned();
    let sends = sends.read().value().cloned();
    // In Snoozed and Waiting a row's time is when it comes back.
    let due_in = {
        let shell = shell.read();
        due_place(
            shell.places.get(shell.selected).map(|place| &place.source),
            shell.replaces_place(),
        )
    };
    let row = Callback::new(move |slot: Slot| {
        held.draw(&slot, |listed, selection| {
            let Dress { via, chips, hit } = match &listed {
                Listed::Thread(summary)
                | Listed::Message(summary, _)
                | Listed::Opened(summary, _) => {
                    let mut dress = dress(summary, &accounts, several, &shell.read(), &highlight);
                    if let Some(name) = attached.get(&summary.id) {
                        dress.hit = dress.hit.map(|hit| attached_hit(hit, name));
                    }
                    dress
                }
                Listed::Draft(_) => Dress::default(),
            };
            let model = listed.row(
                hit.as_ref(),
                due_in,
                snippets,
                now,
                &jiff::tz::TimeZone::system(),
                hours,
            );
            debug_assert_eq!(model.lines, listed.lines(snippets));
            let drafted = match &listed {
                // A message's own row stands for that message alone.
                Listed::Thread(summary) | Listed::Opened(summary, _) => replies
                    .as_ref()
                    .and_then(|replies| replies.get(&summary.id))
                    .map_or(Drafted::Nothing, |stands| {
                        Drafted::of_reply(*stands, now, &jiff::tz::TimeZone::system(), hours)
                    })
                    .over(
                        sends
                            .as_ref()
                            .and_then(|sends| unsent::of_thread(sends, summary.id)),
                    ),
                Listed::Message(..) => Drafted::Nothing,
                Listed::Draft(draft) => Drafted::of_draft(
                    &draft.state,
                    kept.as_ref().and_then(|kept| kept.get(&draft.id).copied()),
                )
                .over(
                    sends
                        .as_ref()
                        .and_then(|sends| unsent::of_draft(sends, draft.id)),
                ),
            };
            rsx! { ListRow { listed, model, shell, chips, via, selection, drafted } }
        })
    });
    let height = RowHeight::PerKey(Callback::new(move |slot: Slot| {
        Px(pitch(lines.get(&slot).copied()))
    }));
    let nothing_here = threads().is_empty() && drafts().is_empty() && found().is_empty();
    let has_rows = if nothing_here {
        HasRows::No
    } else {
        HasRows::Yes
    };
    // A server folder shown, and how fetching it on opening went.
    let folder = match &place_id {
        PlaceId::Folder(mailbox) => Some(mailbox.clone()),
        _ => None,
    };
    let folder_fetch = folder
        .as_ref()
        .zip(fetching)
        .map(|(mailbox, fetching)| fetching.folder(mailbox.account.clone(), &mailbox.path));
    let face = list_face(has_rows, &link_refs, &nothing(), folder_fetch.as_ref());
    // When no account can be loaded because one must sign in, the pane names that account and
    // offers the sign-in itself.
    let sign_in: Option<(String, Need)> = match &face {
        ListFace::CannotLoad(problem) => problem.need().and_then(|need| {
            let (id, _) = fetching?
                .needs_in_view(&shell.read())
                .into_iter()
                .find(|(_, waiting)| *waiting == need)?;
            rows()
                .into_iter()
                .find(|row| row.id == id)
                .map(|row| (row.shown(), need))
        }),
        _ => None,
    };
    // A reading that failed, of the accounts or of the rows, with nothing earlier to show: said,
    // not drawn as an empty mailbox.
    let unread = nothing_here
        && (failed() || matches!(*every.read(), mail_core::client::Snapshot::Failed { .. }));
    let phase = match &face {
        ListFace::Empty
        | ListFace::NoAccount
        | ListFace::NoMatch(_)
        | ListFace::Filtered
        | ListFace::FolderLoading
        | ListFace::FolderRefused(_)
            if unread =>
        {
            Phase::Failed {
                title: copy::status::CANNOT_LOAD.to_owned(),
                description: Some(copy::status::NOT_READ.to_owned().into()),
            }
        }
        ListFace::FirstSync => Phase::Loading(
            fetching
                .map(|fetching| fetching.op_in_view(&shell.read()))
                .unwrap_or_default(),
        ),
        ListFace::CannotLoad(problem) => Phase::Failed {
            title: copy::status::CANNOT_LOAD.to_owned(),
            description: Some(
                problem
                    .description(
                        sign_in
                            .as_ref()
                            .map_or(copy::errors::THIS_ACCOUNT, |(name, _)| name),
                        broken_why(&link_refs).as_deref(),
                    )
                    .into(),
            ),
        },
        // No pass of the account's is running for this: the folder is fetched on its own.
        ListFace::FolderLoading => Phase::Loading(Operation::Idle),
        ListFace::FolderRefused(why) => Phase::Failed {
            title: copy::status::CANNOT_LOAD.to_owned(),
            description: Some(why.clone().into()),
        },
        ListFace::Rows
        | ListFace::Empty
        | ListFace::NoMatch(_)
        | ListFace::Filtered
        | ListFace::NoAccount => Phase::Ready,
    };
    // Beside Retry in the failure `Loadable` draws, or instead of it, where Retry cannot help.
    let reauth = try_consume_context::<SignAgain>();
    let sign_in_action: Option<Element> = sign_in.clone().and_then(|(name, need)| {
        let reauth = reauth?;
        Some(rsx! {
            Button {
                label: SIGN_IN,
                common: mail_ui_kit::common::tagged("sign-in", "mailbox"),
                onclick: on_primary(move || reauth.ask(&name, need)),
            }
        })
    });
    let empty_form = match nothing() {
        Nothing::NoMatch(_) | Nothing::Filtered => EmptyForm::NoResults,
        Nothing::NoAccount | Nothing::EmptyFolder => EmptyForm::Empty,
    };
    // With no account the way out is a button, not a command to type; with the quick filter
    // leaving nothing, it is clearing it.
    let empty_action: Option<Element> = match nothing() {
        Nothing::NoAccount => Some(rsx! {
            Button {
                label: copy::controls::ADD_ACCOUNT,
                onclick: on_primary(mail_ui_kit::add_account::open),
            }
        }),
        Nothing::Filtered => Some(rsx! {
            Button {
                label: copy::controls::CLEAR_FILTER,
                onclick: on_primary(move || quick::clear(shell, pages)),
            }
        }),
        Nothing::NoMatch(_) | Nothing::EmptyFolder => None,
    };
    // A pass would not fetch a folder nothing follows: its own fetch is asked again.
    let refused_folder = matches!(face, ListFace::FolderRefused(_))
        .then_some(folder)
        .flatten();
    let retry = EventHandler::new(move |()| match (&refused_folder, fetching) {
        (Some(mailbox), Some(fetching)) => fetching.open_folder(mailbox.clone()),
        _ => mail_ui_kit::fetching::sync_now(&shell.read()),
    });
    // Over the empty list only while the list is what is drawn: a placeholder or a failure has
    // its own words and buttons.
    let listing = matches!(phase, Phase::Ready);
    rsx! {
        div { class: css::list_col,
            // The list's header is the UI kit's 52 px `Toolbar`: the place's title, New Message, the
            // quick filter's button, the search and a ⋯ for the rest (`page::ListMore`). How fresh the mail is, and any
            // warning, is the sidebar's sync mark's to say. While anything listed is picked, the
            // bar is the selection's: its count and its actions, and nothing else. While a search
            // narrows the list it is the search's: the search across it, the server search, Filter, Save as View and the ×.
            Toolbar::<()> {
                onpick: move |_| {},
                center: rsx! {
                    div { class: head_class,
                        // The sidebar's own toggle lives in its footer, which is gone with it.
                        if !side.in_column() {
                            Button {
                                bezel: Bezel::Toolbar,
                                size: ControlSize::Large,
                                image: ImagePosition::Only,
                                label: copy::aria::SHOW_SIDEBAR,
                                icon: Some(IconSource::Glyph(Icon::PanelLeft)),
                                title: Some(copy::tooltips::SHOW_SIDEBAR.to_owned()),
                                title_shortcut: mail_ui_kit::actions::tip_standard(keymap::StandardAction::ToggleSidebar),
                                onclick: on_primary(move || side.toggle()),
                            }
                        }
                        match head {
                            Head::Picking => rsx! { PickBar { shell, threads } },
                            Head::Searching(Said { text, bad }) => rsx! {
                                crate::list::bar::SearchHead { shell, pages, scope: text, bad, line: line.clone(), servers: servers.clone(), asked }
                            },
                            Head::Idle => rsx! { PlaceTools { shell, place: place.clone(), pages, syncs: !quiet, side } },
                        }
                    }
                },
            }
            // Unread, Starred and Has Attachments, while the Filter button shows them.
            QuickRow { shell, pages }
            NotDone { shell }
            unsent::NotSentYet { shell }
            // Only while the first mail comes: after it, how a sync goes is the sync mark's.
            if face == ListFace::FirstSync {
                ListProgress { shell }
            }
            // the UI kit's list: it keeps each row by its key, so a row that leaves plays its exit and
            // the rows below close the gap. A `Loadable` decides what the pane holds: outline rows
            // while the first mail comes, the failure when no account can be reached, else the
            // rows, which fade in when they arrive. Keyed by the question, so another place or
            // another search is a new list, from its top, not this one losing every row through
            // its exit.
            div { class: css::list, onkeydown,
                Loadable {
                    phase,
                    placeholder: rsx! {
                        FirstSyncRows {
                            lines: if snippets { ThreadLines::Three } else { ThreadLines::Two },
                        }
                    },
                    onretry: if sign_in.is_some() { None } else { Some(retry) },
                    action: sign_in_action,
                    VirtualList::<Slot> {
                        key: "{question}",
                        label: place.clone(),
                        keys,
                        row,
                        height,
                        overscan: Some(overscan()),
                        page_rows: PAGE_AHEAD,
                        cursor,
                        onpage: EventHandler::new(on_page),
                        // Where the keyboard goes when what had it is gone: a card closed over
                        // a row its action took away.
                        common: mail_ui_kit::common::tagged("focus-home", "list"),
                        // Only drafts are picked by Return here: a conversation's Return is the
                        // window's.
                        onpick: (!drafts().is_empty()).then(|| EventHandler::new(pick_slot)),
                        // The next page is asked for as the end of the list comes near.
                        near_end: move |()| {
                            if more() && !paging() {
                                pages += 1;
                            }
                        },
                    }
                    // Over the empty list, not under it: the list fills the pane, and what the
                    // pane says (and Clear Filter, Add Account) would be drawn past its end.
                    // Not while the rows drawn are the last question's: an empty one of those
                    // says nothing of the place just chosen.
                    if nothing_here && !unread && listing && current() {
                        div { class: css::list_empty,
                            EmptyState {
                                form: empty_form,
                                title: nothing().message(&place_id),
                                action: empty_action,
                            }
                        }
                    }
                }
            }
            Toast { shell }
            Ghost {}
        }
    }
}

/// What the list's header holds.
#[derive(Debug, Clone, PartialEq)]
enum Head {
    /// The place's title and tools, and the magnifier.
    Idle,
    /// The selection's count and actions.
    Picking,
    /// The search that narrows the list, and where it looks.
    Searching(Said),
}

impl Head {
    fn class(&self) -> String {
        match self {
            Head::Idle | Head::Picking => css::list_head.to_owned(),
            Head::Searching(_) => format!("{} {}", css::list_head, css::searching),
        }
    }
}

/// Where a search looks, as the end of the search shown says it, or why it cannot be run.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Said {
    text: String,
    /// The search cannot be run: said in the danger ink.
    bad: bool,
}

/// Where a search the list answered as `scope` looked. A search looks through every account in
/// view, whatever place is selected, so it is named by the one account `looked` at when the list
/// shows one of the `all` there are, and is all mail otherwise. A bare pattern matches only the
/// rows `place` had loaded; a pattern that does not compile says why ([`reason`]).
fn searched(scope: &Scope, place: &str, looked: &[String], all: usize) -> Said {
    let text = match (scope, looked) {
        (Scope::Invalid(why), _) => {
            return Said {
                text: reason(why),
                bad: true,
            };
        }
        (Scope::OverPage, _) => copy::status::searched_page_of(place),
        (Scope::Place | Scope::Searched, [one]) if all > 1 => copy::status::searched_in(one),
        (Scope::Place | Scope::Searched, _) => copy::status::SEARCHED_ALL_MAIL.to_owned(),
    };
    Said { text, bad: false }
}

/// Why a pattern does not compile, in the few words the end of the search has room for: the
/// `regex` crate's message draws the pattern and a caret over several lines and says why on its
/// last ("error: unclosed group").
fn reason(why: &str) -> String {
    let last = why
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty());
    let last = last.unwrap_or(why.trim());
    last.strip_prefix("error:")
        .unwrap_or(last)
        .trim()
        .to_owned()
}

/// Beside Drafts, how many drafts of the accounts listed are only on a server, when any are.
#[component]
fn ServerOnly(shell: Signal<Shell>) -> Element {
    let held = mail_ui_kit::live::use_live(move || {
        let listing = shell.read().listing(PAGE);
        mail_core::client::query::DraftsOnServerOnly(match listing.rows {
            Rows::Drafts => listing.scope,
            _ => mail_ui_kit::space::Scope::Accounts(Vec::new()),
        })
    });
    let count = held.read().value().map_or(0, |count| **count);
    if count == 0 {
        return rsx! {};
    }
    rsx! {
        mail_ui_kit::kept::ServerOnlyMark { count }
    }
}

/// What did not happen for the accounts shown ([`mail_core::client::query::NotDone`]), said until
/// the person puts it away.
#[component]
fn NotDone(shell: Signal<Shell>) -> Element {
    let kept = mail_ui_kit::live::use_live(move || {
        mail_core::client::query::NotDone(shell.read().listing(PAGE).scope)
    });
    let kept = kept
        .read()
        .value()
        .map_or_else(Vec::new, |kept| kept.to_vec());
    let Some(newest) = kept.first() else {
        return rsx! {};
    };
    // Refused changes are said together. With anything else among them the newest is said
    // alone, so that nothing is put away unread.
    let said = match kept.iter().all(|one| one.kind == Missed::Change) {
        true => kept.len(),
        false => 1,
    };
    let ids: Vec<_> = kept.iter().take(said).map(|one| one.id).collect();
    rsx! {
        InlineBanner {
            severity: Severity::Warn,
            text: copy::status::not_done(&newest.kind, said, newest.subject.as_deref()),
            detail: (!newest.why.is_empty()).then(|| TextLine::from(newest.why.clone())),
            common: classed(css::list_said),
            onclose: move |()| {
                let ticket = mail_ui_kit::live::client()
                    .act(mail_core::client::act::PutAway(ids.clone()));
                mail_ui_kit::motion::when_done(ticket, |put| {
                    if let Some(Err(why)) = put.map(|put| put.done) {
                        let why = mail_ui_kit::remedy::told(why);
                        mail_ui_kit::motion::tell(why, mail_ui_kit::motion::Follow::Nothing);
                    }
                });
            },
        }
    }
}

/// The header's own contents while nothing is picked and no search narrows the list: the place's
/// title, its tools, the magnifier and the ⋯ that closes the row.
#[component]
fn PlaceTools(
    shell: Signal<Shell>,
    place: String,
    pages: Signal<u32>,
    syncs: bool,
    side: mail_ui_kit::side::Side,
) -> Element {
    rsx! {
        div { class: css::list_title,
            Label { text: place, style: LabelStyle::Title, common: classed(shared::truncate) }
        }
        ServerOnly { shell }
        div { class: css::bar_tools,
            // Trash and Spam alone: everything in them, deleted forever, once asked.
            mail_ui_kit::destroy::EmptyButton { shell }
            // A search being typed can be kept as a view, and a view shown can be changed.
            if !shell.read().search.trim().is_empty() {
                Button {
                    bezel: Bezel::Toolbar,
                    size: ControlSize::Large,
                    image: ImagePosition::Only,
                    label: copy::aria::SAVE_AS_VIEW,
                    icon: Some(IconSource::Glyph(Icon::Plus)),
                    title: Some(copy::tooltips::SAVE_AS_VIEW.to_owned()),
                    onclick: on_primary(move || {
                        let search = shell.peek().search.clone();
                        crate::list::views::open_new(shell, &search);
                    }),
                }
            } else if let Some(view) = shell.read().saved_view().cloned() {
                Button {
                    bezel: Bezel::Toolbar,
                    size: ControlSize::Large,
                    image: ImagePosition::Only,
                    label: copy::aria::EDIT_VIEW,
                    icon: Some(IconSource::Glyph(Icon::Settings)),
                    title: Some(copy::tooltips::EDIT_VIEW.to_owned()),
                    onclick: on_primary(move || crate::list::views::open_edit(shell, &view)),
                }
            }
            Button {
                bezel: Bezel::Toolbar,
                size: ControlSize::Large,
                image: ImagePosition::Only,
                label: copy::aria::NEW_MESSAGE,
                icon: Some(IconSource::Glyph(Icon::Pen)),
                title: Some(copy::tooltips::NEW_MESSAGE.to_owned()),
                title_shortcut: mail_ui_kit::actions::tip_standard(keymap::StandardAction::New),
                onclick: on_primary(move || {
                    spawn(async move {
                        let client = mail_ui_kit::live::client();
                        // A refusal is the composer's to say (`open_composer` logs it).
                        #[expect(
                            clippy::let_underscore_must_use,
                            reason = "a refusal is the composer's to say (`open_composer` logs it)"
                        )]
                        let _ = open_composer(&client, shell, Writes::New).await;
                    });
                }),
            }
            // The quick filter's row, shown and hidden.
            FilterButton { shell, pages }
        }
        // The search, at the toolbar's trailing end where the Mac keeps it: a magnifier that
        // brings up the search panel. The ⋯ closes the row: Sort By, Group, Row Properties and
        // Sync Now.
        crate::list::bar::SearchBox { shell }
        ListMore { shell, syncs, side }
    }
}

/// What a row shows beside its summary: its account's mark, the label chips, the search marks.
/// A draft's is empty.
#[derive(Default)]
struct Dress {
    via: Option<AccountMark>,
    chips: Vec<String>,
    hit: Option<RowHit>,
}

/// `summary`'s dress. Its account is named only when `several` accounts are in view.
fn dress(
    summary: &ThreadSummary,
    accounts: &[AccountRow],
    several: bool,
    shell: &Shell,
    highlight: &mail_core::client::search::Highlight,
) -> Dress {
    let via = several
        .then(|| AccountMark::of(&summary.account, accounts))
        .flatten();
    Dress {
        via,
        chips: shell.label_names(&summary.labels),
        hit: row_hit(summary, highlight),
    }
}

#[cfg(test)]
mod tests;
