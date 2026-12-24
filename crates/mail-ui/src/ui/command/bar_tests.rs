//! The search panel as a person drives it: typing brings up the sections, the arrows move
//! across them, Return runs and Tab completes the highlighted row (or an operator being typed),
//! Tab on a person opens them, New Message to… writes to the person picked, Escape empties then closes the panel, ⌘K or the toolbar's magnifier summons it, the toolbar
//! shows a search the panel left behind, and the sidebar has no field of its own.

use super::pictures::{BarAlone, BarAloneProps, held};
use super::sections::{COMMANDS, PLACES, PLACES_AND_PEOPLE, RECENT};
use super::*;
use crate::ui::fixtures::{
    Seen, chord, dispatching, drain_seen, rebuild_into, settle_until, type_into, work,
};
use dioxus::core::{ElementId, NoOpMutations, VirtualDom};
use dioxus::html::input_data::keyboard_types::Modifiers;
use mail_core::client::testing::Store;
use mail_ui_kit::host::{Ask, Recorder};
use mail_ui_kit::view::{BarListing, BarOpen};
use mail_ui_model::copy::menus;
use std::sync::Arc;

/// The bar alone over the reference fixture, its field, and the fixture kept alive.
struct Alone<K = crate::ui::fixtures::Work> {
    dom: VirtualDom,
    field: ElementId,
    _kept: K,
}

async fn alone(recorder: &Recorder) -> Alone {
    let built = work().await;
    let store = built.store.clone();
    alone_over(recorder, store, built).await
}

/// The bar alone over `store`, holding `kept` for as long as the test runs.
async fn alone_over<K: 'static>(recorder: &Recorder, store: Arc<Store>, kept: K) -> Alone<K> {
    dispatching();
    let mut dom = VirtualDom::new_with_props(
        BarAlone,
        BarAloneProps {
            typed: String::new(),
        },
    )
    .with_root_context(crate::ui::fixtures::client(&store))
    .with_root_context(recorder.host());
    // The panel floats in the root's overlay, drawn the render after it asks.
    let seen = rebuild_into(&mut dom).merge(drain_seen(&mut dom));
    let field = *seen
        .all("aria-label", LABEL)
        .last()
        .expect("the panel's field");
    Alone {
        dom,
        field,
        _kept: kept,
    }
}

impl<K> Alone<K> {
    /// Type `text` as the field's whole value and wait until the panel answers it.
    async fn typed(&mut self, text: &str, landed: impl Fn(&str) -> bool) -> String {
        type_into(&mut self.dom, self.field, text);
        until(&mut self.dom, text, landed).await
    }

    fn key(&mut self, name: &'static str) {
        chord(&mut self.dom, name, Modifiers::empty(), self.field);
        self.dom.render_immediate(&mut NoOpMutations);
    }
}

/// Render until `landed` holds for the page, doing the window's work in between. The search
/// waits for the field to be still, then runs off the thread that draws.
pub(super) async fn until(
    dom: &mut VirtualDom,
    text: &str,
    landed: impl Fn(&str) -> bool,
) -> String {
    let start = std::time::Instant::now();
    loop {
        dom.render_immediate(&mut NoOpMutations);
        let page = dioxus_ssr::render(dom);
        if landed(&page) {
            return page;
        }
        assert!(
            start.elapsed() < std::time::Duration::from_secs(10),
            "after {text:?} the panel never showed what the test waits for:\n{page}"
        );
        #[expect(
            clippy::unused_result_ok,
            reason = "a timeout is how long the window is given to settle, not a failure"
        )]
        tokio::time::timeout(std::time::Duration::from_millis(200), dom.wait_for_work())
            .await
            .ok();
    }
}

/// Whether `page` says `needle`, in its markup or in its words: a row's matched characters are
/// marked, so "Sync now" is drawn as `<span>Sync</span> now`.
pub(super) fn has(page: &str, needle: &str) -> bool {
    page.contains(needle) || words(page).contains(needle)
}

/// `page` without its tags.
pub(super) fn words(page: &str) -> String {
    let mut out = String::with_capacity(page.len());
    let mut inside = false;
    for ch in page.chars() {
        match ch {
            '<' => inside = true,
            '>' => inside = false,
            ch if !inside => out.push(ch),
            _ => {}
        }
    }
    out
}

fn open(dom: &VirtualDom) -> Option<BarOpen> {
    dom.in_runtime(|| match &held().shell.peek().bar {
        Bar::Open(open) => Some(open.clone()),
        Bar::Closed => None,
    })
}

/// The draft the composer is open on, once the window has made it: the draft is written off the
/// frame, so the page waits for it.
async fn composing(dom: &mut VirtualDom) -> Option<mail_domain::DraftId> {
    let drafted = |dom: &VirtualDom| {
        dom.in_runtime(|| {
            held()
                .shell
                .peek()
                .composing
                .as_ref()
                .map(|open| open.draft)
        })
    };
    settle_until(
        dom,
        &mut Seen::default(),
        std::time::Duration::from_millis(50),
        std::time::Duration::from_secs(10),
        |dom| drafted(dom).is_some(),
    )
    .await;
    drafted(dom)
}

fn search(dom: &VirtualDom) -> String {
    dom.in_runtime(|| held().shell.peek().search.clone())
}

/// Typed text is the list's search: the panel names the commands it matches and draws none of
/// the mail, which the list shows.
#[tokio::test]
async fn typing_names_the_commands_and_leaves_the_mail_to_the_list() {
    let recorder = Recorder::default();
    let mut bar = alone(&recorder).await;
    let page = bar
        .typed("sync", |page| {
            has(page, &format!(">{COMMANDS}<")) && has(page, menus::SYNC_NOW)
        })
        .await;
    assert!(
        !has(&page, "Notes from the sync review"),
        "the panel drew mail:\n{page}"
    );
    assert_eq!(search(&bar.dom), "sync");
}

/// Nothing typed and nothing opened yet: the places, then the commands with their keys, and no
/// Recent. Recent is where the person was, not the newest mail, which the list already shows.
#[tokio::test]
async fn an_empty_bar_with_nothing_opened_offers_places_then_commands_and_no_recent() {
    let recorder = Recorder::default();
    let mut bar = alone(&recorder).await;
    let page = until(&mut bar.dom, "", |page| {
        has(page, menus::NEW_MESSAGE) && has(page, &format!(">{COMMANDS}<"))
    })
    .await;
    assert!(
        !has(&page, &format!(">{RECENT}<")),
        "Recent with nothing opened:\n{page}"
    );
    let text = words(&page);
    let places = text.find(PLACES).expect("no Places");
    let commands = text.find(COMMANDS).expect("no Commands");
    assert!(places < commands, "{text}");
    // Where mail is stored is one step away here, as the sidebar leaves it.
    for place in ["Inbox", "Sent", "Drafts", "Spam", "Trash"] {
        assert!(text[places..commands].contains(place), "no {place}: {text}");
    }
}

/// Whether the panel still lists what it lists with nothing typed: every row a typed test waits
/// for is there too, so it waits for this to go.
fn at_rest(page: &str) -> bool {
    has(page, &format!(">{PLACES}<"))
}

#[tokio::test]
async fn return_on_a_command_runs_it_on_the_search_there_was() {
    let recorder = Recorder::default();
    let mut bar = alone(&recorder).await;
    bar.typed("hide sidebar", |page| {
        has(page, menus::HIDE_SIDEBAR) && !at_rest(page)
    })
    .await;
    bar.key("Enter");
    assert!(
        bar.dom.in_runtime(|| *held().side_hidden.peek()),
        "Return on Hide sidebar left the sidebar"
    );
    // The panel is gone, the keyboard is the list's, and the command's name was never a search.
    assert_eq!(open(&bar.dom), None);
    assert_eq!(search(&bar.dom), "");
    assert!(
        recorder.asked().contains(&Ask::FocusApp),
        "{:?}",
        recorder.asked()
    );
}

#[tokio::test]
async fn the_arrows_move_across_the_sections_and_stop_at_the_ends() {
    let recorder = Recorder::default();
    let mut bar = alone(&recorder).await;
    // One letter that starts a place's name: places and commands both match it.
    let page = bar
        .typed("s", |page| {
            has(page, &format!(">{COMMANDS}<")) && has(page, &format!(">{PLACES_AND_PEOPLE}<"))
        })
        .await;
    let rows = page.matches("role=\"menuitem\"").count();
    assert!(rows >= 3, "too few rows to cross a section: {rows}\n{page}");
    let active = |bar: &Alone| open(&bar.dom).map(|open| open.active);
    assert_eq!(active(&bar), Some(0));
    bar.key("ArrowDown");
    bar.key("ArrowDown");
    assert_eq!(active(&bar), Some(2));
    bar.key("ArrowUp");
    assert_eq!(active(&bar), Some(1));
    for _ in 0..rows + 3 {
        bar.key("ArrowDown");
    }
    // The last row is a command, past the places: the arrows went from one section to the next.
    assert_eq!(active(&bar), Some(rows - 1));
    for _ in 0..rows + 3 {
        bar.key("ArrowUp");
    }
    assert_eq!(active(&bar), Some(0));
    // The arrows typed nothing.
    assert_eq!(search(&bar.dom), "s");
}

#[tokio::test]
async fn tab_completes_the_lit_row_and_an_operator() {
    let recorder = Recorder::default();
    let mut bar = alone(&recorder).await;
    bar.typed("settings", |page| {
        has(page, mail_ui_model::copy::menus::SETTINGS) && !at_rest(page)
    })
    .await;
    bar.key("Tab");
    assert_eq!(search(&bar.dom), menus::SETTINGS);
    assert!(open(&bar.dom).is_some(), "Tab closed the panel");
    // The start of an operator is completed first.
    bar.typed("lunch fr", |page| has(page, "from:")).await;
    bar.key("Tab");
    assert_eq!(search(&bar.dom), "lunch from:");
}

#[tokio::test]
async fn escape_empties_the_field_then_closes_the_panel() {
    let recorder = Recorder::default();
    let mut bar = alone(&recorder).await;
    bar.typed("sync", |page| has(page, menus::SYNC_NOW)).await;
    bar.key("Escape");
    assert_eq!(search(&bar.dom), "");
    assert!(
        open(&bar.dom).is_some(),
        "the first Escape closed the panel"
    );
    assert!(!recorder.asked().contains(&Ask::FocusApp));
    bar.key("Escape");
    assert_eq!(open(&bar.dom), None);
    assert!(
        recorder.asked().contains(&Ask::FocusApp),
        "the second Escape left the keyboard in the field: {:?}",
        recorder.asked()
    );
}

#[tokio::test]
async fn new_from_template_lists_the_templates_in_the_panel_and_starts_one() {
    let recorder = Recorder::default();
    let (store, dir) = crate::ui::fixtures::seeded().await;
    let mut bar = alone_over(&recorder, store.clone(), dir).await;
    let account = crate::ui::fixtures::acct_account();
    let client = crate::ui::fixtures::client(&store);
    let draft = client
        .compose()
        .draft_new(
            account.clone(),
            &[],
            "Weekly notes",
            "Here is what moved this week.",
            jiff::Timestamp::now(),
        )
        .await
        .unwrap_or_else(|why| panic!("a draft: {why}"));
    client
        .template()
        .save(draft.id, "Weekly", jiff::Timestamp::now())
        .await
        .unwrap_or_else(|why| panic!("a template: {why}"));
    // The row, not the field's own value, which holds the same words.
    let action = commands::FromTemplate.label();
    bar.typed(action, |page| {
        // The answer to the words typed, not the empty field's: the action leads its section.
        words(page).contains(&format!("{COMMANDS}{action}"))
    })
    .await;
    bar.key("Enter");
    let listing = open(&bar.dom).map(|open| open.listing);
    assert_eq!(listing, Some(BarListing::Templates(String::new())));
    let page = until(&mut bar.dom, "templates", |page| has(page, ">Weekly<")).await;
    assert!(has(&page, ">Templates<"), "{page}");
    // The list's search is what it was before the action's name was typed.
    assert_eq!(search(&bar.dom), "");
    bar.key("Enter");
    let opened = composing(&mut bar.dom)
        .await
        .unwrap_or_else(|| panic!("the draft did not open as a page"));
    let started = client
        .stored()
        .draft(opened)
        .await
        .unwrap_or_else(|why| panic!("{why}"));
    assert_eq!(started.subject, "Weekly notes");
    assert_eq!(open(&bar.dom), None);
}

#[tokio::test]
async fn command_k_in_the_panel_selects_what_is_typed() {
    let recorder = Recorder::default();
    let mut bar = alone(&recorder).await;
    bar.typed("sync", |page| has(page, menus::SYNC_NOW)).await;
    chord(&mut bar.dom, "k", crate::ui::fixtures::PRIMARY, bar.field);
    assert!(
        recorder.asked().contains(&Ask::FocusAll(FIELD)),
        "{:?}",
        recorder.asked()
    );
    assert_eq!(search(&bar.dom), "sync");
    assert!(open(&bar.dom).is_some(), "⌘K closed the panel");
}

/// The bar alone over the contact book's fixture: Daniel written to twice, Dana heard from once.
async fn over_the_book(recorder: &Recorder) -> Alone<tempfile::TempDir> {
    let (store, dir) = crate::ui::settings_tests::contacts::the_book().await;
    alone_over(recorder, store, dir).await
}

fn listing(bar: &Alone<impl Sized>) -> Option<BarListing> {
    open(&bar.dom).map(|open| open.listing)
}

/// Tab on a person opens them in the panel: what can be done with them under their name, then
/// the conversations they are in. Typing narrows the rows and leaves the list's search alone;
/// Escape empties the field, then goes back to the search as it was.
#[tokio::test]
async fn tab_on_a_person_opens_them() {
    use crate::ui::settings_tests::contacts::WRITTEN;
    use mail_ui_model::copy::headers;
    let recorder = Recorder::default();
    let mut bar = over_the_book(&recorder).await;
    bar.typed("daniel", |page| has(page, WRITTEN)).await;
    bar.key("Tab");
    let Some(BarListing::Person { person, typed }) = listing(&bar) else {
        panic!("Tab did not open the person: {:?}", listing(&bar));
    };
    assert_eq!(
        (
            person.address.as_str(),
            person.name.as_str(),
            typed.as_str()
        ),
        (WRITTEN, "Daniel Brook", "")
    );
    let page = until(&mut bar.dom, "Tab", |page| {
        has(page, &format!(">{}<", headers::WITH_THEM)) && has(page, "message 2")
    })
    .await;
    for words in [
        menus::NEW_MESSAGE,
        menus::COPY_ADDRESS,
        menus::MAIL_FROM,
        menus::MAIL_WITH,
        menus::ADD_TO_CONTACTS,
    ] {
        assert!(has(&page, words), "no {words:?}:\n{page}");
    }
    bar.typed("copy", |page| !has(page, menus::MAIL_FROM)).await;
    assert_eq!(
        search(&bar.dom),
        "daniel",
        "typing over a person changed the search"
    );
    bar.key("Escape");
    assert!(matches!(listing(&bar), Some(BarListing::Person { typed, .. }) if typed.is_empty()));
    bar.key("Escape");
    assert_eq!(listing(&bar), Some(BarListing::Search));
    assert_eq!(search(&bar.dom), "daniel");
}

/// Return on Mail With Them, in a person opened: the list's search is every conversation they
/// are in, and the panel goes.
#[tokio::test]
async fn a_persons_search_is_set_in_the_list() {
    use crate::ui::settings_tests::contacts::WRITTEN;
    let recorder = Recorder::default();
    let mut bar = over_the_book(&recorder).await;
    bar.typed("daniel", |page| has(page, WRITTEN)).await;
    bar.key("Tab");
    bar.typed("with", |page| {
        has(page, menus::MAIL_WITH) && !has(page, menus::COPY_ADDRESS)
    })
    .await;
    bar.key("Enter");
    assert_eq!(open(&bar.dom), None, "the panel stayed");
    assert_eq!(search(&bar.dom), mail_ui_kit::person::mail_with(WRITTEN),);
}

/// New Message to… lists the book's people; Return writes to the one lit, and the composer
/// opens on a draft to them.
#[tokio::test]
async fn new_message_to_writes_to_the_person_picked() {
    use crate::ui::settings_tests::contacts::HEARD;
    let recorder = Recorder::default();
    let (store, dir) = crate::ui::settings_tests::contacts::the_book().await;
    let mut bar = alone_over(&recorder, store.clone(), dir).await;
    let action = commands::WriteTo.label();
    bar.typed(action, |page| {
        words(page).contains(&format!("{COMMANDS}{action}"))
    })
    .await;
    bar.key("Enter");
    assert_eq!(listing(&bar), Some(BarListing::Recipient(String::new())));
    bar.typed("dana", |page| has(page, HEARD)).await;
    bar.key("Enter");
    // The name the book gives them is read before the panel goes.
    settle_until(
        &mut bar.dom,
        &mut Seen::default(),
        std::time::Duration::from_millis(20),
        std::time::Duration::from_secs(10),
        |dom| open(dom).is_none(),
    )
    .await;
    assert_eq!(open(&bar.dom), None, "the panel stayed");
    let draft = composing(&mut bar.dom).await.expect("no composer opened");
    let to: Vec<String> = crate::ui::fixtures::client(&store)
        .stored()
        .draft(draft)
        .await
        .unwrap_or_else(|why| panic!("the draft: {why}"))
        .to
        .into_iter()
        .map(|to| to.email.to_string())
        .collect();
    assert_eq!(to, [HEARD]);
}
