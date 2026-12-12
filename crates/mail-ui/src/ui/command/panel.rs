//! The search bar's panel, as data: the rows it lists for what it lists, and the answer they
//! are read from, searched for off the thread that draws while the panel is up.

use super::items::{restate_sidebar, rows_of, search_now};
use super::recent::Held;
use super::sections::{Destination, TEMPLATES, places_for, sections};
use dioxus::prelude::*;
use mail_core::client::Client;
use mail_core::client::search::Results;
use mail_domain::Template;
use mail_ui_kit::debounce::{Settled, use_debounced};
use mail_ui_kit::menu::{MenuItem, Right};
use mail_ui_kit::space::{Scope, SpaceId, Spaces};
use mail_ui_kit::template_list::every;
use mail_ui_kit::today::Today;
use mail_ui_kit::view::{Bar, BarListing, PlaceId, Shell, Source};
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
            None | Some(BarListing::Message) => Self::Nothing,
            Some(BarListing::Templates(_)) => Self::Templates,
            Some(BarListing::Search) => Self::Search,
            Some(BarListing::Recipient(typed)) => Self::Recipients(typed.clone()),
            Some(BarListing::Person { person, .. }) => Self::Card(person.address.clone()),
        }
    }
}

impl Reads {
    /// Read what `wanted` names: for Search, Recent as `space` has it in `today`, and whether a
    /// send is held for later on the accounts `scope` shows.
    async fn of(
        client: &Client,
        wanted: Wanted,
        today: &Today,
        space: SpaceId,
        scope: &Scope,
    ) -> Self {
        match wanted {
            Wanted::Nothing => Self::default(),
            Wanted::Templates => Self {
                templates: every(client).await,
                ..Self::default()
            },
            Wanted::Search => Self {
                recent: super::recent::held(client, today, space).await,
                scheduled: !crate::compose::composer::scheduled(client, scope)
                    .await
                    .is_empty(),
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
        }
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
        BarListing::Templates(typed) => super::templates::rows(&reads.templates, typed)
            .into_iter()
            .map(|row| MenuItem {
                group: Some(TEMPLATES.to_owned()),
                right: Right::None,
                ..row
            })
            .collect(),
        BarListing::Person { person, typed } => {
            super::person::rows(shell, person, reads.has_card, typed, threads)
        }
        BarListing::Recipient(typed) => super::person::recipients(&reads.recipients, typed),
        BarListing::Search => {
            let query = drawn.settled.text.as_str();
            let mut rows: Vec<MenuItem> = rows_of(&drawn.results, &drawn.names, query, keymap)
                .into_iter()
                .map(|row| restate_sidebar(row, sidebar, query))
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
    let scope = use_memo(move || shell.read().scope.clone());
    let _read = use_resource(move || {
        let _ = mail_ui_kit::live::moved_for(
            mail_core::client::Watch::THREADS
                | mail_core::client::Watch::DRAFTS
                | mail_core::client::Watch::CONTACTS,
        );
        let wanted = wanted();
        let scope = scope();
        let space = spaces.read().current().id;
        // A window with no Today (a test's) lists nothing it opened.
        let today = today.map(|today| today.read().clone()).unwrap_or_default();
        let client = mail_ui_kit::live::client();
        async move {
            let read = Reads::of(&client, wanted, &today, space, &scope).await;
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
