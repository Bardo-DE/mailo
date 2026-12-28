//! An attachment in Peek: a stored picture, or a PDF a page at a time, larger; a calendar file,
//! a contact card or a forwarded message as mailo reads it (`own.rs`); with the `anyview` feature,
//! anyview's card for any other part (`previewer.rs` says who draws which). An SVG, and every other
//! part in a build without the feature, says there is no preview.
//!
//! The part is read from the client and decoded on a blocking thread, from a resource that runs
//! again only when the part or the page changes. Save writes the same part as the strip's Save; Open writes it to a
//! folder of its own and opens it in the app the system gives its kind, recording the copy so
//! `attachments.remove_unedited` can remove it again (`downloads::unedited`).

use crate::reader::css;
use std::path::{Path, PathBuf};

use dioxus::prelude::*;
use mail_core::client::Client;
use mail_domain::MessageId;
use ui_components::base::text::base::dir_of;
use ui_components::components::controls::button_model::{Bezel, ImagePosition};
#[cfg(feature = "anyview")]
use ui_components::components::fields::fact_list::Fact;
use ui_components::prelude::*;
use ui_components::style::appearance::peek::PeekMode;

use super::own::Sheet;
use super::previewer::{self, HEAD, Part};
use mail_core::client::attachment_image::{self, Kind, Page, Picture, Unavailable};
use mail_ui_kit::remedy::plainly;
use mail_ui_kit::style as shared;
use mail_ui_kit::view::{Preview, Shell, Viewing};
use mail_ui_model::copy;

/// What Peek draws for a part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Drawn {
    Picture(Picture),
    Page(Page),
    /// A calendar, a contact or a message, as mailo reads it.
    Sheet(Sheet),
    /// What anyview made of a part mailo does not draw itself.
    #[cfg(feature = "anyview")]
    Looked(super::super::anyview::Looked),
    /// Why nothing is drawn.
    Said(String),
}

/// Attachment `index` of `message`, page `page` if it is a PDF. Reads the client; the decoding is
/// on a blocking thread.
pub(super) async fn draw(
    client: &Client,
    message: MessageId,
    index: usize,
    page: u32,
    clock: mail_logic::when::HourCycle,
) -> Drawn {
    let stored = match client.stored().message(message).await {
        Ok(stored) => stored,
        Err(why) => return unreadable(why),
    };
    let Some(attachment) = stored.attachments.get(index) else {
        return Drawn::Said(copy::status::NO_PREVIEW.to_owned());
    };
    if !attachment.is_here() {
        return Drawn::Said(copy::status::NOT_DOWNLOADED.to_owned());
    }
    let bytes = match client.stored().attachment(&stored, index).await {
        Ok(bytes) => bytes,
        Err(why) => return unreadable(why),
    };
    let part = Part {
        client,
        message,
        index,
        page,
        clock,
        bytes: &bytes,
    };
    // A part no kind of mailo's claims is tried as a picture, and then left to anyview.
    match previewer::claimant(&attachment.name, &bytes[..bytes.len().min(HEAD)]) {
        Some(previewer) => previewer.draw(&part).await,
        None => picture(client, message, index, page).await,
    }
}

/// A part the client could not read: the reason goes to the log, and Peek says only that.
pub(super) fn unreadable(why: impl std::fmt::Display) -> Drawn {
    log::warn!("an attachment could not be read for its preview: {why}");
    Drawn::Said(copy::status::no_preview(copy::status::UNREADABLE))
}

/// What a picture or a PDF page of `bytes` decodes to.
fn decoded(kind: Kind, bytes: Vec<u8>, page: u32) -> Drawn {
    match kind {
        Kind::Pdf => match attachment_image::pdf_page(bytes, page, attachment_image::PDF_PAGE) {
            Ok(page) => Drawn::Page(page),
            Err(refusal) => Drawn::Said(refusal.sentence()),
        },
        kind => match attachment_image::picture(&bytes, kind, attachment_image::LARGE) {
            Ok(picture) => Drawn::Picture(picture),
            Err(refusal) => Drawn::Said(refusal.sentence()),
        },
    }
}

/// A picture or a PDF page `mail_core::client::attachment_image` decodes; anything else is anyview's.
pub(super) async fn picture(client: &Client, message: MessageId, index: usize, page: u32) -> Drawn {
    match client.preview().load(message, index).await {
        Ok((kind, bytes)) => tokio::task::spawn_blocking(move || decoded(kind, bytes, page))
            .await
            .unwrap_or_else(unreadable),
        Err(Unavailable::Refused(refusal)) => Drawn::Said(refusal.sentence()),
        Err(Unavailable::NotHere) => Drawn::Said(copy::status::NOT_DOWNLOADED.to_owned()),
        Err(Unavailable::NotAPicture) => beyond_mailo(client, message, index).await,
        Err(Unavailable::Store(why)) => unreadable(why),
    }
}

/// A part mailo does not draw itself, as anyview draws it.
#[cfg(feature = "anyview")]
async fn beyond_mailo(client: &Client, message: MessageId, index: usize) -> Drawn {
    use super::super::anyview::{Seen, see};
    match see(client, message, index).await {
        Seen::Ready(looked) => Drawn::Looked(looked),
        Seen::NotHere => Drawn::Said(copy::status::NOT_DOWNLOADED.to_owned()),
        Seen::Own => Drawn::Said(copy::status::NO_PREVIEW.to_owned()),
        Seen::Failed(why) => Drawn::Said(copy::status::no_preview(&why)),
    }
}

/// Without anyview, a part mailo does not draw itself has no preview.
#[cfg(not(feature = "anyview"))]
async fn beyond_mailo(_store: &Client, _message: MessageId, _index: usize) -> Drawn {
    Drawn::Said(copy::status::NO_PREVIEW.to_owned())
}

/// The stored attachment `by` places on from `viewing`'s among its message's, held to the ones
/// there are; `None` when there is none that way. A part still on the server is passed over:
/// Peek opens only what is here, as the strip does.
pub(super) async fn stepped(client: &Client, viewing: Viewing, by: i32) -> Option<Viewing> {
    // A message that cannot be read has no attachment to step to.
    let attachments = client
        .stored()
        .message(viewing.message)
        .await
        .ok()?
        .attachments;
    let here = |index: &usize| attachments.get(*index).is_some_and(|a| a.is_here());
    let next = if by > 0 {
        (viewing.index + 1..attachments.len()).find(here)
    } else {
        (0..viewing.index).rev().find(here)
    }?;
    Some(Viewing::of(viewing.message, next))
}

/// What Peek shows, when it is an attachment.
fn viewing_of(shell: &Shell) -> Option<Viewing> {
    match &shell.preview() {
        Some(Preview::Part(viewing)) => Some(*viewing),
        _ => None,
    }
}

/// The attachment's name, as it would be written.
async fn name_of(client: &Client, viewing: Viewing) -> String {
    client
        .stored()
        .message(viewing.message)
        .await
        // A message that cannot be read names no part.
        .ok()
        .and_then(|message| {
            message
                .attachments
                .get(viewing.index)
                .map(|a| mail_core::client::attach::safe_name(&a.name))
        })
        // A part that is not there has no name to show.
        .unwrap_or_default()
}

type Toasts = Option<ui_components::stack::toast_hub::ToastHub>;

/// Save the part to the downloads folder, as the strip's Save does, and say where in a toast.
fn save(viewing: Viewing, toasts: Toasts) {
    let client = mail_ui_kit::live::client();
    let dir = mail_ui_kit::files::save_dir();
    spawn(async move {
        let said = match client
            .attach()
            .save(viewing.message, viewing.index, &dir)
            .await
        {
            Ok(path) => {
                let origin = mail_ui_kit::downloads::origin(&client, viewing.message).await;
                mail_ui_kit::downloads::Saving::quick().end(Some(&path), origin);
                mail_ui_model::copy::toasts::saved_to(&path)
            }
            Err(why) => attachment_failure(why, copy::errors::ATTACHMENT_NOT_SAVED),
        };
        if let Some(toasts) = toasts {
            toasts.push(said, None);
        }
    });
}

/// What the window says when an attachment could not be written: core's own sentence when it is
/// one for people (the part is still on the server, or there is no such part), else `said`, with
/// core's words in the log.
#[track_caller]
fn attachment_failure(failure: mail_core::client::CallError, said: &str) -> String {
    use mail_core::client::Fault;
    match failure.fault() {
        Fault::AttachmentOnServer | Fault::NoAttachment => mail_ui_kit::remedy::told(failure),
        _ => plainly(said, failure),
    }
}

/// Where Open writes parts before the system opens them, so nothing lands among the person's
/// downloads unasked: a folder made for this run under the system's temporary folder with a name
/// no one can guess and only its owner may enter, and in it a folder for each message. A shared,
/// fixed name is one another user could make first, or leave a link in.
fn open_root() -> std::io::Result<PathBuf> {
    static OPENED: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    let root = match OPENED.get() {
        Some(root) => root,
        None => {
            let mut builder = tempfile::Builder::new();
            builder.prefix(OPEN_PREFIX);
            #[cfg(unix)]
            builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
            let made = builder.tempdir()?;
            OPENED.get_or_init(|| made)
        }
    };
    Ok(root.path().to_owned())
}

/// What the folder [`open_root`] makes for a run is named with.
pub const OPEN_PREFIX: &str = "mailo-open-";

/// How long a folder an earlier run's Open left must have gone unchanged before a window clears
/// it away: a window still running may be showing a file from one newer than this.
pub const LEFT_OPEN_FOR: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// Clear away the folders earlier runs' Open left in the system's temporary folder: each run
/// makes one ([`open_root`]) and nothing removes it, since its files may still be open in their
/// apps when the window closes. Only this user's, only folders (never a link to one), and only
/// those older than [`LEFT_OPEN_FOR`]. Best-effort: one that cannot be removed is left.
pub fn sweep_left_open() {
    sweep_in(&std::env::temp_dir(), std::time::SystemTime::now());
}

pub fn sweep_in(temp: &std::path::Path, now: std::time::SystemTime) {
    let Ok(entries) = std::fs::read_dir(temp) else {
        return;
    };
    let mine = Owner::of_new_folder_in(temp);
    for entry in entries.flatten() {
        if !entry.file_name().to_string_lossy().starts_with(OPEN_PREFIX) {
            continue;
        }
        let path = entry.path();
        // Not followed: a link named like ours is left as it is, and so is what it points at.
        let Ok(meta) = path.symlink_metadata() else {
            continue;
        };
        let old = meta
            .modified()
            .ok()
            .and_then(|at| now.duration_since(at).ok())
            .is_some_and(|age| age > LEFT_OPEN_FOR);
        if meta.is_dir() && mine.owns(&meta) && old {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "best-effort: what cannot be removed now is tried again at the next start"
            )]
            let _ = std::fs::remove_dir_all(&path);
        }
    }
}

/// Who a folder this process makes belongs to, to tell this user's folders from another's: the
/// owner's id on Unix, and `None` where there is none to compare or it could not be learnt.
struct Owner(
    #[cfg_attr(
        not(unix),
        expect(dead_code, reason = "owners are compared on Unix only")
    )]
    Option<u32>,
);

impl Owner {
    /// The owner of a folder made in `temp` now, and removed again.
    fn of_new_folder_in(temp: &std::path::Path) -> Owner {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            let made = tempfile::Builder::new()
                .prefix("mailo-probe-")
                .tempdir_in(temp);
            Owner(
                made.ok()
                    .and_then(|dir| dir.path().metadata().ok())
                    .map(|meta| meta.uid()),
            )
        }
        #[cfg(not(unix))]
        {
            let _ = temp;
            Owner(None)
        }
    }

    /// Whether `meta` is of something this user owns. Where there are no owners to compare (not
    /// Unix), the temporary folder is the user's own already.
    fn owns(&self, meta: &std::fs::Metadata) -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt as _;
            self.0 == Some(meta.uid())
        }
        #[cfg(not(unix))]
        {
            let _ = meta;
            true
        }
    }
}

/// Write the part into its message's folder under `root` for Open, and record the copy so
/// `attachments.remove_unedited` can remove it while it is unchanged.
pub async fn write_for_open(
    client: &Client,
    root: &Path,
    viewing: Viewing,
) -> Result<PathBuf, String> {
    let said = copy::errors::ATTACHMENT_NOT_OPENED;
    let dir = root.join(viewing.message.to_string());
    std::fs::create_dir_all(&dir).map_err(|why| plainly(said, why))?;
    let path = client
        .attach()
        .save(viewing.message, viewing.index, &dir)
        .await
        .map_err(|why| attachment_failure(why, said))?;
    mail_ui_kit::downloads::unedited::record(root, &path, viewing.message);
    Ok(path)
}

/// Open the part in the app the system gives its kind. From a press or a key: the write and the
/// opener run off the thread that draws, and only a failure is said.
pub(super) fn open_in_app(viewing: Viewing) {
    let client = mail_ui_kit::live::client();
    let toasts = try_consume_context::<ui_components::stack::toast_hub::ToastHub>();
    spawn(async move {
        let said = copy::errors::ATTACHMENT_NOT_OPENED;
        let opened = async {
            let root = open_root().map_err(|why| plainly(said, why))?;
            let path = write_for_open(&client, &root, viewing).await?;
            tokio::task::spawn_blocking(move || {
                mail_ui_kit::downloads::open_file(&path).map_err(|why| why.told(said))
            })
            .await
            .unwrap_or_else(|why| Err(plainly(said, why)))
        }
        .await;
        if let (Err(said), Some(toasts)) = (opened, toasts) {
            toasts.push(said, None);
        }
    });
}

/// Peek on an attachment. Mounted while `Shell::preview` is a part.
#[component]
pub(super) fn PartPeek(shell: Signal<Shell>) -> Element {
    let toasts = use_hook(try_consume_context::<ui_components::stack::toast_hub::ToastHub>);
    // The part and the page, and nothing else of the shell: the count written back below must
    // not draw the page again.
    let wanted = use_memo(move || {
        viewing_of(&shell.read()).map(|viewing| (viewing.message, viewing.index, viewing.page))
    });
    let hours = mail_ui_kit::clock::hours();
    // The attachment's name, read again with the part.
    let named = use_resource(move || {
        let client = mail_ui_kit::live::client();
        let wanted = wanted();
        async move {
            let (message, index, _) = wanted?;
            Some(name_of(&client, Viewing::of(message, index)).await)
        }
    });
    let drawn = use_resource(move || {
        let client = mail_ui_kit::live::client();
        let wanted = wanted();
        async move {
            let (message, index, page) = wanted?;
            let drawn = draw(&client, message, index, page, hours).await;
            if let Drawn::Page(page) = &drawn {
                let mut shell = shell;
                let known = viewing_of(&shell.peek());
                if let Some(viewing) = known.filter(|v| (v.message, v.index) == (message, index)) {
                    let settled = Viewing {
                        page: page.number,
                        pages: Some(page.count),
                        ..viewing
                    };
                    if settled != viewing {
                        shell
                            .write()
                            .read_on(|reading| reading.preview = Some(Preview::Part(settled)));
                    }
                }
            }
            Some(drawn)
        }
    });
    let Some(viewing) = viewing_of(&shell.read()) else {
        return rsx! {};
    };
    // Until the name is read the head says none.
    let name = named.read().clone().flatten().unwrap_or_default();
    // What was drawn for another part (the arrows moved on) is not shown under this one's name.
    let drawn = drawn
        .read()
        .clone()
        .flatten()
        .filter(|_| wanted() == Some((viewing.message, viewing.index, viewing.page)));
    let pages = matches!(drawn, Some(Drawn::Page(_)))
        .then_some(viewing.pages)
        .flatten();
    let main = match drawn {
        None => rsx! { p { {copy::status::LOADING} } },
        Some(Drawn::Picture(picture)) => rsx! {
            img { class: css::peek_picture, alt: "{name}", src: "{picture.uri}" }
        },
        Some(Drawn::Page(page)) => rsx! {
            img {
                class: "{css::peek_picture} {css::peek_sheet}",
                alt: copy::aria::page_picture(&name, page.number + 1),
                src: "{page.picture.uri}",
            }
        },
        Some(Drawn::Sheet(sheet)) => rsx! { SheetView { sheet } },
        #[cfg(feature = "anyview")]
        Some(Drawn::Looked(looked)) => rsx! {
            div { class: css::peek_card,
                anyview_card::Card {
                    name: looked.name,
                    page: looked.page,
                    facts: looked
                        .facts
                        .into_iter()
                        .map(|(label, value)| Fact::new(label, value))
                        .collect::<Vec<_>>(),
                }
            }
        },
        Some(Drawn::Said(why)) => rsx! { EmptyState { title: why } },
    };
    rsx! {
        ui_components::components::app::peek::Peek {
            mode: PeekMode::Center,
            label: name.clone(),
            onclose: move |()| super::close(shell),
            div { class: css::peek_body,
                div { class: css::peek_head,
                    h3 { class: "{css::peek_name} {shared::truncate}", dir: dir_of(&name), "{name}" }
                    if let Some(count) = pages {
                        Button {
                            bezel: Bezel::Toolbar,
                            image: ImagePosition::Only,
                            icon: Some(IconSource::Glyph(Icon::ChevronUp)),
                            label: copy::aria::PREVIOUS_PAGE.to_owned(),
                            title: Some(copy::aria::PREVIOUS_PAGE.to_owned()),
                            title_shortcut: Some(ui_components::prelude::Shortcut(vec![ShortcutKey::Up])),
                            availability: mail_ui_kit::press::available(viewing.page > 0),
                            onclick: mail_ui_kit::press::on_primary(move || super::pressed(|| super::turn(shell, -1))),
                        }
                        span { class: css::peek_page, {copy::status::page_of(viewing.page + 1, count)} }
                        Button {
                            bezel: Bezel::Toolbar,
                            image: ImagePosition::Only,
                            icon: Some(IconSource::Glyph(Icon::ChevronDown)),
                            label: copy::aria::NEXT_PAGE.to_owned(),
                            title: Some(copy::aria::NEXT_PAGE.to_owned()),
                            title_shortcut: Some(ui_components::prelude::Shortcut(vec![ShortcutKey::Down])),
                            availability: mail_ui_kit::press::available(viewing.page + 1 < count),
                            onclick: mail_ui_kit::press::on_primary(move || super::pressed(|| super::turn(shell, 1))),
                        }
                    }
                    Button {
                        label: copy::controls::SAVE.to_owned(),
                        onclick: mail_ui_kit::press::on_primary(move || super::pressed(|| save(viewing, toasts))),
                    }
                    Button {
                        label: copy::controls::OPEN.to_owned(),
                        title_shortcut: mail_ui_kit::actions::open_in_app_tip(),
                        onclick: mail_ui_kit::press::on_primary(move || super::pressed(|| open_in_app(viewing))),
                    }
                }
                div { class: css::peek_main, {main} }
            }
        }
    }
}

/// A calendar, a contact or a message: its title, its facts and its text.
#[component]
fn SheetView(sheet: Sheet) -> Element {
    let facts: Vec<ui_components::components::fields::fact_list::Fact> = sheet
        .facts
        .iter()
        .map(|(label, value)| {
            ui_components::components::fields::fact_list::Fact::new(*label, value.as_str())
        })
        .collect();
    rsx! {
        div { class: css::peek_own,
            h2 { class: css::peek_own_title, dir: dir_of(&sheet.title), "{sheet.title}" }
            ui_components::components::fields::fact_list::FactList { facts }
            if let Some(text) = sheet.text {
                p { class: css::peek_own_text, "{text}" }
            }
        }
    }
}
