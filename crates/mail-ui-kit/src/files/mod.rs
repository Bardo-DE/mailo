//! Mail files in the window: "Import mail…" and "Export mail…" from ⌘K.
//!
//! [`work`] is every question and every write, as functions of a store and a path; the two
//! sheets only draw what it answers. The path is typed, and a Maildir, Apple Mail's mailboxes and a Thunderbird profile are directories. The native
//! dialog beside the field (`ui::pick`) goes through the desktop portal.
//!
//! Both jobs run on a blocking thread, spawned from the click, and their progress comes
//! back through a counter the task reads while it waits — the progress callback runs on that
//! thread, where no signal may be written.

mod export_sheet;
mod import_sheet;
mod sandbox;
pub mod work;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use dioxus::prelude::*;
use ui_components::components::content::label::{LabelRole, LabelStyle};
use ui_components::prelude::*;

use crate::motion::{Follow, tell};
use crate::pending::Meter;
use crate::style::css;
use crate::view::{FileSheet, Shell};

pub use sandbox::Sandbox;

/// Where the sheets suggest and start, and Save writes: the downloads directory, unless the
/// window was handed another one. Tests hand one as a root context, so nothing looks at the real
/// downloads directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveDir(pub std::path::PathBuf);

/// Where a file is saved without asking: the folder chosen in Settings
/// (`attachments.downloads_folder`), else the one [`SaveDir`] names.
pub fn save_dir() -> std::path::PathBuf {
    crate::prefs::current()
        .attachments
        .downloads_in()
        .or_else(|| try_consume_context::<SaveDir>().map(|dir| dir.0))
        .unwrap_or_else(mail_core::client::attach::downloads_dir)
}

/// Open the Import sheet with an empty path. Its field takes the cursor as it mounts.
pub fn open_import(mut shell: Signal<Shell>) {
    shell.write().files = Some(FileSheet::Import {
        path: String::new(),
    });
}

/// Open the Export sheet on what the window is showing. Its first field takes the cursor as it
/// mounts.
pub fn open_export(mut shell: Signal<Shell>) {
    let (query, place) = {
        let shell = shell.peek();
        (work::prefill(&shell), work::listed_shown(&shell))
    };
    shell.write().files = Some(FileSheet::Export { query, place });
}

/// Close the sheet.
pub fn close(mut shell: Signal<Shell>) {
    shell.write().files = None;
}

/// Whichever sheet is open. Mounted while `shell.files` is `Some`.
#[component]
pub fn FilesSheet(shell: Signal<Shell>) -> Element {
    match shell.read().files {
        Some(FileSheet::Import { .. }) => rsx! { import_sheet::ImportSheet { shell } },
        Some(FileSheet::Export { .. }) => rsx! { export_sheet::ExportSheet { shell } },
        None => rsx! {},
    }
}

/// Where a job stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    /// Nothing started.
    Ready,
    /// Running: messages done so far, of how many.
    Running { done: usize, of: usize },
    /// Finished, and what it said.
    Finished(String),
    /// Stopped, and why.
    Failed(String),
}

impl Phase {
    pub fn running(&self) -> bool {
        matches!(self, Phase::Running { .. })
    }
}

/// How often a running job's counter is read into the sheet.
const TICK: std::time::Duration = std::time::Duration::from_millis(120);

/// The counter a running job reports to: how many it has done so far.
pub type Progress = Arc<dyn Fn(usize) + Send + Sync>;

/// Run `job`, drawing its counter into `phase` while it runs, and say what it said in the sheet
/// and the toast. `after` runs once it has succeeded: a job that failed leaves what was asked for
/// as it was, to be corrected.
///
/// Call it from an event handler: that is where a spawned task is polled.
pub fn run<F>(
    mut phase: Signal<Phase>,
    of: usize,
    job: impl FnOnce(Progress) -> F + 'static,
    mut after: impl FnMut() + 'static,
) where
    F: std::future::Future<Output = Result<String, String>> + 'static,
{
    if phase.peek().running() {
        return;
    }
    phase.set(Phase::Running { done: 0, of });
    let seen = Arc::new(AtomicUsize::new(0));
    let writer = seen.clone();
    spawn(async move {
        let mut job = std::pin::pin!(job(Arc::new(move |done: usize| {
            writer.store(done, Ordering::Relaxed);
        })));
        let outcome = loop {
            tokio::select! {
                done = &mut job => break done,
                () = tokio::time::sleep(TICK) => {
                    let done = seen.load(Ordering::Relaxed);
                    phase.set(Phase::Running { done, of });
                }
            }
        };
        match outcome {
            Ok(said) => {
                tell(said.clone(), Follow::Nothing);
                phase.set(Phase::Finished(said));
                after();
            }
            Err(why) => phase.set(Phase::Failed(why)),
        }
    });
}

/// Take down the last job's result: what it was asked for has been changed since. A job still
/// running keeps its progress.
fn outdated(mut phase: Signal<Phase>) {
    let done = matches!(*phase.peek(), Phase::Finished(_) | Phase::Failed(_));
    if done {
        phase.set(Phase::Ready);
    }
}

/// The progress line and bar, or the result, under a sheet's fields: the UI kit's progress bar and
/// labels.
#[component]
pub fn Report(phase: Phase, verb: &'static str) -> Element {
    match phase {
        Phase::Ready => rsx! {},
        Phase::Running { done, of } => {
            let share = (done.min(of) * 1000).checked_div(of).unwrap_or(0);
            let total = if of > 0 {
                format!("{} of {}", work::grouped(done), work::messages(of))
            } else {
                work::messages(done)
            };
            rsx! {
                div { class: css::sheet_report,
                    Meter { label: format!("{verb}… {total}"), thousandths: u16::try_from(share).unwrap_or(1000) }
                }
            }
        }
        Phase::Finished(said) => rsx! {
            div { class: css::sheet_report, role: "status", Label { text: said, role: LabelRole::Secondary } }
        },
        Phase::Failed(why) => rsx! {
            div { class: css::sheet_report, role: "alert",
                Label { text: why, role: LabelRole::Primary, style: LabelStyle::Headline }
            }
        },
    }
}

/// `path` with the home directory written `~`, as the fields show a hint. Compared by whole
/// components: `/home/ann2` is not inside `/home/ann`.
pub fn tilde(path: &std::path::Path, home: Option<&std::ffi::OsStr>) -> String {
    match home
        .map(std::path::Path::new)
        .and_then(|home| path.strip_prefix(home).ok())
    {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        // Joined, so the separator is this platform's: `~/Mail` here, `~\Mail` on Windows.
        Some(rest) => std::path::Path::new("~").join(rest).display().to_string(),
        None => path.display().to_string(),
    }
}

/// [`tilde`] against this user's home directory.
pub(crate) fn tilde_here(path: &std::path::Path) -> String {
    tilde(
        path,
        mail_core::client::config::home_dir()
            .as_deref()
            .map(std::path::Path::as_os_str),
    )
}
