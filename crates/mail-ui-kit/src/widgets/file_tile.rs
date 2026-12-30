//! A file's tile, as the reader lists what a message has attached and the composer what a draft
//! carries: a preview or the paperclip, then the name over the size. What the tile's button does,
//! and its press, are the caller's.
//!
//! The tile keeps its size and its one line of name however long the name is: the name is cut short
//! before its extension, which stays.

stylance::import_style!(css, "file_tile.css");

use crate::common::classed;
use crate::style as shared;
use dioxus::prelude::*;
use mail_core::client::attachment_image::{self, Kind, Picture};
use ui_components::components::content::label::{LabelRole, LabelStyle};
use ui_components::components::content::pdf_thumb::PdfPage;
use ui_components::host::measure::{RectProbe, use_rect};
use ui_components::prelude::*;
use ui_components::root::common::Common;
use ui_components::style::icon::render::Glyph;

/// The strip's class: tiles side by side, as many in a row as fit.
pub const STRIP: &str = css::att_strip;
/// A tile's class.
pub const TILE: &str = css::att_tile;
/// The class of a tile's leading cell when it holds a preview.
pub const THUMB: &str = css::att_thumb;
/// The class of a tile's leading cell when it holds the paperclip.
pub const MARK: &str = css::att_mark;

/// The preview's room, in logical pixels.
const ROOM: f32 = 32.0;

/// A preview mailo draws itself: a picture, or a PDF's first page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Drawn {
    Image(Picture),
    Pdf(PdfPage),
}

/// The preview of `bytes`, decoded; a picture that is not drawn answers the sentence that says why.
/// It is slow: call it on a blocking thread.
pub fn drawn(kind: Kind, bytes: Vec<u8>) -> Result<Drawn, String> {
    match kind {
        Kind::Pdf => Ok(Drawn::Pdf(ui_blitz::pdf_thumb_bytes(
            bytes,
            ui_blitz::DeviceBox {
                width: attachment_image::SMALL.width,
                height: attachment_image::SMALL.height,
            },
        ))),
        kind => attachment_image::picture(&bytes, kind, attachment_image::SMALL)
            .map(Drawn::Image)
            .map_err(|refusal| refusal.sentence()),
    }
}

/// What a tile's leading cell holds for a file that has a preview.
#[component]
pub fn FilePreview(drawn: Drawn, name: String) -> Element {
    match drawn {
        Drawn::Image(picture) => rsx! { img { alt: "{name}", src: "{picture.uri}" } },
        Drawn::Pdf(page) => rsx! {
            PdfThumb {
                page,
                size: Size { width: Px(ROOM), height: Px(ROOM) },
                label: Some(name),
            }
        },
    }
}

/// The leading cell of a file without a preview: the paperclip, in a preview's room, so every name
/// in the strip starts in line.
#[component]
pub fn FileMark() -> Element {
    rsx! {
        div { class: css::att_mark, Glyph { icon: Icon::Paperclip, size: IconSize::Compact } }
    }
}

/// The name over the size.
#[component]
pub fn FileWords(
    name: String,
    size: String,
    #[props(default)] onclick: EventHandler<MouseEvent>,
) -> Element {
    rsx! {
        div { class: css::att_text, onclick: move |event| onclick.call(event),
            Name { name }
            Label { text: size, role: LabelRole::Secondary, style: LabelStyle::Footnote, common: classed(shared::truncate) }
        }
    }
}

/// A tile's name: the stem, cut short where it does not fit, then the extension. The whole name is
/// its tooltip while it is cut, and only then: a name drawn whole says all a tip would. It is cut
/// when the stem and the extension take the row's whole width, which a name that fits leaves room
/// in (it is centred); each is measured as laid out.
#[component]
fn Name(name: String) -> Element {
    let row = use_rect();
    let stem_at = use_rect();
    let extension_at = use_rect();
    let width = |probe: RectProbe| probe.rect().map(|rect| rect.size.width.0);
    let cut = match (width(row), width(stem_at)) {
        (Some(row), Some(stem)) => stem + width(extension_at).unwrap_or(0.0) >= row - 0.5,
        _ => false,
    };
    let (stem, extension) = split_name(&name);
    let stem = rsx! {
        Label {
            text: stem.to_owned(),
            style: LabelStyle::Footnote,
            common: Common {
                mounted: Some(EventHandler::new(move |event| stem_at.on_mounted(event))),
                ..classed(shared::truncate)
            },
        }
    };
    rsx! {
        div { class: css::att_name, onmounted: move |event| row.on_mounted(event),
            if cut {
                Tooltip { text: name.clone(), {stem} }
            } else {
                {stem}
            }
            if !extension.is_empty() {
                Label {
                    text: extension.to_owned(),
                    style: LabelStyle::Footnote,
                    common: Common {
                        mounted: Some(EventHandler::new(move |event| extension_at.on_mounted(event))),
                        ..Common::default()
                    },
                }
            }
        }
    }
}

/// A name as its tile shows it: what is cut short when it does not fit, and the extension, kept
/// whole so a long name still says what kind of file it is (`report-…final.pdf`). A name with no
/// extension, or a dot file, is all stem.
fn split_name(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(dot) if dot > 0 && (2..=6).contains(&(name.len() - dot)) => name.split_at(dot),
        _ => (name, ""),
    }
}

#[cfg(test)]
mod tests {
    use super::split_name;

    /// A name keeps its extension apart, and one with no extension is all stem.
    #[test]
    fn a_name_is_split_at_its_extension() {
        const CASES: &[(&str, (&str, &str))] = &[
            ("minutes.pdf", ("minutes", ".pdf")),
            ("photos.tar.gz", ("photos.tar", ".gz")),
            ("Report v2.docx", ("Report v2", ".docx")),
            ("README", ("README", "")),
            (".profile", (".profile", "")),
            ("ends with a dot.", ("ends with a dot.", "")),
            (
                "v1.0 notes for the meeting",
                ("v1.0 notes for the meeting", ""),
            ),
        ];
        for (name, parts) in CASES {
            assert_eq!(split_name(name), *parts, "{name:?}");
        }
    }
}
