//! The search panel: Spotlight inside the window. ⌘K, or a press on the toolbar's search,
//! brings up a card at the top centre of the window holding a large search field, and under it
//! Recent, the places and the commands; typed, the places, people and commands the text names.
//!
//! What is typed is the list's search, so the mail it finds fills the list behind the card, and
//! the card shows none. Under the field, chips show the search's syntax while nothing is typed or
//! while the last word starts an operator, which Tab or a press on the chip completes; once the
//! search holds operators, the chips are those, each with a remove button that takes it out.
//! The card is the UI kit's `SearchField` in its card form (the field and its rows as one surface,
//! floated from the line at the top; a press outside it closes it, with no scrim). The rows show
//! at once (`Panel::Shown`) and the arrows stop at the ends (`stop_at_ends`); the keyboard stays in
//! the field, which moves the highlight and runs it, and mailo's [`super::keys`] completes it and
//! leaves. The rows are one answer to one settled
//! text: the search runs off the thread that draws once the field has been still for
//! [`QUIET`](mail_ui_kit::debounce::QUIET), and an answer to text a newer keystroke has replaced
//! is dropped, so Return runs a row on screen, not one from a query run afresh.

use super::items::{Chips, chips, complete_syntax, take_chip};
use super::keys::{BarKey, Plain, Step, Typed, bar_key, step};
use super::message;
use super::panel::{Drawn, Fetch, Reads, World, nothing_to_list, panel_rows};
use super::sections::{completion, lights};
use super::suggest::{nothing, suggestions};
use crate::ui::style::css;
use dioxus::prelude::*;
use mail_core::client::search::without_operator;
use mail_ui_kit::menu::anchor_at;
use mail_ui_kit::space::Spaces;
use mail_ui_kit::view::{Bar, BarListing, BarOpen, Shell};
use mail_ui_model::copy;
use ui_components::base::geometry::placement::{Align, Side};
use ui_components::components::fields::text_field_focus::FieldFocus;
use ui_components::focus::request::use_focus_request;
use ui_components::host::measure::MountedRef;
use ui_components::prelude::*;
use ui_components::style::tokens::control_size::ControlSize;

/// What the panel's field is called, to a screen reader and to a test.
pub(in crate::ui) const LABEL: &str = "Search mail and commands";

/// The panel, while it is up; and, always, the line across the top of the window it hangs from.
#[component]
pub(in crate::ui) fn Spotlight(
    shell: Signal<Shell>,
    pages: Signal<u32>,
    side_hidden: Signal<bool>,
    spaces: Signal<Spaces>,
) -> Element {
    let keys = use_keys();
    let drawn = use_signal(Drawn::default);
    let reads = use_signal(Reads::default);
    let threads = use_signal(Vec::new);
    let desk = try_use_context::<crate::compose::composer::Desk>();
    // What was opened and put aside, for Recent. The window provides it; a test may not.
    let today = try_use_context::<Signal<mail_ui_kit::today::Today>>();
    let mut top = use_signal(|| None::<MountedRef>);
    // The field selects what it holds as it mounts, and again after a press on a step chip,
    // which takes the keyboard from it: the next key typed replaces the words, as before it.
    let reselect = use_focus_request().with_select_all();
    let open = match &shell.read().bar {
        Bar::Open(open) => Some(open.clone()),
        Bar::Closed => None,
    };
    let sidebar = !side_hidden();
    let rows = open.as_ref().map_or_else(Vec::new, |open| {
        keys.with_keymap(|keymap| {
            let world = World {
                shell: &shell.read(),
                spaces: &spaces.read(),
                keymap,
                reads: &reads.read(),
                hours: mail_ui_kit::clock::hours(),
                threads: &threads.read(),
            };
            panel_rows(&world, &drawn.read(), &open.listing, sidebar)
        })
    });
    let ctx = Ctx {
        shell,
        pages,
        side_hidden,
        drawn,
        desk,
    };
    let line = rsx! {
        // The line the card hangs from, centred under it: the width of the window, a little
        // way down from its top, as Spotlight sits on the screen.
        div {
            class: css::spotlight_line,
            onmounted: move |event| top.set(Some(MountedRef(event.data()))),
        }
    };
    let Some(open) = open else {
        return line;
    };
    let text = field_text(&shell.read());
    // A search's chips act: an offered operator is typed with a press, and an operator the
    // search holds has a remove button that takes it out. The keyboard stays in the field. A
    // press acts on the field as it is then, and only while it still shows the chip pressed.
    let (tokens, on_token, on_token_remove) = match &open.listing {
        BarListing::Templates(_) | BarListing::Recipient(_) => (Vec::new(), None, None),
        // The person opened is the one chip; taking it out goes back to the search.
        BarListing::Person { person, .. } => (
            vec![person.shown().to_owned()],
            None,
            Some(EventHandler::new(move |_: usize| back(shell))),
        ),
        BarListing::Message => (
            message::chips(&shell.read()),
            Some(EventHandler::new(move |at: usize| {
                if message::press_chip(shell, at) {
                    reselect.request();
                }
            })),
            None,
        ),
        BarListing::Search => match chips(&text) {
            Chips::Offered(offered) => (
                offered.iter().map(|chip| (*chip).to_owned()).collect(),
                Some(EventHandler::new(move |at: usize| {
                    let typed = field_text(&shell.peek());
                    let Chips::Offered(now) = chips(&typed) else {
                        return;
                    };
                    if let Some(chip) = now.get(at).filter(|chip| offered.get(at) == Some(chip)) {
                        set_text(shell, pages, take_chip(&typed, chip));
                    }
                })),
                None,
            ),
            Chips::Held(held) => (
                held.clone(),
                None,
                Some(EventHandler::new(move |at: usize| {
                    let typed = field_text(&shell.peek());
                    let still =
                        matches!(chips(&typed), Chips::Held(now) if now.get(at) == held.get(at));
                    if let Some(left) = still.then(|| without_operator(&typed, at)).flatten() {
                        set_text(shell, pages, left);
                    }
                })),
            ),
        },
    };
    let (label, placeholder) = match &open.listing {
        BarListing::Message => (copy::aria::FIND_IN_MESSAGE, copy::fields::FIND),
        BarListing::Search => (LABEL, copy::fields::SEARCH_EVERYTHING),
        BarListing::Templates(_) => (LABEL, copy::menus::FIND_A_TEMPLATE),
        BarListing::Person { .. } => (LABEL, copy::fields::FIND),
        BarListing::Recipient(_) => (LABEL, copy::fields::ADD_A_PERSON),
    };
    // A person's acts and New Message to…'s people are a pick list: the first row is lit as
    // typing narrows it, so Return writes to the one named.
    let picking = matches!(
        open.listing,
        BarListing::Person { .. } | BarListing::Recipient(_)
    );
    // The highlighted row, by its key: the UI kit's cursor names a row by what picking it hands back.
    // Typed text lights a row only once it names it, or once a key or the pointer chose one.
    let lit = rows
        .get(open.active.min(rows.len().saturating_sub(1)))
        .filter(|row| picking || text.trim().is_empty() || open.moved || lights(row, &text))
        .map(|row| row.key.clone());
    let keyed = rows.clone();
    let keyed_on = rows.clone();
    // A list with nothing in it says why, on a line that cannot be picked.
    let items = match nothing_to_list(&reads.read(), &open.listing) {
        Some(said) if rows.is_empty() => vec![nothing(said)],
        _ => suggestions(&rows),
    };
    rsx! {
        {line}
        Fetch { shell, drawn, reads, spaces, today }
        super::person::Threads { shell, threads }
        SearchField::<String> {
            label: label.to_owned(),
            placeholder: placeholder.to_owned(),
            size: ControlSize::ExtraLarge,
            value: text,
            focus: FieldFocus::Controlled(reselect),
            tokens,
            on_token,
            on_token_remove,
            suggestions: vec![SuggestionSection::bare(items)],
            // The rows are the person's to run before a key is typed, and Escape on an empty field
            // is ours: it leaves the panel (or the templates), the rows staying until then.
            open: Panel::Shown,
            // Arrows stop at the first and last row, as `keys::step` has it.
            stop_at_ends: true,
            present: SuggestionsPresent::Card,
            // The highlight is the shell's (`BarOpen::active`), so a click, a key and the text
            // changing all move the one.
            cursor: SearchCursor::Is(lit),
            on_highlight: move |key: Option<String>| {
                if let Some(at) = key.and_then(|key| keyed.iter().position(|row| row.key == key)) {
                    set_active(shell, at);
                }
            },
            // The card hangs from the line across the top of the window; a press outside it
            // closes it, and the search stays what it was.
            place: Some(CardPlace {
                anchor: anchor_at(top()),
                placement: Placement::new(Side::Bottom, Align::Center),
            }),
            ondismiss: move |()| leave(shell),
            oninput: move |value: String| set_text(shell, pages, value),
            onpick: move |key: String| run_row(ctx, &key),
            // Return with no row lit: the search is what was asked for, and the list shows it.
            onsubmit: move |_: String| {
                // Return finds the next match in the message (`message::on_key`); the card stays.
                if !message::is_on(&shell.peek()) {
                    leave(shell);
                }
            },
            onkey: move |event: KeyboardEvent| on_key(ctx, keys, &keyed_on, event),
        }
    }
}

/// A key in the panel's field: what [`step`] decides, done.
fn on_key(ctx: Ctx, keys: Keys, rows: &[mail_ui_kit::menu::MenuItem], event: KeyboardEvent) {
    let shell = ctx.shell;
    // ⌘K again, ⌘F, ⌘G: the panel's field is in the UI kit's overlay, outside the window's own keys,
    // so it answers the chords itself. ⌘K selects what is typed so the next key replaces it;
    // ⌘F is the find in the message; ⌘G and Return step through its matches.
    if message::on_key(shell, ctx.pages, keys, &event) {
        return;
    }
    let plain = if event.modifiers().is_empty() {
        Plain::Yes
    } else {
        Plain::No
    };
    let Some(key) = bar_key(&event.key().to_string(), plain) else {
        return;
    };
    // Tab completes an operator the last word starts ("fr" to "from:") before it completes a row.
    let typed = field_text(&shell.peek());
    let listing = match &shell.peek().bar {
        Bar::Open(open) => open.listing.clone(),
        Bar::Closed => BarListing::Search,
    };
    if key == BarKey::Tab
        && listing == BarListing::Search
        && let Some(done) = complete_syntax(&typed)
    {
        event.prevent_default();
        event.stop_propagation();
        set_text(shell, ctx.pages, done);
        return;
    }
    // Return runs the highlighted row through the field's own pick, which the UI kit makes before it
    // lets this hear the key, so this only keeps the key from the window. The arrows are
    // the UI kit's too: they reach here only with no rows to move over, where they do nothing.
    if key == BarKey::Return {
        if !rows.is_empty() {
            event.prevent_default();
            event.stop_propagation();
        }
        return;
    }
    let typed = if field_text(&shell.peek()).is_empty() {
        Typed::Empty
    } else {
        Typed::Some
    };
    let active = match &shell.peek().bar {
        Bar::Open(open) => open.active,
        Bar::Closed => 0,
    };
    let done = step(key, active, rows.len(), typed);
    if done != Step::Pass || key == BarKey::Escape {
        // The window's own keys never hear a key the panel took: Escape is not also "close the
        // reader", Return not also "open in a window".
        event.prevent_default();
        event.stop_propagation();
    }
    match done {
        Step::Move(to) => set_active(shell, to),
        Step::Run(at) => {
            if let Some(row) = rows.get(at) {
                run_row(ctx, &row.key);
            }
        }
        Step::Complete(at) => {
            let Some(row) = rows.get(at) else {
                return;
            };
            // Tab on a person opens them, in the search's People and in New Message to….
            let names = match &listing {
                BarListing::Search => ctx.drawn.peek().names.clone(),
                BarListing::Recipient(_) => [(
                    row.key.trim_start_matches("person:").to_owned(),
                    row.name.clone(),
                )]
                .into(),
                BarListing::Person { .. } | BarListing::Templates(_) | BarListing::Message => {
                    return;
                }
            };
            match super::person::of_key(&row.key, &names) {
                Some(person) => super::person::open(shell, person),
                None if listing == BarListing::Search => {
                    set_text(shell, ctx.pages, completion(row));
                }
                None => {}
            }
        }
        Step::Clear => set_text(shell, ctx.pages, String::new()),
        Step::Leave => back(shell),
        Step::Pass => {}
    }
}

/// The signals a row's pick acts on.
#[derive(Clone, Copy)]
pub(super) struct Ctx {
    pub shell: Signal<Shell>,
    pub pages: Signal<u32>,
    pub side_hidden: Signal<bool>,
    pub drawn: Signal<Drawn>,
    /// Where a draft put aside comes back from, picked in Recent. Taken when the panel is made,
    /// as a handler may run outside the window's scope.
    pub desk: Option<crate::compose::composer::Desk>,
}

/// Run the row keyed `key`: a template while the panel lists them, nothing while it finds in the
/// message, else what the search's row does.
fn run_row(ctx: Ctx, key: &str) {
    let listing = match &ctx.shell.peek().bar {
        Bar::Open(open) => open.listing.clone(),
        Bar::Closed => BarListing::Search,
    };
    match listing {
        BarListing::Templates(_) => super::templates::run(ctx.shell, key),
        BarListing::Person { person, .. } => {
            super::person::run(ctx.shell, ctx.pages, &person, key);
        }
        BarListing::Recipient(_) => super::person::write(ctx.shell, key),
        BarListing::Message => {}
        BarListing::Search => {
            let choice = super::sections::choice_of(&ctx.drawn.peek().results, key);
            super::act(ctx, choice);
        }
    }
}

/// What the field shows: the templates' filter while the panel lists them, the find while it
/// finds in the message, else the search.
fn field_text(shell: &Shell) -> String {
    match &shell.bar {
        Bar::Open(BarOpen {
            listing:
                BarListing::Templates(typed)
                | BarListing::Recipient(typed)
                | BarListing::Person { typed, .. },
            ..
        }) => typed.clone(),
        Bar::Open(BarOpen {
            listing: BarListing::Message,
            ..
        }) => message::text(shell),
        Bar::Open(_) | Bar::Closed => shell.search.clone(),
    }
}

/// The field holds `text` now: typed, completed or cleared. The first row is highlighted again.
fn set_text(mut shell: Signal<Shell>, mut pages: Signal<u32>, text: String) {
    let mut write = shell.write();
    match &mut write.bar {
        Bar::Open(open) => {
            open.active = 0;
            open.moved = false;
            if let BarListing::Templates(typed)
            | BarListing::Recipient(typed)
            | BarListing::Person { typed, .. } = &mut open.listing
            {
                *typed = text;
                return;
            }
            if open.listing == BarListing::Message {
                message::retype(&mut write, text);
                return;
            }
        }
        Bar::Closed => {
            let before = write.search.clone();
            write.bar = Bar::Open(BarOpen::over(before));
        }
    }
    write.search = text;
    drop(write);
    pages.set(1);
}

fn set_active(mut shell: Signal<Shell>, to: usize) {
    if let Bar::Open(open) = &mut shell.write().bar {
        open.active = to;
        open.moved = true;
    }
}

/// Escape in an empty field: back to the search from the templates, a person or New Message
/// to…, else the panel goes and the keyboard goes back to the window.
fn back(shell: Signal<Shell>) {
    let mut shell = shell;
    if let Bar::Open(open) = &mut shell.write().bar
        && matches!(
            open.listing,
            BarListing::Templates(_) | BarListing::Person { .. } | BarListing::Recipient(_)
        )
    {
        open.listing = BarListing::Search;
        open.active = 0;
        return;
    }
    leave(shell);
}

/// The panel goes, whatever it listed, the search staying what was typed, and the keyboard goes
/// back to the window. A find typed empty is over, and one with words stays marked.
fn leave(mut shell: Signal<Shell>) {
    if shell.peek().bar != Bar::Closed {
        let mut write = shell.write();
        write.bar = Bar::Closed;
        if write
            .find
            .as_ref()
            .is_some_and(|finding| finding.find.query.trim().is_empty())
        {
            write.find = None;
        }
    }
    mail_ui_kit::host::Host::focus_app();
}
