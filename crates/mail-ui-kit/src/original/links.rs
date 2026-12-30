//! A link inside the Original frame on Blitz: the UI kit's `FrameLinks::intercept(..).with_hover(..)`.
//!
//! The frame never navigates (ds-native gives every frame document a navigation provider that
//! only reports the click), so a stranger's page is never loaded into the reader. The click
//! reaches mailo, which opens the address in the system browser, the way a link in the Reader
//! view opens: `http`, `https` and `mailto` only, through the same check the Reader view's links
//! are built with ([`mail_logic::reader::SafeUrl::link`]: no other scheme, no control or bidi characters,
//! and without the query parameters that only tell the sender who clicked). Anything else
//! (`file:`, `javascript:`, a `data:` document) does nothing.
//!
//! A link whose text names one site and goes to another ([`mail_logic::trust::destination`]) is
//! not opened by the press: the reader that drew the frame asks first ([`LinkAlert`]). A frame
//! of a message reported as phishing has no links at all ([`FrameMenus::shut`]).
//!
//! The pointer coming onto a link in a frame, or leaving it, is reported once per crossing with
//! the anchor's own text and where it goes. mailo reads the two as it reads a Reader view link
//! ([`mail_logic::trust::destination`]: the pill is loud when the text names somewhere else), so the
//! reader's link pill shows for a frame's links too ([`FramePill`]).
//!
//! A context menu asked over a link in a frame (a right click) is reported just before the
//! reader's own `oncontextmenu` for the same press, with where the link goes and where the
//! pointer is. It is kept, checked as a click is, until the reader takes it for its Copy Link
//! menu ([`FrameMenus`]).
//!
//! A click on an image in a frame (not inside a link, which is the link's click) is reported with
//! the frame's tag and the `src` the image was drawn from. The reader that drew the frame opens
//! it in Peek when it is one of that message's own parts ([`FrameImages`]).

use super::Holder;
use crate::view::{LinkQuestion, Shell};
use dioxus::prelude::*;
use mail_domain::MessageId;
use mail_logic::reader::SafeUrl;
use mail_logic::trust::{Destination, destination};
use mail_ui_model::copy;
use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::watch;
use ui_blitz::{FrameImageClick, FrameLink, FrameLinkHover, FrameLinkMenu, FrameLinks, HoverPhase};
use ui_components::components::overlays::alert_model::{AlertButton, AlertRole, AlertStyle};
use ui_components::prelude::{Alert, Common, Point, TextLine};

/// Whatever opens a link: the system browser in the window, a recorder in a test.
pub trait Browse: Send + Sync + 'static {
    /// Open `url`, already checked, or say why nothing opened it.
    fn open(&self, url: &str) -> Result<(), String>;
}

/// The system browser, as the Add account sheet's sign-in opens it.
#[derive(Debug)]
pub struct System;

impl Browse for System {
    fn open(&self, url: &str) -> Result<(), String> {
        webbrowser::open(url).map_err(|why| why.to_string())
    }
}

/// A link in a frame the pointer is on: what its anchor says and where it goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pointed {
    pub text: String,
    pub href: String,
}

/// The link under the pointer in any Original frame, as the window's root context. the UI kit reports
/// a crossing on the UI thread, outside any component; the reader's pill hears it here
/// (`ui/hover`). Cloning shares it.
#[derive(Clone)]
pub struct FramePill(watch::Receiver<Option<Pointed>>);

impl std::fmt::Debug for FramePill {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FramePill")
    }
}

impl FramePill {
    /// A pill no link is under yet, and the sender the UI kit's hover handler writes to.
    pub fn new() -> (FramePill, watch::Sender<Option<Pointed>>) {
        let (sender, receiver) = watch::channel(None);
        (FramePill(receiver), sender)
    }

    /// Wait for the next crossing and return the link the pointer is on after it, if any; `None`
    /// once the frames' reporter is gone for good.
    pub async fn next(&mut self) -> Option<Option<Pointed>> {
        self.0.changed().await.ok()?;
        Some(self.0.borrow_and_update().clone())
    }
}

/// A link a context menu was asked over in a frame: where it goes, as a click on it would open
/// it ([`SafeUrl::link`]), and where the pointer is, in the window's coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct LinkAsked {
    pub href: String,
    /// What the anchor said (its title when it has no text): what Preview Link's card is titled.
    pub text: String,
    pub at: Point,
    /// The frame's tag (`Holder::tag`): which message the link is in.
    pub tag: Option<String>,
}

/// A link pressed in a frame that has to be asked about first, and the frame it is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asking {
    pub tag: Option<String>,
    pub question: LinkQuestion,
}

/// The questions about pressed links, heard by the reader that drew the frame.
#[derive(Debug, Clone)]
pub struct Questions(watch::Receiver<Option<Asking>>);

impl Questions {
    /// Wait for the next one; `None` once the frames' reporter is gone for good.
    pub async fn next(&mut self) -> Option<Asking> {
        loop {
            self.0.changed().await.ok()?;
            if let Some(asking) = self.0.borrow_and_update().clone() {
                return Some(asking);
            }
        }
    }
}

/// The last context menu asked over a link in any Original frame, until the reader's own
/// `oncontextmenu` for the same press takes it, as the window's root context. the UI kit reports it
/// on the UI thread, outside any component. Taken, not read: a right click that lands on no link
/// reports nothing, and must not find the last link's menu still waiting. Cloning shares it.
#[derive(Clone)]
pub struct FrameMenus {
    asked: Arc<Mutex<Option<LinkAsked>>>,
    browse: Arc<dyn Browse>,
    question: watch::Sender<Option<Asking>>,
    /// Told each time a link was pressed and no browser opened it.
    unopened: watch::Sender<()>,
    /// The tags of the frames whose links do nothing.
    shut: Arc<Mutex<HashSet<String>>>,
}

impl std::fmt::Debug for FrameMenus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FrameMenus")
    }
}

impl FrameMenus {
    /// Menus whose Open Link `browse` opens, as a click on the link would.
    pub fn new(browse: Arc<dyn Browse>) -> Self {
        FrameMenus {
            asked: Arc::default(),
            browse,
            question: watch::Sender::new(None),
            unopened: watch::Sender::new(()),
            shut: Arc::default(),
        }
    }

    /// The questions asked from now on.
    pub fn questions(&self) -> Questions {
        Questions(self.question.subscribe())
    }

    /// The links of `holder`'s frames of `messages`, and of no other of its frames, do nothing:
    /// those messages were reported as phishing. An empty list opens all of them again.
    pub fn shut(&self, holder: Holder, messages: &[MessageId]) {
        let mut shut = self.shut.lock().unwrap_or_else(PoisonError::into_inner);
        shut.retain(|tag| Holder::of_tag(tag).is_none_or(|(by, _)| by != holder));
        shut.extend(messages.iter().map(|message| holder.tag(*message)));
    }

    fn is_shut(&self, tag: Option<&str>) -> bool {
        let shut = self.shut.lock().unwrap_or_else(PoisonError::into_inner);
        tag.is_some_and(|tag| shut.contains(tag))
    }

    /// The person pressed a link reading `text` that goes to `href`, already checked
    /// ([`SafeUrl::link`]), in the frame tagged `tag`: opened, unless its text names another
    /// site, when the frame's reader asks first.
    pub fn follow(&self, tag: Option<&str>, text: &str, href: &str) {
        if self.is_shut(tag) {
            return;
        }
        match LinkQuestion::of(text, href) {
            Some(question) => {
                self.question.send_replace(Some(Asking {
                    tag: tag.map(str::to_owned),
                    question,
                }));
            }
            None => self.open(href),
        }
    }

    /// The link the press that is opening a context menu was on, if any.
    pub fn take(&self) -> Option<LinkAsked> {
        self.asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// A menu asked over `menu`'s link: kept when a click could follow it, else forgotten (a
    /// `javascript:` or `file:` link has nothing a reader may copy or open).
    fn ask(&self, menu: FrameLinkMenu) {
        let text = if menu.text.trim().is_empty() {
            menu.title.clone().unwrap_or_default()
        } else {
            menu.text.clone()
        };
        let tag = menu.tag.as_ref().map(|tag| tag.as_str().to_owned());
        let asked = SafeUrl::link(&menu.href)
            .filter(|_| !self.is_shut(tag.as_deref()))
            .map(|url| LinkAsked {
                href: url.as_str().to_owned(),
                text,
                at: menu.at,
                tag,
            });
        *self.asked.lock().unwrap_or_else(PoisonError::into_inner) = asked;
    }

    /// Open `href`, already checked, without asking: the person has answered, or there is
    /// nothing to ask.
    pub fn open(&self, href: &str) {
        if let Err(why) = self.browse.open(href) {
            log::warn!("no browser opened a link: {why}");
            self.unopened.send_replace(());
        }
    }
}

/// An image clicked in a frame: the tag of the frame it is in (`Holder::tag`, written by mailo
/// on the `iframe`) and the `src` it was drawn from, resolved as the frame resolves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageClicked {
    pub tag: String,
    pub src: String,
}

/// The last image clicked in any Original frame, as the window's root context. the UI kit reports the
/// click on the UI thread, outside any component; the reader that drew the frame hears it here
/// and opens the image in Peek (`ui/reading`). Cloning shares it.
#[derive(Clone)]
pub struct FrameImages(watch::Receiver<Option<ImageClicked>>);

impl std::fmt::Debug for FrameImages {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FrameImages")
    }
}

impl FrameImages {
    /// Nothing clicked yet, and the sender the UI kit's image handler writes to.
    pub fn new() -> (FrameImages, watch::Sender<Option<ImageClicked>>) {
        let (sender, receiver) = watch::channel(None);
        (FrameImages(receiver), sender)
    }

    /// A listener that hears only the clicks after now: a reader that mounts after a click
    /// must not take it for its own.
    pub fn listen(&self) -> FrameImages {
        let mut receiver = self.0.clone();
        receiver.mark_unchanged();
        FrameImages(receiver)
    }

    /// Wait for the next click on an image; `None` once the frames' reporter is gone for good.
    pub async fn next(&mut self) -> Option<ImageClicked> {
        loop {
            self.0.changed().await.ok()?;
            if let Some(clicked) = self.0.borrow_and_update().clone() {
                return Some(clicked);
            }
        }
    }
}

impl LinkQuestion {
    /// What has to be asked before following a link reading `text` to `href`, if anything.
    pub fn of(text: &str, href: &str) -> Option<LinkQuestion> {
        match destination(text, href) {
            Destination::Lies { goes_to, claims } => Some(LinkQuestion {
                href: href.to_owned(),
                goes_to,
                claims,
            }),
            Destination::Web { .. } | Destination::Other(_) => None,
        }
    }
}

/// Say, in the window's toast, each link that no browser opened. A press in a frame is heard
/// outside any component, so the window listens here.
pub fn use_unopened_links() {
    let menus = use_hook(try_consume_context::<FrameMenus>);
    use_future(move || {
        let heard = menus.as_ref().map(|menus| menus.unopened.subscribe());
        async move {
            let Some(mut heard) = heard else { return };
            while heard.changed().await.is_ok() {
                crate::motion::tell(
                    copy::toasts::LINK_NOT_OPENED.to_owned(),
                    crate::motion::Follow::Nothing,
                );
            }
        }
    });
}

/// The question before a link that names one site and goes to another. Cancel comes first and
/// is the default: Return and Escape both leave the link alone.
#[component]
pub fn LinkAlert(shell: Signal<Shell>) -> Element {
    let mut shell = shell;
    let Some(asked) = shell.read().link_question.clone() else {
        return rsx! {};
    };
    let href = asked.href.clone();
    let menus = try_consume_context::<FrameMenus>();
    rsx! {
        Alert {
            title: copy::warnings::goes_to(&asked.goes_to),
            message: Some(TextLine::from(copy::warnings::named_but_goes(&asked.claims, &asked.href))),
            style: AlertStyle::Critical,
            buttons: vec![
                AlertButton::new(
                    copy::controls::CANCEL,
                    AlertRole::Cancel,
                    EventHandler::new(move |()| shell.write().link_question = None),
                )
                .with_common(Common {
                    aria_label: Some(copy::controls::CANCEL.to_owned()),
                    ..Common::default()
                }),
                AlertButton::new(
                    copy::warnings::OPEN_ANYWAY,
                    AlertRole::Normal,
                    EventHandler::new(move |()| {
                        if let Some(menus) = &menus {
                            menus.open(&href);
                        }
                        shell.write().link_question = None;
                    }),
                )
                .with_common(Common {
                    aria_label: Some(copy::warnings::OPEN_ANYWAY.to_owned()),
                    ..Common::default()
                }),
            ],
        }
    }
}

/// What a click in any frame does: `menus` follows it, if it is a link a reader may follow. A
/// crossing goes to `pill`: `Enter` names the link, `Leave` clears it. A context menu over a link
/// goes to `menus`, and a click on an image in a frame that mailo tagged, to `images`.
pub(crate) fn frame_links(
    pill: watch::Sender<Option<Pointed>>,
    menus: FrameMenus,
    images: watch::Sender<Option<ImageClicked>>,
) -> FrameLinks {
    let pressed = menus.clone();
    FrameLinks::intercept(move |link: FrameLink| {
        if let Some(url) = SafeUrl::link(&link.href) {
            let tag = link.tag.as_ref().map(|tag| tag.as_str());
            pressed.follow(tag, &link.text, url.as_str());
        }
    })
    .with_hover(move |hover: FrameLinkHover| {
        // A link within the message goes nowhere a pill could name.
        let within = SafeUrl::link(&hover.href).is_none() && hover.href.contains('#');
        let pointed = match hover.phase {
            HoverPhase::Enter if !within => Some(Pointed {
                text: hover.text,
                // Where a click would go: the pill names the address `browse` would open.
                href: SafeUrl::link(&hover.href).map_or(hover.href, |url| url.as_str().to_owned()),
            }),
            _ => None,
        };
        pill.send_replace(pointed);
    })
    .with_context_menu(move |menu: FrameLinkMenu| menus.ask(menu))
    .with_image_click(move |click: FrameImageClick| {
        if let Some(tag) = click.tag {
            images.send_replace(Some(ImageClicked {
                tag: tag.as_str().to_owned(),
                src: click.src,
            }));
        }
    })
}
