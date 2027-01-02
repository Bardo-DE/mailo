//! Files onto the draft: the Attach button's dialog, and files dropped on the page from a file
//! manager. Both hand paths to [`take`], so a dropped file is refused, read and stored exactly
//! as a picked one is.
//!
//! Pictures into the body: `/` › Image's dialog, a picture dropped on the page, and one pasted
//! from the clipboard. Each is stored on the draft as one of its parts and shown where the caret
//! is (`float::insert_image`); it goes out inline, in the HTML's `multipart/related`.

use std::io::Read;
use std::path::{Path, PathBuf};

use dioxus::prelude::*;
use mail_core::client::compose::Carried;
use mail_core::client::{CallError, Fault};
use ui_components::components::controls::button_model::{Bezel, ImagePosition};
use ui_components::file_drop::drag::FileDrop;
use ui_components::file_drop::hook::{FileDropHandle, use_file_drop};
use ui_components::prelude::*;
use ui_components::style::tokens::control_size::ControlSize;

use super::life;
use super::page::{Guard, Held, Keeps, Notice, Page};
use mail_domain::ContentId;
use mail_domain::mime::INLINE_BUDGET;
use mail_logic::editor::{Node, Object};
use mail_ui_kit::press::on_primary;
use mail_ui_model::copy;
use mail_ui_model::settings::MessageFormat;

/// The foot's file picker, its glyph alone with a tip: the native dialog (`ui::pick`). Each file
/// chosen lands on the draft and in the strip at the body's end.
#[component]
pub(super) fn Attach(page: Signal<Page>) -> Element {
    let label = mail_ui_model::copy::controls::ATTACH;
    rsx! {
        Button {
            bezel: Bezel::Toolbar,
            label,
            image: ImagePosition::Only,
            size: ControlSize::Large,
            icon: Icon::Paperclip,
            title: label.to_owned(),
            onclick: on_primary(move || choose(page)),
        }
    }
}

/// Open the file picker; what is chosen is attached. The foot's Attach and `/` › Attachment both
/// come here.
pub(super) fn choose(page: Signal<Page>) {
    mail_ui_kit::pick::choose(mail_ui_kit::pick::Ask::Attachments, None, move |paths| {
        take(
            page,
            paths.into_iter().map(|path| (path, Lands::Files)).collect(),
        );
    });
}

/// Open the file picker for pictures; each chosen is shown in the body at the caret: `/` › Image.
pub(super) fn choose_image(page: Signal<Page>) {
    mail_ui_kit::pick::choose(mail_ui_kit::pick::Ask::Images, None, move |paths| {
        take(
            page,
            paths.into_iter().map(|path| (path, Lands::Body)).collect(),
        );
    });
}

/// The page as a drop target: files let go on it are attached, in the order they came, and a
/// picture the body can show is shown in it, at the caret. Its element takes the handle's
/// `onmounted` and `data-drop`.
pub(super) fn use_drop_target(page: Signal<Page>) -> FileDropHandle {
    // The drop handler is an event, not the component body, so reading can start here.
    use_file_drop(move |files: FileDrop| {
        let landing = files
            .paths
            .into_iter()
            .map(|path| {
                let picture =
                    mail_core::client::compose::shows_inline(&mail_ui_kit::pick::file_name(&path));
                (path, if picture { Lands::Body } else { Lands::Files })
            })
            .collect();
        take(page, landing);
    })
}

/// Take the drag on the page itself while its files are over `target`: the page's `ondragover`.
///
/// The window asks both the UI kit's drop board and the page whether a drop is taken, the page
/// last, and tells the platform no where nothing on the page says yes.
pub(super) fn take_drag(target: &FileDropHandle, event: &DragEvent) {
    match target.place() {
        DropState::Target => {
            event.prevent_default();
            event.data_transfer().set_drop_effect("copy");
        }
        DropState::Idle | DropState::Source | DropState::Accepts => {}
    }
}

/// The picture on the clipboard, `png`, shown in the body at the caret: a paste the surface
/// brought nothing for (`mail_ui_kit::pasted_image`). Called from a paste, in a task.
pub(super) async fn paste_image(mut page: Signal<Page>, png: Vec<u8>) {
    let name = mail_ui_model::copy::fields::PASTED_IMAGE;
    if page.peek().keeps != Keeps::Draft {
        if let Err(why) = hold(page, name, &png) {
            page.write().notice = Some(Notice::Failed(why));
        }
        return;
    }
    let lands = shown_in(page.peek().format, Lands::Body);
    let placed = match lands {
        Lands::Body => into_body(page, name, &png).await,
        Lands::Files => as_file(page, name, &png).await.map_err(BodyRefused::Said),
    };
    match placed {
        Ok(()) => {}
        Err(BodyRefused::Said(why)) => page.write().notice = Some(Notice::Failed(why)),
        // A pasted picture the body cannot hold is kept as a file, as a dropped one is.
        Err(BodyRefused::AsFile) => {
            if let Err(why) = as_file(page, name, &png).await {
                page.write().notice = Some(Notice::Failed(why));
            }
        }
    }
}

/// Where a file read in goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lands {
    /// Onto the draft, as a file in the strip at the body's end.
    Files,
    /// Into the body, as a picture at the caret.
    Body,
}

/// Where a file wanted `wanted` goes on a page written as `format`: a plain-text message has no
/// HTML to show a picture in, so everything on it is a file.
fn shown_in(format: MessageFormat, wanted: Lands) -> Lands {
    match format {
        MessageFormat::Plain => Lands::Files,
        MessageFormat::Rich => wanted,
    }
}

/// Why a picture was not put into the body: it goes as a file instead, or the person is told.
#[derive(Debug, PartialEq, Eq)]
enum BodyRefused {
    /// Not a picture the body can show, or too large for the pictures in one body: it is still a
    /// file that can be sent.
    AsFile,
    Said(String),
}

impl BodyRefused {
    fn of(why: CallError) -> Self {
        match why.fault() {
            Fault::NotAnInlineImage | Fault::InlineImagesTooBig => BodyRefused::AsFile,
            _ => BodyRefused::Said(mail_ui_kit::remedy::told(why)),
        }
    }
}

/// A file asked for, read when it is a regular file within what may be attached.
enum Picked {
    Read(Vec<u8>),
    TooLarge,
    Folder,
    Unreadable,
}

/// Read `path`. A symbolic link is followed, and read only if what it names is a regular file:
/// a folder is refused rather than walked, and a pipe or a device is never opened, since opening
/// one can wait for good. The size is checked before reading, so a 4 GB file is refused rather
/// than read, and the read stops past `cap` in case the file grew in between.
fn read_picked(path: &Path, cap: u64) -> Picked {
    let Ok(meta) = std::fs::metadata(path) else {
        return Picked::Unreadable;
    };
    if meta.is_dir() {
        return Picked::Folder;
    }
    if !meta.is_file() {
        return Picked::Unreadable;
    }
    if meta.len() > cap {
        return Picked::TooLarge;
    }
    let Ok(file) = std::fs::File::open(path) else {
        return Picked::Unreadable;
    };
    let mut bytes = Vec::new();
    match file.take(cap.saturating_add(1)).read_to_end(&mut bytes) {
        Ok(_) if bytes.len() as u64 > cap => Picked::TooLarge,
        Ok(_) => Picked::Read(bytes),
        Err(_) => Picked::Unreadable,
    }
}

/// Store each of `paths` on the draft, in order, each read on a blocking thread, where it
/// [`Lands`]. What could not be stored is named in one note once all have been tried.
fn take(mut page: Signal<Page>, paths: Vec<(PathBuf, Lands)>) {
    spawn(async move {
        let from = page.peek().from.clone();
        let cap = mail_ui_kit::live::client()
            .compose()
            .attach_cap(&from)
            .await;
        let mut refused = Vec::new();
        for (path, lands) in paths {
            let name = mail_ui_kit::pick::file_name(&path);
            let picked = tokio::task::spawn_blocking(move || read_picked(&path, cap))
                .await
                .unwrap_or(Picked::Unreadable);
            let bytes = match picked {
                Picked::Read(bytes) => bytes,
                Picked::TooLarge => {
                    refused.push(format!("{name} is too large to send."));
                    continue;
                }
                Picked::Folder => {
                    refused.push(format!("{name} is a folder. Attach its files instead."));
                    continue;
                }
                Picked::Unreadable => {
                    refused.push(format!("Can’t read {name}"));
                    continue;
                }
            };
            // With no draft under the page, a picture is all it can take.
            if page.peek().keeps != Keeps::Draft {
                if let Err(why) = hold(page, &name, &bytes) {
                    refused.push(why);
                }
                continue;
            }
            if shown_in(page.peek().format, lands) == Lands::Body {
                match into_body(page, &name, &bytes).await {
                    Ok(()) => continue,
                    Err(BodyRefused::Said(why)) => {
                        refused.push(why);
                        continue;
                    }
                    // A photo too large to embed, or a type the body does not draw, is attached.
                    Err(BodyRefused::AsFile) => {}
                }
            }
            if let Err(why) = as_file(page, &name, &bytes).await {
                refused.push(why);
            }
        }
        if !refused.is_empty() {
            page.write().notice = Some(Notice::Failed(refused.join("; ")));
        }
    });
}

/// Show the picture `bytes`, named `name`, on a page with no draft under it, which holds it. The
/// words for why not, when it is not a picture the body can show or the pictures on the page
/// would come to more than a message's body may carry.
fn hold(mut page: Signal<Page>, name: &str, bytes: &[u8]) -> Result<(), String> {
    let kind = mail_logic::compose::media_type_of(name);
    let Some(mime) = mail_domain::embeddable(&kind) else {
        return Err(copy::errors::not_a_picture(name));
    };
    let mut page = page.write();
    // Measured as a reopened draft spends them: as base64. Only those on the page now count.
    let shown: usize = page
        .held
        .iter()
        .filter(|held| shows(&page.session.doc.nodes, &held.cid))
        .map(|held| held.bytes.len())
        .chain([bytes.len()])
        .map(|size| size.div_ceil(3) * 4)
        .sum();
    if shown > INLINE_BUDGET {
        let limit = mail_domain::human_size(INLINE_BUDGET as u64 / 4 * 3);
        return Err(copy::errors::pictures_too_large(name, &limit));
    }
    let cid = match page.keeps {
        // The number is the page's own: it holds every picture it has ever shown.
        Keeps::Template => {
            ContentId::parse(&format!("img{}.{}@mailo", page.held.len() + 1, page.draft))
        }
        Keeps::Signature | Keeps::Draft => Some(ContentId::of_signature_picture(bytes)),
    };
    // Neither way writes an empty id.
    let Some(cid) = cid else {
        return Ok(());
    };
    if page.held.iter().all(|held| held.cid != cid) {
        page.held.push(Held {
            cid: cid.clone(),
            mime,
            name: name.to_owned(),
            bytes: bytes.into(),
        });
    }
    page.images.insert(&cid, &kind, bytes);
    super::float::insert_image(&mut page, &cid);
    Ok(())
}

/// Whether `nodes` show the picture `cid`.
fn shows(nodes: &[Node], cid: &ContentId) -> bool {
    nodes.iter().any(|node| {
        matches!(node, Node::Object(Object::Image { src, .. }) if src.cid().as_ref() == Some(cid))
    })
}

/// Store `bytes`, named `name`, on the draft as a file in the strip at the body's end.
async fn as_file(mut page: Signal<Page>, name: &str, bytes: &[u8]) -> Result<(), String> {
    let client = mail_ui_kit::live::client();
    let draft = page.peek().draft;
    let now = jiff::Timestamp::now();
    life::save_shown(&client, page, now).await?;
    let stored = client
        .compose()
        .attach_bytes(draft, name, bytes, now)
        .await
        .map_err(mail_ui_kit::remedy::told)?;
    let attached = client.compose().attached_to(&stored).await;
    let mut write = page.write();
    write.attached = attached;
    cleared(&mut write);
    Ok(())
}

/// The files changed: what stopped the last Send is forgotten, and a warning names what is still
/// lacking.
fn cleared(page: &mut Page) {
    if !matches!(page.guard, Guard::Warn(_)) {
        page.guard = Guard::Clear;
    }
    page.recheck_warning();
}

/// Take `file` off the draft, `copies` of which the strip showed ([`detach_file`]).
///
/// [`detach_file`]: mail_core::client::Compose::detach_file
pub(super) fn remove(mut page: Signal<Page>, file: Carried, copies: usize) {
    page.write().let_go(&file);
    spawn(async move {
        let client = mail_ui_kit::live::client();
        let draft = page.peek().draft;
        let now = jiff::Timestamp::now();
        let removed = async {
            life::save_shown(&client, page, now).await?;
            client
                .compose()
                .detach_file(draft, file, copies, now)
                .await
                .map_err(mail_ui_kit::remedy::told)
        };
        match removed.await {
            Ok(stored) => {
                let attached = client.compose().attached_to(&stored).await;
                let mut write = page.write();
                write.attached = attached;
                cleared(&mut write);
            }
            Err(why) => page.write().notice = Some(Notice::Failed(why)),
        }
    });
}

/// Store the picture `bytes`, named `name`, on the draft, and show it in the body at the caret,
/// as one undo step. The page is saved first, so the client's draft is the page's when the
/// picture is added to it. A picture the body cannot take is [`BodyRefused::AsFile`].
async fn into_body(mut page: Signal<Page>, name: &str, bytes: &[u8]) -> Result<(), BodyRefused> {
    let client = mail_ui_kit::live::client();
    let draft = page.peek().draft;
    let now = jiff::Timestamp::now();
    life::save_shown(&client, page, now)
        .await
        .map_err(BodyRefused::Said)?;
    let (stored, cid) = client
        .compose()
        .attach_inline(draft, name, bytes, now)
        .await
        .map_err(BodyRefused::of)?;
    let mime = stored
        .attachments
        .iter()
        .find(|part| part.cid.as_ref() == Some(&cid))
        .map(|part| part.mime.clone());
    let mut write = page.write();
    if let Some(mime) = mime {
        write.images.insert(&cid, &mime, bytes);
    }
    super::float::insert_image(&mut write, &cid);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{BodyRefused, Lands, Picked, read_picked, shown_in};
    use mail_core::client::compose::ATTACHMENT_BUDGET;
    use mail_core::client::{CallError, Fault};
    use mail_ui_model::settings::MessageFormat;

    /// A picture the body cannot take is attached; every other refusal is said.
    #[test]
    fn a_picture_the_body_cannot_hold_goes_as_a_file() {
        assert_eq!(
            BodyRefused::of(CallError::new(
                Fault::InlineImagesTooBig,
                "too many pictures"
            )),
            BodyRefused::AsFile
        );
        assert_eq!(
            BodyRefused::of(CallError::new(Fault::NotAnInlineImage, "not a picture")),
            BodyRefused::AsFile
        );
        assert!(matches!(
            BodyRefused::of(CallError::new(Fault::DraftOnItsWay, "on its way")),
            BodyRefused::Said(_)
        ));
    }

    /// A plain-text message has no HTML to show a picture in: all of it goes as files.
    #[test]
    fn on_a_plain_text_message_every_file_is_a_file() {
        assert_eq!(shown_in(MessageFormat::Plain, Lands::Body), Lands::Files);
        assert_eq!(shown_in(MessageFormat::Plain, Lands::Files), Lands::Files);
        assert_eq!(shown_in(MessageFormat::Rich, Lands::Body), Lands::Body);
        assert_eq!(shown_in(MessageFormat::Rich, Lands::Files), Lands::Files);
    }

    fn kind(picked: &Picked) -> &'static str {
        match picked {
            Picked::Read(_) => "read",
            Picked::TooLarge => "too large",
            Picked::Folder => "folder",
            Picked::Unreadable => "unreadable",
        }
    }

    #[test]
    fn only_a_regular_file_within_the_budget_is_read() {
        let dir = tempfile::tempdir().unwrap_or_else(|why| panic!("a temp dir: {why}"));
        let at = |name: &str| dir.path().join(name);
        std::fs::write(at("note.txt"), "hello").unwrap_or_else(|why| panic!("{why}"));
        std::fs::create_dir(at("photos")).unwrap_or_else(|why| panic!("{why}"));
        std::fs::File::create(at("huge.bin"))
            .and_then(|file| file.set_len(ATTACHMENT_BUDGET + 1))
            .unwrap_or_else(|why| panic!("{why}"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink(at("note.txt"), at("to-note")).unwrap_or_else(|why| panic!("{why}"));
            symlink(at("photos"), at("to-photos")).unwrap_or_else(|why| panic!("{why}"));
            symlink(at("gone"), at("to-gone")).unwrap_or_else(|why| panic!("{why}"));
        }
        let mut cases = vec![
            ("note.txt", "read"),
            ("photos", "folder"),
            ("huge.bin", "too large"),
            ("missing", "unreadable"),
        ];
        if cfg!(unix) {
            cases.extend([
                ("to-note", "read"),
                ("to-photos", "folder"),
                ("to-gone", "unreadable"),
            ]);
        }
        for (name, expected) in cases {
            let picked = read_picked(&at(name), ATTACHMENT_BUDGET);
            assert_eq!(kind(&picked), expected, "{name}");
        }
        #[cfg(unix)]
        match read_picked(&at("to-note"), ATTACHMENT_BUDGET) {
            Picked::Read(bytes) => assert_eq!(bytes, b"hello", "the link read as its file"),
            other => panic!("the link to a file was {}", kind(&other)),
        }
    }
}
