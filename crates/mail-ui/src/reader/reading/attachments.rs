//! What a message has attached, and saving it.
//!
//! The parts are tiles under the body, wrapping to further rows: a thumbnail (`thumb.rs`) that opens Peek, or a
//! paperclip for a part not yet here, then the name over the size, and Save or Download as an icon.
//! The tile keeps its size and its one line of name however long the name is: the name is cut short
//! before its extension, which stays.
//!
//! Save writes a part that is already here; Download fetches one still on the server and then
//! writes it. The name is the one the file will be written under. Save asks nothing: it lands in
//! the downloads folder (`attachments.downloads_folder`, else the system's), and a toast says
//! which. A tile's right click offers Save to…, which asks for a folder first; Save All… writes
//! every part into one folder it asks for, in one go, with one toast; the reader's ⋯ has both
//! as Save Attachments… for the message it means ([`files_meant`]). A name already taken in the
//! folder gets " (2)" and on (`mail_core::client::testing::core::attach::write_new`): nothing is written over.
//!
//! Each tile's progress is a `mail_core::client::fetch::Download`: Running turns its button Busy, Saved
//! says so in a toast, Failed says why under the strip until it is dismissed or tried again.
//!
//! A message OpenPGP or S/MIME opened to a body of its own lists what is attached inside it —
//! what is stored is only its wrapping, the signature or the ciphertext. Those parts are in
//! memory, in what the reader was opened to; Save writes one off the thread that draws.

use crate::reader::css;
use mail_core::client::Client;
use mail_ui_kit::style as shared;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use ui_components::components::content::label::{LabelRole, LabelStyle};
use ui_components::components::controls::button_model::{Bezel, ImagePosition};
use ui_components::components::menus::item::item::MenuItem;
use ui_components::host::measure::{Anchor, RectProbe, use_rect};
use ui_components::prelude::*;
use ui_components::root::common::Common;
use ui_components::style::icon::render::Glyph;

use dioxus::prelude::*;
use mail_core::client::fetch::{Download, DownloadEffect, DownloadEvent};
use mail_core::client::message::Looks;
use mail_domain::{BlobHash, Inline, Message, MessageId, Retry};

use super::fetch::{self, Again};
use super::thumb::Thumb;
use mail_ui_kit::banner::BannerButton;
use mail_ui_kit::common::classed;
use mail_ui_kit::pick::{Ask, choose};
use mail_ui_kit::reauth::{SIGN_IN, SignAgain};
use mail_ui_kit::text::{AttachmentRow, Kept, attachment_rows};
use mail_ui_kit::view::Shell;
use mail_ui_model::copy;

type Downloads = Signal<HashMap<usize, Download>>;

/// One part to save: where it is in the message, where its bytes are, and its name.
#[derive(Debug, Clone, PartialEq)]
struct Part {
    index: usize,
    kept: Kept,
    name: String,
}

/// What Save is called for a part, as the tile's control and as the right click's item: a part
/// still on the server is downloaded, and one that is here is saved.
fn save_words(kept: Kept) -> (&'static str, &'static str) {
    match kept {
        Kept::Here | Kept::Opened => (copy::controls::SAVE, copy::menus::SAVE),
        Kept::OnServer => (copy::controls::DOWNLOAD, copy::menus::DOWNLOAD),
    }
}

/// What a tile's right click offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pick {
    Save,
    SaveTo,
    SaveAll,
}

/// The right click's menu: where it opened, and on which part.
#[derive(Debug, Clone, PartialEq)]
struct Held {
    at: Point,
    part: Part,
}

/// The attachment rows of `message` whose parts its frame does not draw: a picture shown in the
/// text (one of `drawn`, `FrameBody::embedded`) is not listed under it too. One the frame does
/// not show (too large, not referred to, the plain text preferred) still is. Nor is the control
/// part of an OpenPGP message (RFC 3156 §4), which holds only `Version: 1`.
pub(super) fn not_in_the_text(
    message: &Message,
    drawn: &[mail_domain::mime::EmbeddedImage],
) -> Vec<AttachmentRow> {
    let shown = |row: &AttachmentRow| {
        message.attachments.get(row.index).is_some_and(|part| {
            part.mime
                .essence_str()
                .eq_ignore_ascii_case("application/pgp-encrypted")
                || matches!(&part.inline, Inline::Embedded { cid }
                    if drawn.iter().any(|image| image.cid == *cid))
        })
    };
    attachment_rows(message)
        .into_iter()
        .filter(|row| !shown(row))
        .collect()
}

/// The message the reader's ⋯ › Save Attachments… means among `messages`, each with how many
/// files it shows: the one opened alone (`focus`) when it has files, else the newest that has
/// some. A conversation of messages without files, or a folded message, means none.
pub(super) fn files_meant(
    messages: &[(MessageId, usize)],
    focus: Option<MessageId>,
) -> Option<(MessageId, usize)> {
    match focus.and_then(|focus| messages.iter().find(|(id, _)| *id == focus)) {
        Some(&(id, files)) => (files > 0).then_some((id, files)),
        None => messages.iter().rev().find(|(_, files)| *files > 0).copied(),
    }
}

/// The strip for one message. Each tile's download is its own state, kept here by index.
#[component]
pub(super) fn Attachments(
    message: MessageId,
    body: Option<BlobHash>,
    rows: Vec<AttachmentRow>,
    // The address of the account the message is in, as the reader has it from the accounts the
    // client keeps read: what a sign-in and a failed download name.
    account: String,
    shell: Signal<Shell>,
) -> Element {
    let downloads: Downloads = use_signal(HashMap::new);
    let toasts = use_hook(try_consume_context::<ui_components::stack::toast_hub::ToastHub>);
    let looks = mail_ui_kit::cache::use_looks();
    let reauth = try_consume_context::<SignAgain>();
    let mut menu = use_signal(|| None::<Held>);
    let mut picked = use_signal(|| None::<(Pick, Part)>);
    let parts: Vec<Part> = rows
        .iter()
        .map(|row| Part {
            index: row.index,
            kept: row.kept,
            name: row.name.clone(),
        })
        .collect();
    let all = Saver {
        looks: looks.clone(),
        message,
        body,
        downloads,
        toasts,
    };
    let mut tiles = Vec::new();
    let mut failures = Vec::new();
    for row in &rows {
        let index = row.index;
        let state = downloads
            .read()
            .get(&index)
            .cloned()
            .unwrap_or(Download::Idle);
        let busy = matches!(state, Download::Running { .. });
        let (label, _) = save_words(row.kept);
        let name = row.name.clone();
        let kept = row.kept;
        let sign_in_account = account.clone();
        let saved_saver = all.clone();
        let again_saver = all.clone();
        let saved_part = Part {
            index,
            kept,
            name: name.clone(),
        };
        let again_part = saved_part.clone();
        // A stored part leads with its preview (a picture's, a PDF's first page, or the
        // paperclip), which opens Peek; one still on the server, with the paperclip alone.
        let (face, opens) = match kept {
            Kept::Here => (
                rsx! { Thumb { message, index, name: name.clone(), shell } },
                true,
            ),
            Kept::OnServer | Kept::Opened => (
                rsx! { div { class: css::att_away, Glyph { icon: Icon::Paperclip, size: IconSize::Compact } } },
                false,
            ),
        };
        let held_part = Part {
            index,
            kept,
            name: name.clone(),
        };
        tiles.push(rsx! {
            div { key: "{index}", class: css::att_tile, role: "listitem",
                oncontextmenu: move |event: MouseEvent| {
                    event.prevent_default();
                    event.stop_propagation();
                    let at = event.client_coordinates();
                    menu.set(Some(Held {
                        at: Point { x: Px(at.x as f32), y: Px(at.y as f32) },
                        part: held_part.clone(),
                    }));
                },
                {face}
                div {
                    class: css::att_text,
                    onclick: move |_| {
                        if opens {
                            super::peek::open(shell, message, index);
                        }
                    },
                    Name { name: name.clone() }
                    Label { text: row.size.clone(), role: LabelRole::Secondary, style: LabelStyle::Footnote, common: classed(shared::truncate) }
                }
                Button {
                    bezel: Bezel::Toolbar,
                    label,
                    // The spinner takes the icon's place: there is room for one.
                    icon: (!busy).then_some(IconSource::Glyph(match kept {
                        Kept::OnServer => Icon::CloudDownload,
                        Kept::Here | Kept::Opened => Icon::Download,
                    })),
                    image: ImagePosition::Only,
                    title: Some(label.to_owned()),
                    common: Common { aria_label: Some(format!("{label} {name}")), ..Common::default() },
                    availability: if busy { Availability::Busy } else { Availability::Enabled },
                    onclick: mail_ui_kit::press::on_primary(move || {
                        let dir = mail_ui_kit::files::save_dir();
                        saved_saver.save(saved_part.clone(), dir);
                    }),
                }
            }
        });
        if let Download::Failed { retry, why } = &state {
            let failure = fetch::download_failure(&name, retry, why, &account);
            failures.push(rsx! {
                InlineBanner {
                    key: "{index}-failed",
                    severity: Severity::Danger,
                    text: failure.text,
                    detail: Some(failure.detail).filter(|d| !d.is_empty()).map(TextLine::from),
                    actions: match failure.again {
                        Again::Offer => Some(rsx! {
                            BannerButton {
                                label: mail_ui_model::copy::controls::TRY_AGAIN,
                                common: Common { aria_label: Some(mail_ui_model::copy::aria::try_again_to_download(&name)), ..Common::default() },
                                onpress: move |()| {
                                    let dir = mail_ui_kit::files::save_dir();
                                    again_saver.save(again_part.clone(), dir);
                                },
                            }
                        }),
                        Again::SignIn(need) => reauth.map(|reauth| rsx! {
                            BannerButton {
                                label: SIGN_IN,
                                common: Common { aria_label: Some(format!("{SIGN_IN} to {sign_in_account}")), ..Common::default() },
                                onpress: {
                                    let sign_in_account = sign_in_account.clone();
                                    move |()| reauth.ask(&sign_in_account, need)
                                },
                            }
                        }),
                        Again::Withhold => None,
                    },
                    onclose: move |()| {
                        send(downloads, index, DownloadEvent::Dismiss);
                    },
                }
            });
        }
    }
    let several = parts.len() > 1;
    let busy = downloads
        .read()
        .values()
        .any(|state| matches!(state, Download::Running { .. }));
    // A pick from a tile's menu is carried out here, not in the menu: the menu closes on the
    // pick, and the dialog and the save it starts are tasks that must outlive it.
    use_effect({
        let all = all.clone();
        let parts = parts.clone();
        move || {
            let Some((pick, part)) = picked() else {
                return;
            };
            picked.set(None);
            match pick {
                Pick::Save => all.save(part, mail_ui_kit::files::save_dir()),
                Pick::SaveTo => all.save_to(part),
                Pick::SaveAll => all.save_all_to(parts.clone()),
            }
        }
    });
    // The reader's ⋯ › Save Attachments…: this message's files into a folder asked for, as Save All…
    // is, or Save to… when there is one.
    use_effect({
        let all = all.clone();
        let parts = parts.clone();
        move || {
            if shell.read().save() != Some(message) {
                return;
            }
            shell.write().read_on(|reading| reading.save = None);
            match parts.as_slice() {
                [] => {}
                [only] => all.save_to(only.clone()),
                _ => all.save_all_to(parts.clone()),
            }
        }
    });
    rsx! {
        div { class: css::attachments,
            div { class: css::att_strip, role: "list", aria_label: "Attachments",
                {tiles.into_iter()}
                if several {
                    div { class: css::att_all, role: "none",
                        Button {
                            bezel: Bezel::Inline,
                            label: copy::controls::SAVE_ALL,
                            availability: if busy { Availability::Busy } else { Availability::Enabled },
                            common: Common { id: Some(format!("{SAVE_ALL_ID}-{message}")), ..Common::default() },
                            onclick: mail_ui_kit::press::on_primary({
                                let parts = parts.clone();
                                move || all.save_all_to(parts.clone())
                            }),
                        }
                    }
                }
            }
            {failures.into_iter()}
            if let Some(held) = menu() {
                TileMenu { held, several, menu, picked }
            }
        }
    }
}

/// The element id Save All… carries, before its message's id.
pub const SAVE_ALL_ID: &str = "att-save-all";

/// A tile's right click: Save (or Download), Save to…, and Save All… when there are several.
#[component]
fn TileMenu(
    held: Held,
    several: bool,
    mut menu: Signal<Option<Held>>,
    mut picked: Signal<Option<(Pick, Part)>>,
) -> Element {
    let (_, save) = save_words(held.part.kept);
    let mut items = vec![
        MenuItem::new(Pick::Save, save),
        MenuItem::new(Pick::SaveTo, copy::menus::SAVE_TO),
    ];
    if several {
        items.push(MenuItem::Separator);
        items.push(MenuItem::new(Pick::SaveAll, copy::menus::SAVE_ALL));
    }
    let part = held.part.clone();
    rsx! {
        Menu::<Pick> {
            placement: MenuPlacement::Context,
            anchor: Anchor::Point(held.at),
            items,
            common: Common { aria_label: Some(copy::aria::attachment_menu(&held.part.name)), ..Common::default() },
            onpick: move |pick: Pick| {
                picked.set(Some((pick, part.clone())));
                menu.set(None);
            },
            onclose: move |()| menu.set(None),
        }
    }
}

/// What saving any of one message's parts needs, from the strip.
#[derive(Clone)]
struct Saver {
    looks: Arc<Looks>,
    message: MessageId,
    body: Option<BlobHash>,
    downloads: Downloads,
    toasts: Toasts,
}

impl Saver {
    /// Save `part` into `dir`, as its tile's button does.
    fn save(&self, part: Part, dir: PathBuf) {
        start(self, part, dir);
    }

    /// Ask for a folder, then save `part` into it.
    fn save_to(&self, part: Part) {
        let saver = self.clone();
        choose(
            Ask::Folder,
            Some(mail_ui_kit::files::save_dir()),
            move |folders| {
                if let Some(dir) = folders.into_iter().next() {
                    saver.save(part, dir);
                }
            },
        );
    }

    /// Ask for a folder, then save every one of `parts` into it.
    fn save_all_to(&self, parts: Vec<Part>) {
        let saver = self.clone();
        choose(
            Ask::Folder,
            Some(mail_ui_kit::files::save_dir()),
            move |folders| {
                if let Some(dir) = folders.into_iter().next() {
                    save_all(&saver, parts, dir);
                }
            },
        );
    }
}

/// Write every one of `parts` into `dir`, one after another off the thread that draws, and say
/// how many in one toast. A part already being saved is passed over; one that fails says why
/// under the strip, as its own Save would.
fn save_all(saver: &Saver, parts: Vec<Part>, dir: PathBuf) {
    let downloads = saver.downloads;
    let begun: Vec<(Part, mail_ui_kit::downloads::Saving)> = parts
        .into_iter()
        .filter(|part| {
            send(downloads, part.index, DownloadEvent::Start) == Some(DownloadEffect::Begin)
        })
        .map(|part| {
            let saving = saving_for(&part);
            (part, saving)
        })
        .collect();
    if begun.is_empty() {
        return;
    }
    let client = mail_ui_kit::live::client();
    let looks = saver.looks.clone();
    let fetchers = fetch::fetchers();
    let (message, body, toasts) = (saver.message, saver.body, saver.toasts);
    let wanted: Vec<Part> = begun.iter().map(|(part, _)| part.clone()).collect();
    spawn(async move {
        let mut saved: Vec<Result<PathBuf, String>> = Vec::new();
        for part in &wanted {
            saved.push(write(&client, &looks, &fetchers, message, body, part, &dir).await);
        }
        let origin = mail_ui_kit::downloads::origin(&client, message).await;
        let mut written = Vec::new();
        for ((part, saving), result) in begun.into_iter().zip(saved) {
            if let Some(path) = finish(downloads, part.index, saving, result, origin.clone()) {
                written.push(path);
            }
        }
        let folder = written
            .first()
            .and_then(|path| fetch::folder_of(path).map(str::to_owned));
        if let (Some(toasts), Some(folder)) = (toasts, folder) {
            toasts.push(copy::toasts::saved_all(written.len(), &folder), None);
        }
    });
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

/// Move one row's download by `event`; what the machine asks for is returned.
fn send(mut downloads: Downloads, index: usize, event: DownloadEvent) -> Option<DownloadEffect> {
    let from = downloads
        .peek()
        .get(&index)
        .cloned()
        .unwrap_or(Download::Idle);
    let (to, effect) = from.step(event);
    downloads.write().insert(index, to);
    effect
}

type Toasts = Option<ui_components::stack::toast_hub::ToastHub>;

/// Begin saving one row into `dir`: from a press, which is where a task is polled.
fn start(saver: &Saver, part: Part, dir: PathBuf) {
    let Saver {
        looks,
        message,
        body,
        downloads,
        toasts,
    } = saver.clone();
    let index = part.index;
    if send(downloads, index, DownloadEvent::Start) != Some(DownloadEffect::Begin) {
        return;
    }
    let saving = saving_for(&part);
    let client = mail_ui_kit::live::client();
    let fetchers = fetch::fetchers();
    spawn(async move {
        let saved = write(&client, &looks, &fetchers, message, body, &part, &dir).await;
        let origin = mail_ui_kit::downloads::origin(&client, message).await;
        if let Some(path) = finish(downloads, index, saving, saved, origin)
            && let Some(toasts) = toasts
        {
            toasts.push(mail_ui_model::copy::toasts::saved_to(&path), None);
        }
    });
}

/// How a part's save reports to Downloads: what is on the server takes a while, and shows there
/// while it does.
fn saving_for(part: &Part) -> mail_ui_kit::downloads::Saving {
    match part.kept {
        Kept::OnServer => mail_ui_kit::downloads::Saving::begin(part.name.clone()),
        Kept::Here | Kept::Opened => mail_ui_kit::downloads::Saving::quick(),
    }
}

/// Write `part` into `dir`, fetching it first when it is still on the server.
async fn write(
    client: &Client,
    looks: &Arc<Looks>,
    fetchers: &fetch::Fetchers,
    message: MessageId,
    body: Option<BlobHash>,
    part: &Part,
    dir: &Path,
) -> Result<PathBuf, String> {
    match part.kept {
        Kept::Here => client
            .attach()
            .save(message, part.index, dir)
            .await
            .map_err(String::from),
        Kept::Opened => {
            let (looks, index, dir) = (Arc::clone(looks), part.index, dir.to_path_buf());
            tokio::task::spawn_blocking(move || {
                mail_ui_kit::pgp::save_attachment(&looks, message, body, index, &dir)
            })
            .await
            .unwrap_or_else(|error| Err(format!("it stopped early: {error}")))
        }
        Kept::OnServer => fetch::fetch_then_save(client, fetchers, message, part.index, dir).await,
    }
}

/// A row's save is over: Downloads is told, and the row moves to Saved (said in a toast by the
/// caller, so its notice is dismissed here) or Failed. Returns the file written.
fn finish(
    downloads: Downloads,
    index: usize,
    saving: mail_ui_kit::downloads::Saving,
    saved: Result<PathBuf, String>,
    origin: Option<mail_ui_kit::downloads::Origin>,
) -> Option<PathBuf> {
    // Downloads lists only a file written; why one was not is the row's to say.
    saving.end(saved.as_deref().ok(), origin);
    match saved {
        Ok(path) => {
            send(downloads, index, DownloadEvent::Saved(path.clone()));
            // The notice is the outcome; the row has nothing more to say.
            send(downloads, index, DownloadEvent::Dismiss);
            Some(path)
        }
        Err(why) => {
            send(
                downloads,
                index,
                DownloadEvent::Failed {
                    retry: Retry::Now,
                    why,
                },
            );
            None
        }
    }
}

#[cfg(test)]
mod meant_tests {
    use super::files_meant;
    use mail_domain::MessageId;

    #[test]
    fn the_menu_means_the_message_opened_alone_else_the_newest_with_files() {
        let [a, b, c] = [(); 3].map(|()| MessageId::generate());
        assert_eq!(files_meant(&[(a, 2), (b, 1), (c, 0)], None), Some((b, 1)));
        assert_eq!(
            files_meant(&[(a, 2), (b, 1), (c, 0)], Some(a)),
            Some((a, 2))
        );
        assert_eq!(files_meant(&[(a, 2), (b, 1)], Some(c)), Some((b, 1)));
        assert_eq!(
            files_meant(&[(a, 2), (b, 0)], Some(b)),
            None,
            "opened alone, no files"
        );
        assert_eq!(files_meant(&[(a, 0), (b, 0)], None), None);
        assert_eq!(files_meant(&[], None), None);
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
