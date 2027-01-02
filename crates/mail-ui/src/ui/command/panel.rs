//! The search bar's panel, as data: the rows it lists for what it lists, and the answer they
//! are read from, searched for off the thread that draws while the panel is up.

use super::commands::{COMMANDS, Found, applies};
use super::items::{action_key, restate_sidebar, rows_of, search_now};
use super::recent::Held;
use super::sections::{Destination, TEMPLATES, places_for, sections};
use dioxus::prelude::*;
use mail_core::client::Client;
use mail_core::client::message::{Bodies, Looks};
use mail_core::client::search::Results;
use mail_domain::Template;
use mail_domain::ThreadId;
use mail_ui_kit::bin::Bin;
use mail_ui_kit::cache::use_looks;
use mail_ui_kit::debounce::{Settled, use_debounced};
use mail_ui_kit::menu::{MenuItem, Right};
use mail_ui_kit::space::{SpaceId, Spaces};
use mail_ui_kit::template_list::every;
use mail_ui_kit::today::Today;
use mail_ui_kit::view::{Bar, BarListing, PlaceId, Shell, Source};
use mail_ui_model::copy::{empty, help};
use std::collections::HashMap;

/// What the panel's rows are read from besides the answer.
pub(super) struct World<'a> {
    pub shell: &'a Shell,
    pub spaces: &'a Spaces,
    /// The window's keymap, for the hints beside the commands.
    pub keymap: &'a keymap::Keymap,
    /// What the rows need of the client, read while the panel is up ([`Fetch`]).
    pub reads: &'a Reads,
    /// How the person keeps the hours, for the times Recent's rows say.
    pub hours: mail_logic::when::HourCycle,
    /// The conversations of the person opened in the panel, once read.
    pub threads: &'a [mail_domain::ThreadSummary],
}

/// What the panel's rows read from the client, for the listing the panel is on: nothing of it
/// for a listing that reads none.
#[derive(Debug, Clone, Default)]
pub(super) struct Reads {
    /// Every template with the address it leaves from, while the panel lists templates.
    pub templates: Vec<(String, Template)>,
    /// What Recent lists, while the search is open.
    pub recent: Held,
    /// Whether a send is held for later in the Space shown, which is when Scheduled is a place.
    pub scheduled: bool,
    /// The book's people for what is typed, while the panel is New Message to….
    pub recipients: Vec<mail_logic::editor::Person>,
    /// Whether the book has a card for the person opened.
    pub has_card: bool,
    /// What the commands need of the client, while the search is open.
    pub found: Found,
    /// What these were read for; `None` before anything is, when an empty list says nothing
    /// yet.
    pub of: Option<Wanted>,
}

/// What a listing that has nothing to list says, once it has been read: `None` while it is being
/// read, and for a listing that is never empty.
pub(super) fn nothing_to_list(reads: &Reads, listing: &BarListing) -> Option<&'static str> {
    if reads.of.as_ref() != Some(&Wanted::of(Some(listing))) {
        return None;
    }
    match listing {
        BarListing::Templates(_) | BarListing::EditTemplates(_) if reads.templates.is_empty() => {
            Some(empty::NO_TEMPLATES)
        }
        BarListing::Templates(_) | BarListing::EditTemplates(_) => Some(empty::NO_TEMPLATE_MATCHES),
        BarListing::Recipient(_) => Some(empty::NO_ONE_FOUND),
        BarListing::Tips(_) => Some(help::NO_TIP_MATCHES),
        BarListing::Search | BarListing::Message | BarListing::Person { .. } => None,
    }
}

/// What a listing needs read, apart from what the typed text names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Wanted {
    Nothing,
    Templates,
    Search,
    Recipients(String),
    Card(String),
}

impl Wanted {
    /// What `listing` needs read.
    pub(super) fn of(listing: Option<&BarListing>) -> Self {
        match listing {
            None | Some(BarListing::Message | BarListing::Tips(_)) => Self::Nothing,
            Some(BarListing::Templates(_) | BarListing::EditTemplates(_)) => Self::Templates,
            Some(BarListing::Search) => Self::Search,
            Some(BarListing::Recipient(typed)) => Self::Recipients(typed.clone()),
            Some(BarListing::Person { person, .. }) => Self::Card(person.address.clone()),
        }
    }
}

/// What the commands need of the client: whether `open`'s newest message names a list's
/// address, whether it has a reminder or is reported as phishing, and which bins hold mail.
async fn found(client: &Client, looks: &Looks, shell: Shell) -> Found {
    let list_address = match shell.opened() {
        Some(open) => names_list(client, looks, open).await.then_some(open),
        None => None,
    };
    let reminded = match shell.opened() {
        Some(open) => reminds(client, open).await.then_some(open),
        None => None,
    };
    let reported = match shell.opened() {
        Some(open) => is_reported(client, open).await.then_some(open),
        None => None,
    };
    let mut filled = Vec::new();
    for bin in [Bin::Trash, Bin::Spam] {
        match client
            .stored()
            .threads(&shell.listed_scope(), &bin.query(1), jiff::Timestamp::now())
            .await
        {
            Ok(page) if !page.items.is_empty() => filled.push(bin),
            Ok(_) => {}
            Err(why) => log::warn!("search panel: a bin could not be read: {why}"),
        }
    }
    Found {
        list_address,
        reminded,
        reported,
        filled,
    }
}

/// Whether `thread` has a reminder set or come back.
async fn reminds(client: &Client, thread: ThreadId) -> bool {
    match client.stored().thread(thread).await {
        Ok(loaded) => loaded.summary.follow_up != mail_domain::FollowUp::Inactive,
        Err(why) => {
            log::warn!("search panel: the open conversation could not be read: {why}");
            false
        }
    }
}

/// Whether a message of `thread` is reported as phishing.
async fn is_reported(client: &Client, thread: ThreadId) -> bool {
    let messages = match client.stored().thread(thread).await {
        Ok(loaded) => loaded.messages,
        Err(why) => {
            log::warn!("search panel: the open conversation could not be read: {why}");
            return false;
        }
    };
    match client.phishing().reported(&messages).await {
        Ok(reported) => !reported.is_empty(),
        Err(why) => {
            log::warn!("search panel: reported messages: {why}");
            false
        }
    }
}

/// Whether the newest message of `thread` names its list's address (`List-Post`).
async fn names_list(client: &Client, looks: &Looks, thread: ThreadId) -> bool {
    let loaded = match client.stored().thread(thread).await {
        Ok(loaded) => loaded,
        Err(why) => {
            log::warn!("search panel: the open conversation could not be read: {why}");
            return false;
        }
    };
    let mut bodies: Bodies = Vec::with_capacity(loaded.messages.len());
    for id in loaded.messages {
        match client.stored().message(id).await {
            Ok(message) => bodies.push((id, message.body.raw())),
            Err(why) => log::warn!("search panel: a message could not be read: {why}"),
        }
    }
    client.looking(looks).post(thread, &bodies).await.is_some()
}

impl Reads {
    /// Read what `wanted` names: for Search, Recent as `space` has it in `today`, and whether a
    /// send is held for later on the accounts `scope` shows.
    async fn of(
        client: &Client,
        looks: &Looks,
        wanted: Wanted,
        today: &Today,
        space: SpaceId,
        shell: Shell,
    ) -> Self {
        let of = Some(wanted.clone());
        let read = match wanted {
            Wanted::Nothing => Self::default(),
            Wanted::Templates => Self {
                templates: every(client).await,
                ..Self::default()
            },
            Wanted::Search => Self {
                recent: super::recent::held(client, today, space).await,
                scheduled: !crate::compose::composer::scheduled(client, &shell.listed_scope())
                    .await
                    .is_empty(),
                found: found(client, looks, shell).await,
                ..Self::default()
            },
            Wanted::Recipients(typed) => Self {
                recipients: mail_ui_kit::book::suggest(client, typed.trim()).await,
                ..Self::default()
            },
            Wanted::Card(address) => Self {
                has_card: mail_ui_kit::book::card_of(client, &address).await.is_some(),
                ..Self::default()
            },
        };
        Self { of, ..read }
    }
}

/// The panel's rows for what it lists.
pub(super) fn panel_rows(
    world: &World,
    drawn: &Drawn,
    listing: &BarListing,
    sidebar: bool,
) -> Vec<MenuItem> {
    let World {
        shell,
        spaces,
        keymap,
        reads,
        hours,
        threads,
    } = world;
    match listing {
        // The find lists no rows: the reader marks what it finds.
        BarListing::Message => Vec::new(),
        BarListing::Tips(typed) => super::items::tip_rows(typed),
        BarListing::Templates(typed) | BarListing::EditTemplates(typed) => {
            super::templates::rows(&reads.templates, typed)
                .into_iter()
                .map(|row| MenuItem {
                    group: Some(TEMPLATES.to_owned()),
                    right: Right::None,
                    ..row
                })
                .collect()
        }
        BarListing::Person { person, typed } => {
            let space = &spaces.current().payload;
            super::person::rows(shell, person, reads.has_card, typed, threads, space)
        }
        BarListing::Recipient(typed) => super::person::recipients(&reads.recipients, typed),
        BarListing::Search => {
            let query = drawn.settled.text.as_str();
            let mut rows: Vec<MenuItem> = rows_of(&drawn.results, &drawn.names, query, keymap)
                .into_iter()
                .map(|row| restate_sidebar(row, sidebar, query))
                .filter(|row| {
                    COMMANDS
                        .iter()
                        .find(|command| action_key(**command) == row.key)
                        .is_none_or(|command| applies(*command, shell, &reads.found))
                })
                .collect();
            // Nothing typed: Recent leads, where the person was.
            if query.trim().is_empty() {
                let mut recent = super::recent::rows(&reads.recent, jiff::Timestamp::now(), *hours);
                recent.append(&mut rows);
                rows = recent;
            }
            // Scheduled is a place only while a send waits, as the sidebar draws it.
            let waiting = query.trim().is_empty() && reads.scheduled;
            let places: Vec<Destination> = shell
                .places
                .iter()
                .map(|place| Destination {
                    shown: shell.place_shown(place, shell.shown.space()),
                    name: mail_ui_kit::view::place_name(place).to_owned(),
                    icon: crate::ui::sidebar::place_icon(place),
                    // The VIPs, like the sidebar, only while someone is one.
                    at_rest: matches!(place.id, PlaceId::Own(_))
                        && (waiting || place.source != Source::Scheduled)
                        && (!mail_ui_kit::view::is_vips(place) || !shell.vips.is_empty()),
                })
                .collect();
            let names: Vec<String> = spaces.list().iter().map(|one| one.name.clone()).collect();
            let current = spaces.index_of(spaces.current().id).unwrap_or(0);
            let found = places_for(query, &places, &names, current);
            sections(rows, found, query)
        }
    }
}

/// One answer, and the settled text it answers.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Drawn {
    pub settled: Settled,
    pub results: Results,
    pub names: HashMap<String, String>,
}

impl Default for Drawn {
    /// No answer yet: a generation no debounce hands out, so the first settled text, even an
    /// empty one, is searched for.
    fn default() -> Self {
        Self {
            settled: Settled {
                generation: u64::MAX,
                text: String::new(),
            },
            results: Results::default(),
            names: HashMap::new(),
        }
    }
}

impl Drawn {
    /// Search for `settled`, reading the client.
    async fn of(client: &Client, settled: Settled) -> Self {
        let (results, names) = search_now(client, &settled.text, jiff::Timestamp::now()).await;
        Self {
            settled,
            results,
            names,
        }
    }
}

/// The search behind the panel, mounted while it is up: the field's text, once still, searched
/// off the thread that draws, and drawn only if no newer keystroke replaced it.
#[component]
pub(super) fn Fetch(
    shell: Signal<Shell>,
    drawn: Signal<Drawn>,
    reads: Signal<Reads>,
    spaces: Signal<Spaces>,
    today: Option<Signal<Today>>,
) -> Element {
    let wanted = use_memo(move || {
        Wanted::of(match &shell.read().bar {
            Bar::Open(open) => Some(&open.listing),
            Bar::Closed => None,
        })
    });
    let scope = use_memo(move || shell.read().listed_scope());
    let open = use_memo(move || shell.read().opened());
    let looks = use_looks();
    let _read = use_resource(move || {
        let _ = mail_ui_kit::live::moved_for(
            mail_core::client::Watch::THREADS
                | mail_core::client::Watch::DRAFTS
                | mail_core::client::Watch::CONTACTS,
        );
        let wanted = wanted();
        // Read for their moves alone: what is read is of the shell as it is then.
        let _ = (scope(), open());
        // A copy, so the read holds no borrow of the window's.
        let as_it_is = shell.peek().clone();
        let looks = looks.clone();
        let space = spaces.read().current().id;
        // A window with no Today (a test's) lists nothing it opened.
        let today = today.map(|today| today.read().clone()).unwrap_or_default();
        let client = mail_ui_kit::live::client();
        async move {
            let read = Reads::of(&client, &looks, wanted, &today, space, as_it_is).await;
            let mut reads = reads;
            reads.set(read);
        }
    });
    let debounced = use_debounced(shell, |shell| shell.search.clone());
    let _fetch = use_resource(move || {
        let settled = debounced.settled.read().clone();
        let client = mail_ui_kit::live::client();
        async move {
            if drawn.peek().settled == settled {
                return;
            }
            let done = Drawn::of(&client, settled).await;
            if debounced.is_latest(done.settled.generation) {
                let mut drawn = drawn;
                drawn.set(done);
            }
        }
    });
    rsx! {}
}
