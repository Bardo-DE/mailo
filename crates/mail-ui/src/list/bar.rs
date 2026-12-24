//! The search in the list's toolbar: a small affordance, not a field. A magnifier while the list
//! is not searched; while it is, the search itself across the whole header, with a way to keep it
//! as a view and a way to clear it, so the person sees the list is narrowed after the panel has
//! gone. A press on either brings up the panel ([`super::spotlight`]), as ⌘K does; nothing is
//! typed here.

use crate::list::css;
use crate::list::server_search::Asked;
use dioxus::prelude::*;
use mail_core::client::search;
use mail_domain::AccountId;
use mail_ui_kit::press::on_primary;
use mail_ui_kit::summon::summon;
use mail_ui_kit::view::{Bar, Shell};
use mail_ui_model::copy;
use ui_components::components::controls::button_model::{Bezel, ImagePosition};
use ui_components::components::controls::chip::{Chip, ChipVariant};
use ui_components::prelude::*;
use ui_components::style::icon::render::IconPx;
use ui_components::style::tokens::control_size::ControlSize;

/// What the toolbar's search is called, to a screen reader and to a test.
pub const BOX_LABEL: &str = "Search";

/// What the button that clears the search is called.
pub const CLEAR_LABEL: &str = copy::aria::CLEAR_SEARCH;

/// What the toolbar shows for the search: the magnifier alone, or the search being shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Affordance {
    /// Nothing searched: the magnifier.
    Idle,
    /// The list is narrowed by this search, and the panel is not up.
    Searching(String),
}

/// The affordance for the window's search and whether the panel is up. While the panel is up,
/// the panel shows what is typed; the toolbar keeps its magnifier.
pub fn affordance(search: &str, bar: &Bar) -> Affordance {
    match bar {
        Bar::Closed if !search.trim().is_empty() => Affordance::Searching(search.to_owned()),
        Bar::Closed | Bar::Open(_) => Affordance::Idle,
    }
}

/// A search as the header shows it: its operators as the panel's chips, in the order typed, and
/// the rest of the line as words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Terms {
    pub chips: Vec<String>,
    pub words: String,
}

/// `query` split as the header shows it. The operators are the ones the panel draws as chips
/// under its field (`items::chips` once a search is typed). Each is the parser's own reading of
/// the line (`search::Parsed`), so a word that merely contains an operator's text (`xfrom:ada`
/// before `from:ada`) stays a word; what is left keeps its order, its spaces closed up.
pub fn terms(query: &str) -> Terms {
    let parsed = search::parse(query, &jiff::tz::TimeZone::UTC, &mail_logic::query::unnamed);
    let words = parsed
        .rest_spans
        .iter()
        .map(|span| &query[span.clone()])
        .collect::<Vec<_>>()
        .join(" ");
    Terms {
        chips: parsed.operator_tokens,
        words,
    }
}

/// The toolbar's magnifier: a press brings up the panel.
#[component]
pub fn SearchBox(shell: Signal<Shell>) -> Element {
    let keys = mail_ui_kit::actions::tip_own(mail_ui_kit::actions::Own::Search);
    rsx! {
        div { class: css::bar,
            Button {
                bezel: Bezel::Toolbar,
                size: ControlSize::Large,
                image: ImagePosition::Only,
                label: BOX_LABEL,
                icon: Some(IconSource::Glyph(Icon::Search)),
                title: Some(BOX_LABEL.to_owned()),
                title_shortcut: keys,
                onclick: on_primary(move || summon(shell)),
            }
        }
    }
}

/// The list's header while a search narrows the list: the search, as the panel's field shows it
/// but at the toolbar's size, across the header, with where it looks at its end (`scope`, in the
/// danger ink when the search cannot be run); then the server search (an icon, or what the server said), Filter, Save as View and the × that clears it. A
/// press on the search brings the panel back over it.
#[component]
pub fn SearchHead(
    shell: Signal<Shell>,
    pages: Signal<u32>,
    /// Where the search looks, or why it cannot be run.
    scope: String,
    /// Whether `scope` says the search cannot be run.
    bad: bool,
    /// The settled line, and the accounts in view whose server can be asked for it.
    line: String,
    servers: Vec<(AccountId, String)>,
    asked: Signal<Vec<Asked>>,
) -> Element {
    let Terms { chips, words } = terms(&shell.read().search);
    rsx! {
        div {
            class: css::search_face,
            role: "button",
            tabindex: "0",
            "aria-label": copy::aria::EDIT_SEARCH,
            onclick: move |_| summon(shell),
            onkeydown: move |event: KeyboardEvent| {
                let key = event.key().to_string();
                if event.modifiers().is_empty() && matches!(key.as_str(), " " | "Enter") {
                    event.prevent_default();
                    event.stop_propagation();
                    summon(shell);
                }
            },
            span { class: css::search_glyph,
                IconView { source: IconSource::Glyph(Icon::Search), size: IconSize::Px(IconPx(16)) }
            }
            span { class: css::search_terms,
                for chip in chips {
                    Chip { variant: ChipVariant::Token, text: chip }
                }
                if !words.is_empty() {
                    span { class: css::search_words, "{words}" }
                }
            }
            span { class: if bad { format!("{} {}", css::search_scope, css::bad) } else { css::search_scope.to_owned() }, "{scope}" }
        }
        // Where the server can be asked, its button; and what it said.
        crate::list::server_search::ServerStrip { input: line, accounts: servers, asked }
        // A search is filtered as a place is, and the row it shows is the same.
        crate::list::pane::quick::FilterButton { shell, pages }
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
        Button {
            bezel: Bezel::Toolbar,
            size: ControlSize::Large,
            image: ImagePosition::Only,
            label: CLEAR_LABEL,
            icon: Some(IconSource::Glyph(Icon::X)),
            title: Some(CLEAR_LABEL.to_owned()),
            onclick: on_primary(move || clear(shell, pages)),
        }
    }
}

/// The search emptied, from the header's × or Esc in the list: the whole place listed again.
pub fn clear(mut shell: Signal<Shell>, mut pages: Signal<u32>) {
    shell.write().search = String::new();
    pages.set(1);
}

#[cfg(test)]
mod tests {
    use super::{Affordance, Asked, SearchHead, Terms, affordance, terms};
    use dioxus::prelude::*;
    use mail_ui_kit::view::{Bar, BarOpen, Shell};

    #[component]
    fn Searching() -> Element {
        let shell = use_signal(|| Shell {
            search: "lunch".to_owned(),
            ..Shell::default()
        });
        let pages = use_signal(|| 1_u32);
        let asked = use_signal(Vec::<Asked>::new);
        rsx! { SearchHead { shell, pages, scope: "Inbox".to_owned(), bad: false, line: "lunch".to_owned(), servers: Vec::new(), asked } }
    }

    /// A search shown is the list's header, and the Filter button stays in it.
    #[test]
    fn the_search_header_keeps_the_filter_button() {
        let mut dom = VirtualDom::new(Searching);
        dom.rebuild_in_place();
        let page = dioxus_ssr::render(&dom);
        assert!(page.contains(mail_ui_model::copy::aria::FILTER), "{page}");
    }

    #[test]
    fn the_toolbar_shows_the_search_only_while_the_panel_is_down() {
        let open = Bar::Open(BarOpen::over(String::new()));
        let cases: &[(&str, &str, &Bar, Affordance)] = &[
            ("nothing searched", "", &Bar::Closed, Affordance::Idle),
            ("only spaces", "  ", &Bar::Closed, Affordance::Idle),
            (
                "a search, panel down",
                "lunch",
                &Bar::Closed,
                Affordance::Searching("lunch".to_owned()),
            ),
            ("a search, panel up", "lunch", &open, Affordance::Idle),
        ];
        for (name, search, bar, want) in cases {
            assert_eq!(affordance(search, bar), *want, "{name}");
        }
    }

    #[test]
    fn the_header_draws_the_operators_as_chips_and_the_rest_as_words() {
        // A search, its chips and its words.
        type Case<'a> = (&'a str, &'a [&'a str], &'a str);
        let cases: &[Case] = &[
            ("lunch", &[], "lunch"),
            ("from:ada lunch", &["from:ada"], "lunch"),
            (
                "lunch  from:ada  on friday",
                &["from:ada"],
                "lunch on friday",
            ),
            (
                "is:unread subject:\"lunch plans\" ada",
                &["is:unread", "subject:\"lunch plans\""],
                "ada",
            ),
            ("from:ada", &["from:ada"], ""),
            // A word that holds an operator's text is a word; the operator is the token itself.
            ("xfrom:ada from:ada", &["from:ada"], "xfrom:ada"),
            (
                "from:ada OR from:bob lunch",
                &["from:ada OR from:bob"],
                "lunch",
            ),
            ("a from:ada | from:bob b", &["from:ada OR from:bob"], "a b"),
            (
                "-from:ada \"lunch on friday\" subject:\"a b\" to:bob",
                &["-from:ada", "subject:\"a b\"", "to:bob"],
                "\"lunch on friday\"",
            ),
        ];
        for (query, chips, words) in cases {
            let want = Terms {
                chips: chips.iter().map(|chip| (*chip).to_owned()).collect(),
                words: (*words).to_owned(),
            };
            assert_eq!(terms(query), want, "{query}");
        }
    }
}
