//! A link's destination in Peek: what the link said, the site it goes to and its whole address,
//! read through the same honesty check as the link pill (`mail_logic::trust::destination`), so a
//! link whose text names another site says so before anyone goes there. Nothing is fetched to
//! draw it: the card is the address, read, and Open Link is the only way to the page.

use crate::reader::css;
use dioxus::prelude::*;
use mail_logic::trust::Destination;
use ui_components::base::text::base::dir_of;
use ui_components::components::controls::button_model::Answers;
use ui_components::prelude::*;
use ui_components::style::appearance::peek::PeekMode;
use ui_components::style::icon::family::PlateFamily;
use ui_components::style::icon::render::IconPx;

use mail_ui_kit::view::{LinkCard, LinkQuestion, Shell};
use mail_ui_model::copy;

/// What the card says of a link: a title, the site, and a warning when the text lies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Said {
    pub title: String,
    pub site: String,
    pub warning: Option<String>,
}

/// What the card says of `card`. The title is the link's own text when it has some that is not
/// just its address; else the site.
pub(super) fn said(card: &LinkCard) -> Said {
    let (site, warning) = match mail_logic::trust::destination(&card.text, &card.href) {
        Destination::Web { registered, .. } => (registered, None),
        Destination::Lies { goes_to, claims } => {
            let warning = copy::errors::link_goes_elsewhere(&goes_to, &claims);
            (goes_to, Some(warning))
        }
        Destination::Other(href) => (
            href.split_once(':')
                .map_or(href.as_str(), |(_, rest)| rest)
                .to_owned(),
            None,
        ),
    };
    let text = card.text.trim();
    let title = if text.is_empty() || text == card.href || text == site {
        site.clone()
    } else {
        text.to_owned()
    };
    Said {
        title,
        site,
        warning,
    }
}

/// Go where the link goes, as a click on it would: asked about first when its text names
/// another site, else through the window's frames' opener, which takes only an address already
/// checked.
pub(super) fn open(card: &LinkCard, shell: Signal<Shell>) {
    let mut shell = shell;
    if let Some(question) = LinkQuestion::of(&card.text, &card.href) {
        shell.write().link_question = Some(question);
    } else if let Some(menus) = try_consume_context::<mail_ui_kit::original::FrameMenus>() {
        menus.open(&card.href);
    }
}

/// Peek on a link. Mounted while `Shell::preview` is a link.
#[component]
pub(super) fn LinkPeek(card: LinkCard, shell: Signal<Shell>) -> Element {
    let Said {
        title,
        site,
        warning,
    } = said(&card);
    let href = card.href.clone();
    rsx! {
        ui_components::components::app::peek::Peek {
            mode: PeekMode::Center,
            label: copy::aria::LINK_DESTINATION.to_owned(),
            onclose: move |()| super::close(shell),
            div { class: "{css::peek_body} {css::peek_link}",
                IconView {
                    source: IconSource::Glyph(Icon::Link),
                    size: IconSize::Px(IconPx(64)),
                    plate: Some(if warning.is_some() { PlateFamily::Red } else { PlateFamily::Blue }),
                }
                h2 { class: css::peek_link_title, dir: dir_of(&title), "{title}" }
                p { class: css::peek_link_site, "{site}" }
                p { class: css::peek_link_url, {mail_ui_kit::hover::url_spans(&href)} }
                if let Some(warning) = warning {
                    InlineBanner { severity: Severity::Warn, text: warning }
                }
                div { class: css::peek_link_actions,
                    Button {
                        label: copy::controls::COPY_LINK.to_owned(),
                        onclick: mail_ui_kit::press::on_primary({
                            let href = href.clone();
                            move || super::pressed(|| mail_ui_kit::host::Host::copy(&href))
                        }),
                    }
                    Button {
                        answers: Answers::Return,
                        label: copy::controls::OPEN_LINK.to_owned(),
                        title_shortcut: mail_ui_kit::actions::open_in_app_tip(),
                        onclick: mail_ui_kit::press::on_primary({
                            let card = card.clone();
                            move || {
                                open(&card, shell);
                                super::close(shell);
                            }
                        }),
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(text: &str, href: &str) -> LinkCard {
        LinkCard {
            text: text.to_owned(),
            href: href.to_owned(),
        }
    }

    /// What a card says for its text and its address. Whether a site is the one the text names
    /// is core's `trust::destination`; here is the title, the site and the warning drawn.
    #[test]
    fn a_link_says_its_text_the_site_it_goes_to_and_whether_they_differ() {
        let elsewhere = copy::errors::link_goes_elsewhere("attacker.test", "bank.com");
        let cases: &[(&str, &str, &str, &str, Option<&str>)] = &[
            (
                "the agenda",
                "https://docs.example.test/agenda",
                "the agenda",
                "example.test",
                None,
            ),
            // A bare address is titled by its site, not repeated.
            (
                "https://docs.example.test/agenda",
                "https://docs.example.test/agenda",
                "example.test",
                "example.test",
                None,
            ),
            (
                "https://bank.com",
                "https://bank-com.attacker.test/login",
                "https://bank.com",
                "attacker.test",
                Some(&elsewhere),
            ),
            (
                "",
                "mailto:ada@example.test",
                "ada@example.test",
                "ada@example.test",
                None,
            ),
        ];
        for (text, href, title, site, warning) in cases {
            let shown = said(&card(text, href));
            assert_eq!(
                (
                    shown.title.as_str(),
                    shown.site.as_str(),
                    shown.warning.as_deref()
                ),
                (*title, *site, *warning),
                "{text:?} {href:?}"
            );
        }
    }
}
