//! The sandboxed frame displaying the message body.

use crate::reader::css;
use dioxus::core::Task;
use dioxus::html::input_data::MouseButton;
use dioxus::prelude::*;
use keymap::StandardAction;
use mail_domain::MessageId;
use mail_logic::reader::{Drawing, Tone};
use std::rc::Rc;
use ui_components::prelude::use_keys;

use super::words;

/// The sandboxed frame. `tag` is the frame's `data-frame-tag` (`Holder::tag`): on Blitz the
/// network reads it to know which reader drew the frame and which message's consented images it
/// may fetch, and an untagged frame fetches none (`ui/original/net.rs`).
///
/// The frame's words are its own document's to select ([`words`]): ⌘A with the keyboard in it
/// selects them, and is not the window's ⌘A, which picks every conversation in the list. A right
/// click on them puts the selection the last press let go of back, and hands its words to `asked`
/// for the reader's Copy menu.
#[component]
pub fn Sandbox(
    html: String,
    #[props(default)] tag: Option<String>,
    /// A plain-text message's frame, which has no ground of its own (`FrameBody::Present`).
    #[props(default)]
    plain: bool,
    /// An earlier message's frame, as tall as what it holds (`super::fit`); the last message's
    /// takes the room left instead, and is never held taller than what it holds (`reader.css`).
    #[props(default)]
    fit: bool,
    /// The message the frame shows, which a reply asks for its selection (`super::selection`) and
    /// a find looks through (`super::found`); a frame drawn with no reader around it is not.
    #[props(default)]
    message: Option<MessageId>,
    /// The words a right click on the frame was on, for the reader's Copy menu, which takes
    /// them; a frame drawn with no reader around it offers none.
    #[props(default)]
    asked: Option<Signal<Option<String>>>,
    /// The tone the page is shown in.
    #[props(default)]
    tone: Tone,
    /// How the message can be drawn in the dark; a frame with none is drawn as written.
    #[props(default)]
    drawing: Option<Drawing>,
) -> Element {
    let window_dark = super::tone::use_window_dark();
    // The reader's text size (`reading.text_zoom`), read here so a change draws the frame again;
    // a frame with no window around it (a test's) is at its own size.
    let settings = use_hook(try_consume_context::<Signal<mail_ui_model::settings::MailSettings>>);
    let text = settings.map_or(1.0, |settings| settings.read().reading.text_zoom.factor());
    let mut height = use_signal(|| None::<f32>);
    // Whether the page has been measured, or cannot be: until then its box has no size to show.
    let mut settled = use_signal(|| false);
    let selections = use_hook(try_consume_context::<mail_ui_kit::frame_selection::Selections>);
    {
        let selections = selections.clone();
        use_drop(move || {
            if let (Some(selections), Some(message)) = (selections, message) {
                selections.let_go(message);
            }
        });
    }
    // The page is drawn at the text size, and a sender's page that would then be wider than the
    // frame smaller, to fit it (`super::fit::fit`); a plain-text message wraps to the frame and
    // is never wider. It opens at what it was fitted to when it was last open, if it was.
    let page = use_memo(use_reactive!(|html| words::fingerprint(&html)));
    let opened = use_hook(|| super::fit::opening(super::fit::remembered(*page.peek(), text), text));
    let mut zoom = use_signal(|| opened.zoom);
    let mut relaxed = use_signal(|| opened.relaxed);
    // The frame's node, and what was selected in it when the last left press let go.
    let mut frame = use_signal(|| None::<Rc<MountedData>>);
    // The frame's width, and how often something in its page has changed its shape: a quote
    // opened, a picture arriving.
    let mut width = use_signal(|| 0.0_f32);
    let mut changed = use_signal(|| 0_u64);
    let consent = use_hook(try_consume_context::<mail_ui_kit::original::Consent>);
    use_future(move || {
        let consent = consent.clone();
        async move {
            let Some(mut arrivals) = consent.map(|consent| consent.arrivals()) else {
                return;
            };
            while arrivals.changed().await.is_ok() {
                changed += 1;
            }
        }
    });
    // The tone, where the document's making can read it without being made again for it.
    let mut showing = use_signal(|| tone);
    if *showing.peek() != tone {
        showing.set(tone);
    }
    // The frame's document: a new one only for other html, as each is parsed and laid out again;
    // a fit is made on the one there (`super::fit::fit`). With which document it is, for what was
    // selected in it.
    let document = use_memo(use_reactive!(|html| {
        let (zoom, relaxed) = (*zoom.peek(), *relaxed.peek());
        // Written in the tone of the moment, so it is never first drawn in the other; a later
        // change of tone is made on the document there (`super::tone::dress`).
        let page_html = match drawing {
            Some(drawing) => mail_logic::reader::toned(&html, drawing, *showing.peek()),
            None => html,
        };
        (super::fit::zoomed(&page_html, zoom, relaxed), page())
    }));
    let (html, key) = document();
    // Fitted again whenever the frame, its width, the text size or the page's shape changes; a
    // fit still waiting for the document gives way to the new one.
    let mut fitting = use_hook(|| CopyValue::new(None::<Task>));
    use_effect(use_reactive!(|text, plain, key, tone, drawing| {
        let _ = (width(), changed());
        let Some(mounted) = frame() else {
            return;
        };
        if let Some(task) = fitting.take() {
            task.cancel();
        }
        fitting.set(Some(spawn(async move {
            let mut settle = move || {
                if !*settled.peek() {
                    settled.set(true);
                }
            };
            let Some(handle) = super::subdoc::free(&mounted).await else {
                settle();
                return;
            };
            if let Some(drawing) = drawing {
                super::tone::dress(handle, tone, drawing);
            }
            let measured = super::fit::fit(handle, text, plain);
            settle();
            let Some(measured) = measured else {
                return;
            };
            if !plain {
                super::fit::remember(key, text, measured.drawn);
            }
            if (*zoom.peek() - measured.drawn.zoom).abs() >= 0.001 {
                zoom.set(measured.drawn.zoom);
            }
            if *relaxed.peek() != measured.drawn.relaxed {
                relaxed.set(measured.drawn.relaxed);
            }
            if *height.peek() != measured.height {
                height.set(measured.height);
            }
        })));
    }));
    let found = use_hook(try_consume_context::<super::found::Frames>);
    // What a find marked is marked again, and its match brought back to the middle, in a new
    // document, or one drawn at another zoom, whose lines have moved.
    {
        let found = found.clone();
        use_effect(move || {
            let _ = (document.read().1, zoom(), relaxed());
            if let Some(found) = &found {
                found.changed();
            }
        });
    }
    {
        let found = found.clone();
        use_drop(move || {
            if let (Some(found), Some(message)) = (found, message) {
                found.gone(message);
            }
        });
    }
    let style = height().map(|px| format!("--page-height: {px}px;"));
    let keys = use_keys();
    // Kept with the document it was taken in (`key`): a frame given other html is a new
    // document, whose nodes and offsets are not these.
    let mut held = use_signal(|| None::<(u64, words::Held)>);
    rsx! {
        div { class: css::message_page, "data-fit": fit, "data-settled": settled(), style,
            iframe {
                class: css::html,
                "data-plain": plain,
                "data-dark": tone == Tone::Dark,
                "data-lit": window_dark && tone == Tone::Light,
                onmounted: move |event: MountedEvent| {
                    let mounted = event.data();
                    frame.set(Some(mounted.clone()));
                    if let (Some(found), Some(message)) = (&found, message) {
                        found.drawn(message, mounted.clone());
                    }
                    if let (Some(selections), Some(message)) = (&selections, message) {
                        selections.hold(message, &mounted);
                    }
                },
                onresize: move |event: ResizeEvent| {
                    // A host that cannot say a size says nothing new.
                    if let Ok(size) = event.data().get_content_box_size() {
                        let now = size.width as f32;
                        if (*width.peek() - now).abs() >= 0.5 {
                            width.set(now);
                        }
                    }
                },
                onpointerup: move |event: PointerEvent| {
                    if event.trigger_button() == Some(MouseButton::Primary) {
                        let Some(mounted) = frame.peek().clone() else {
                            return;
                        };
                        spawn(async move {
                            held.set(words::selected(&mounted).await.map(|words| (key, words)));
                            match super::follow::pressed_in(&mounted).await {
                                Some(super::follow::Pressed::Quote) => changed += 1,
                                Some(super::follow::Pressed::Fragment(fragment)) => {
                                    super::follow::follow(&mounted, &fragment).await;
                                }
                                None => {}
                            }
                        });
                    }
                },
                onkeydown: move |event: KeyboardEvent| {
                    let said = mail_ui_kit::actions::heard(keys, &event, false);
                    if said == Some(mail_ui_kit::actions::Heard::Standard(StandardAction::SelectAll)) {
                        event.stop_propagation();
                        let Some(mounted) = frame.peek().clone() else {
                            return;
                        };
                        spawn(async move {
                            held.set(words::select_all(&mounted).await.map(|words| (key, words)));
                        });
                    }
                },
                oncontextmenu: move |_| {
                    let (Some(mut asked), Some(mounted), Some(words)) = (
                        asked,
                        frame.peek().clone(),
                        held.peek().clone().filter(|(of, _)| *of == key).map(|(_, words)| words),
                    ) else {
                        return;
                    };
                    asked.set(Some(words.text.clone()));
                    spawn(async move { words::reselect(&mounted, &words).await });
                },
                "data-frame-tag": tag,
                "sandbox": "",
                srcdoc: "{html}",
                title: "The message as the sender laid it out",
            }
        }
    }
}

/// One message body, drawn as the sandboxed frame.
#[component]
pub(super) fn MessageView(
    message_id: MessageId,
    html: String,
    #[props(default)] holder: Option<mail_ui_kit::original::Holder>,
    #[props(default)] plain: bool,
    #[props(default)] fit: bool,
    /// The words a right click on the frame was on (`Sandbox`).
    #[props(default)]
    asked: Option<Signal<Option<String>>>,
    tone: Tone,
    drawing: Drawing,
) -> Element {
    rsx! {
        Sandbox {
            html,
            tone,
            drawing: Some(drawing),
            plain,
            fit,
            message: Some(message_id),
            tag: holder.map(|holder| holder.tag(message_id)),
            asked,
        }
    }
}
