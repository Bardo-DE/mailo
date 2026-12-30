//! The files on the draft, in the strip that ends the message's box: the reader's tiles
//! (`mail_ui_kit::widgets::file_tile`), each with a cross that takes its file off, then what the
//! message comes to.
//!
//! A picture and a PDF show the preview the reader draws; any other file, or one whose picture is
//! not drawn, shows the paperclip.

use dioxus::prelude::*;
use mail_domain::BlobHash;
use mail_ui_kit::press::on_primary;
use mail_ui_kit::widgets::file_tile::{self, Drawn, FileMark, FilePreview, FileWords, drawn};
use mail_ui_model::copy;
use ui_components::components::controls::button_model::{Bezel, ImagePosition};
use ui_components::prelude::*;
use ui_components::root::common::Common;

use super::page::Page;
use super::props::{taking, use_landing};
use crate::compose::css;

/// The strip, drawn while the draft carries a file.
#[component]
pub(super) fn Attached(page: Signal<Page>) -> Element {
    let landing = use_landing(
        move || page.read().attached.len(),
        |nth| format!(".c-attached [role=listitem]:nth-child({nth}) > .ds-button"),
        ".c-body",
    );
    let attached = page.read().attached.clone();
    if attached.is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: css::c_attached,
            div { class: file_tile::STRIP, role: "list", aria_label: copy::aria::ATTACHMENTS,
                for (index, file) in attached.iter().cloned().enumerate() {
                    {
                        // How many the strip shows of this file, which is what a press on its
                        // cross was made over.
                        let copies = attached
                            .iter()
                            .filter(|other| other.blob == file.blob && other.name == file.name)
                            .count();
                        let pressed = file.clone();
                        rsx! {
                            div { key: "{index}-{file.name}", class: file_tile::TILE, role: "listitem",
                                Face { blob: file.blob, name: file.name.clone() }
                                FileWords { name: file.name.clone(), size: file.size.clone() }
                                Button {
                                    bezel: Bezel::Toolbar,
                                    label: copy::controls::REMOVE,
                                    icon: Icon::X,
                                    image: ImagePosition::Only,
                                    title: copy::controls::REMOVE.to_owned(),
                                    common: Common {
                                        aria_label: Some(copy::aria::remove_file(&file.name)),
                                        ..Common::default()
                                    },
                                    onclick: on_primary(move || {
                                        taking(landing, index, page.peek().attached.len());
                                        super::attach::remove(page, pressed.clone(), copies);
                                    }),
                                }
                            }
                        }
                    }
                }
            }
            super::sizing::Sizing { page }
        }
    }
}

/// A tile's leading cell: the file's preview once it is read and drawn, the paperclip until then.
#[component]
fn Face(blob: BlobHash, name: String) -> Element {
    let shown = use_resource(use_reactive!(|blob| async move {
        let client = mail_ui_kit::live::client();
        // No preview, for whatever reason, is the paperclip: the file is attached all the same.
        let (kind, bytes) = client.preview().load_file(blob).await.ok()?;
        tokio::task::spawn_blocking(move || drawn(kind, bytes))
            .await
            .ok()
            .and_then(Result::ok)
    }));
    let shown: Option<Drawn> = shown.read().clone().flatten();
    match shown {
        Some(drawn) => rsx! {
            div { class: file_tile::THUMB, FilePreview { drawn, name } }
        },
        None => rsx! { FileMark {} },
    }
}
