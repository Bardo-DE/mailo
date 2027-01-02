//! The native file dialog: the sheets' File… and Folder…, the composer's Attach and the
//! Contacts sheet's Import….
//!
//! `rfd` through the desktop portal, so it opens the desktop's own dialog. The dialog blocks
//! until it is answered, so it is opened on a blocking thread, from the click.
//!
//! What opens it is a [`Dialogs`] seam, like `pgp::Seams` and the printer's: a test hands the
//! window its own answers (a root context, built with [`Dialogs::with_answer`] from outside the
//! crate), and in the window's own tests the real one answers nothing, so no test ever opens a
//! dialog.

use std::path::PathBuf;
use std::sync::Arc;

use dioxus::prelude::*;

/// What to ask the dialog for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// One file: an mbox, a `.eml` or an `.emlx`.
    File,
    /// A directory: a Maildir, Apple Mail's mailboxes, a Thunderbird profile, or where an export
    /// goes.
    Folder,
    /// Any number of files of any kind, to attach to a draft.
    Attachments,
    /// Any number of vCard or CSV files, to import into Contacts.
    Cards,
    /// Any number of pictures, to show in a draft's body: `/` › Image.
    Images,
    /// One picture, for a contact's photo.
    Picture,
}

/// The dialog: what was asked and where it starts, to what was chosen. Nothing, when it is
/// cancelled.
pub type Answer = dyn Fn(Ask, Option<PathBuf>) -> Vec<PathBuf> + Send + Sync;

/// Whatever answers the window's file dialogs, as a root context.
#[derive(Clone)]
pub struct Dialogs(pub Arc<Answer>);

impl std::fmt::Debug for Dialogs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Dialogs")
    }
}

impl Dialogs {
    /// Dialogs that `answer` answers: what was asked and where it starts, to what was chosen,
    /// called off the UI thread as the desktop's dialog would be. For tests: no real dialog.
    pub fn with_answer(
        answer: impl Fn(Ask, Option<PathBuf>) -> Vec<PathBuf> + Send + Sync + 'static,
    ) -> Dialogs {
        Dialogs(Arc::new(answer))
    }

    /// The desktop's dialog. In the window's own tests, one that answers nothing: a window drawn by
    /// a test has no business opening a dialog.
    fn real() -> Dialogs {
        if cfg!(any(test, feature = "testing")) {
            return Dialogs(Arc::new(|_, _| Vec::new()));
        }
        Dialogs(Arc::new(|ask, start| {
            let mut dialog = rfd::FileDialog::new();
            if let Some(start) = start {
                dialog = dialog.set_directory(start);
            }
            match ask {
                Ask::File => dialog.pick_file().into_iter().collect(),
                Ask::Folder => dialog.pick_folder().into_iter().collect(),
                Ask::Attachments => dialog.pick_files().unwrap_or_default(),
                Ask::Cards => dialog
                    .add_filter(
                        mail_ui_model::copy::titles::CONTACT_FILES,
                        &["vcf", "vcard", "csv"],
                    )
                    .pick_files()
                    .unwrap_or_default(),
                // What `mail_logic::compose::shows_inline` takes.
                Ask::Images => dialog
                    .add_filter(
                        mail_ui_model::copy::fields::PICTURES,
                        &["png", "jpg", "jpeg", "gif", "webp"],
                    )
                    .pick_files()
                    .unwrap_or_default(),
                Ask::Picture => dialog
                    .add_filter(
                        mail_ui_model::copy::fields::PICTURE_FILES,
                        &["png", "jpg", "jpeg", "gif", "webp"],
                    )
                    .pick_file()
                    .into_iter()
                    .collect(),
            }
        }))
    }
}

/// Every ask a test's dialog was handed, with where it was to start.
#[cfg(any(test, feature = "testing"))]
pub type Asked = Arc<std::sync::Mutex<Vec<(Ask, Option<PathBuf>)>>>;

#[cfg(any(test, feature = "testing"))]
impl Dialogs {
    /// A dialog that answers every ask with `paths`, and keeps what it was asked.
    pub fn answering(paths: Vec<PathBuf>) -> (Dialogs, Asked) {
        let asked = Asked::default();
        let kept = asked.clone();
        let dialogs = Dialogs(Arc::new(move |ask, start| {
            kept.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((ask, start));
            paths.clone()
        }));
        (dialogs, asked)
    }
}

/// Open the dialog for `ask` in `start`, and hand what was chosen to `chosen`. Nothing, when
/// it is cancelled.
pub fn choose(ask: Ask, start: Option<PathBuf>, chosen: impl FnOnce(Vec<PathBuf>) + 'static) {
    let dialogs = try_consume_context::<Dialogs>().unwrap_or_else(Dialogs::real);
    spawn(async move {
        let picked = tokio::task::spawn_blocking(move || (dialogs.0)(ask, start)).await;
        if let Ok(paths) = picked
            && !paths.is_empty()
        {
            chosen(paths);
        }
    });
}

/// The name a picked file goes by: its last component.
pub fn file_name(path: &std::path::Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// The system's own message dialog with one button, Quit, for when mailo cannot open a window of
/// its own. Returns when it is answered. On Linux it is `zenity`'s, the only one `rfd` shows
/// messages with: without it nothing is shown, and `rfd` logs that.
pub fn say_and_quit(title: &str, message: &str) {
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title(title)
        .set_description(message)
        .set_buttons(rfd::MessageButtons::OkCustom(
            mail_ui_model::copy::controls::QUIT.to_owned(),
        ))
        .show();
}
