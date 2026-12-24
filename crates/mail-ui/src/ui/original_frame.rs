use dioxus::prelude::*;

/// The Original frame as the reader draws it, in mailo's stylesheet, and nothing else: for the
/// guarantee tests on Blitz (`tests/app/native_frame.rs`), which put markup in it that the sanitizer
/// would never have let through. A test binary of its own, because a Blitz document replaces the
/// process's event converter, which the `VirtualDom` fixtures in this crate's unit tests rely on.
#[component]
pub fn OriginalFrame(html: String) -> Element {
    rsx! {
        style { {mail_ui_kit::kit::stylesheet()} }
        style { {*crate::ui::style::STYLE} }
        div { class: crate::reader::css::reader_body,
            article { class: crate::reader::css::frame,
                crate::reader::reading::blocks::Sandbox { html }
            }
        }
    }
}
