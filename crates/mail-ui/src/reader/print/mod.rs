//! Printing the open conversation from the window: Print, and Save for printing.
//!
//! The document is [`mail_core::client::html_document`]'s, the one `mailo print` writes, so the window and the command
//! cannot disagree about what a printout holds. Building it reads every message's stored bytes,
//! so it is done on a blocking thread started by the click or the key that asked for it, and never
//! from a component body.
//!
//! There is no webview anywhere. The document becomes a PDF through the UI kit (`ui_blitz::pdf`,
//! [`paper`]), and Print hands that PDF to the system's print dialog (`ui_blitz::print_dialog`,
//! through a [`Printer`], which a test replaces). Save for printing writes the same PDF into the
//! downloads directory, beside where an attachment goes, and says where. A remote image prints
//! only when the reader's consent covers its message as the PDF is made; it is then fetched
//! through the Reader view's own fetcher, on the same blocking thread, and drawn from the bytes
//! as a `data:` URI ([`Sources`]). Without that consent nothing is fetched, and the image is
//! named where it stood.

pub mod tool;
// The printout as a PDF.
pub mod paper;

pub use tool::PrintMenu;

use dioxus::prelude::*;
use jiff::{Timestamp, tz::TimeZone};
use mail_core::client::Client;
#[cfg(any(test, feature = "testing"))]
use mail_core::client::html_document::Printed;
use mail_domain::{MessageId, ThreadId};
use mail_logic::reader::Pages;
use mail_ui_kit::motion::{motion, tell_through};
use std::path::Path;

pub use native_print::Printer;
pub use native_print::Sources;
use native_print::{print_on_paper, saved_bytes};

/// What to print: a conversation or one message of it, and whether each message starts a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Job {
    pub thread: ThreadId,
    pub pages: Pages,
    /// The one message to print; `None` for the whole conversation.
    pub only: Option<MessageId>,
}

impl Job {
    /// The id the document is made of: the message's, or else the conversation's.
    pub fn id(&self) -> uuid::Uuid {
        self.only
            .map_or(*self.thread.as_uuid(), |message| *message.as_uuid())
    }
}

/// What ⌘P, or the menu's Print, prints: the open conversation as one flow. With nothing
/// open there is nothing to print, and nothing is said.
pub fn job_for(open: Option<ThreadId>) -> Option<Job> {
    open.map(|thread| Job {
        thread,
        pages: Pages::Flow,
        only: None,
    })
}

/// The printable document for `job`, dates in `zone`.
///
/// The document `mailo print` writes. The window's printout is
/// [`paper::printed`], the same document with its faces named for paper.
#[cfg(any(test, feature = "testing"))]
pub async fn build(
    client: &Client,
    job: Job,
    zone: &TimeZone,
    now: Timestamp,
    clock: mail_logic::when::HourCycle,
) -> Result<Printed, String> {
    client
        .print()
        .document(job.id(), zone, now, job.pages, clock)
        .await
        .map_err(mail_ui_kit::remedy::told)
}

/// The file Save for printing writes ends in this.
pub const SAVED_AS: &str = "pdf";

/// Build `job` and write it into `dir` beside anything already there, and answer where it went,
/// or the sentence that says why it did not. A PDF, with the remote images `sources`
/// consents to.
pub async fn save_into(
    client: &Client,
    job: Job,
    sources: &Sources,
    dir: &Path,
    zone: &TimeZone,
    now: Timestamp,
    clock: mail_logic::when::HourCycle,
) -> Result<std::path::PathBuf, String> {
    let written = match saved_bytes(client, job, sources, zone, now, clock).await {
        Ok((subject, bytes)) => {
            let dir = dir.to_path_buf();
            tokio::task::spawn_blocking(move || {
                mail_core::client::html_document::write_file_into(&dir, &subject, SAVED_AS, &bytes)
                    .map_err(String::from)
            })
            .await
            .map_err(|error| error.to_string())
            .and_then(|written| written)
        }
        Err(why) => Err(why),
    };
    written.map_err(|why| {
        log::warn!("save for printing: {why}");
        format!("Couldn’t save for printing: {why}")
    })
}

#[cfg(any(test, feature = "testing"))]
thread_local! {
    static STARTED: std::cell::RefCell<Vec<Job>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Every print started on this thread, in order. A test's own window has no desktop to open a
/// print window on, so this is where it looks.
#[cfg(any(test, feature = "testing"))]
pub fn started() -> Vec<Job> {
    STARTED.with(|started| started.borrow().clone())
}

/// Print `job`: build it off this thread, then hand it to the print dialog.
///
/// Call from an event handler. The work is a task of the window's rather than of the component
/// that asked, so leaving the conversation does not strand a print half made.
pub fn print(job: Job) {
    #[cfg(any(test, feature = "testing"))]
    STARTED.with(|started| started.borrow_mut().push(job));
    print_on_paper(job);
}

/// Save `job` for printing where the window saves files (the downloads directory), off this
/// thread, and say where.
pub fn save(job: Job) {
    let said = motion();
    let client = mail_ui_kit::live::client();
    let dir = mail_ui_kit::files::save_dir();
    let sources = Sources::window();
    let saving = mail_ui_kit::downloads::Saving::quick();
    let hours = mail_ui_kit::clock::hours();
    dioxus::core::spawn_forever(async move {
        let done = save_into(
            &client,
            job,
            &sources,
            &dir,
            &jiff::tz::TimeZone::system(),
            Timestamp::now(),
            hours,
        )
        .await;
        let text = match done {
            Ok(path) => {
                // The file is named for the conversation's subject: the list's name for it.
                let subject = path
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let origin = mail_ui_kit::downloads::Origin {
                    thread: job.thread,
                    subject,
                };
                saving.end(Some(&path), Some(origin));
                format!("Saved for printing to {}", path.display())
            }
            Err(said) => said,
        };
        tell_through(said, text);
    });
}

/// Print: the PDF, the dialog, and the seam between them.
pub mod native_print {
    use super::Job;
    use super::paper::{self, Paper};
    use dioxus::prelude::*;
    use jiff::{Timestamp, tz::TimeZone};
    use mail_core::client::html_document::{Printed, Remote};
    use mail_domain::MessageId;
    use mail_ui_kit::motion::{motion, tell_through};
    use mail_ui_kit::original::{Consent, FetchImage, ReaderNet, data_uri};
    use std::collections::BTreeMap;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};
    use ui_blitz::{PrintError, PrintOutcome};

    /// Where a printout's consented remote images come from: the reader's [`Consent`], which
    /// says whose images may be fetched, and the [`ReaderNet`] the Reader view fetches its own
    /// with (no cookies, no `Referer`, its limits). Both are root contexts of the window; a test
    /// builds its own. Without either, a printout fetches nothing.
    #[derive(Clone, Default)]
    pub struct Sources {
        consent: Option<Consent>,
        net: Option<ReaderNet>,
    }

    impl std::fmt::Debug for Sources {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("Sources")
                .field("consent", &self.consent)
                .field("net", &self.net.is_some())
                .finish()
        }
    }

    impl Sources {
        /// `consent`, fetching through `net`.
        #[cfg(any(test, feature = "testing"))]
        pub fn new(consent: Consent, net: ReaderNet) -> Sources {
            Sources {
                consent: Some(consent),
                net: Some(net),
            }
        }

        /// No consent and no fetcher, for a test: nothing is fetched.
        #[cfg(any(test, feature = "testing"))]
        pub fn none() -> Sources {
            Sources::default()
        }

        /// The window's. From an event handler, where the print was asked for.
        pub fn window() -> Sources {
            Sources {
                consent: try_consume_context::<Consent>(),
                net: try_consume_context::<ReaderNet>(),
            }
        }
    }

    /// How long a printout waits, in all, for its consented images. One that has not come by
    /// then is named, as one that failed is. The fetcher gives up on its own after twenty
    /// seconds.
    const WAIT: Duration = Duration::from_secs(25);

    /// `job`'s printout on `paper`, with the remote images of the messages whose images the
    /// reader consented to, when `sources` can fetch them. The fetches block the task for as long
    /// as they take (at most [`WAIT`]).
    ///
    /// Asked of the consent here, and not when the click came: what is
    /// printed is what stands when the print is made. Only the messages the grant covers are
    /// fetched for, only the images their printout draws (`mail_logic::reader::remote_images`), and if
    /// the grant is taken back while they come, none of them is drawn.
    pub async fn made(
        client: &mail_core::client::Client,
        job: Job,
        paper: &Paper,
        sources: &Sources,
        zone: &TimeZone,
        now: Timestamp,
        clock: mail_logic::when::HourCycle,
    ) -> Result<Printed, String> {
        let (Some(consent), Some(net)) = (&sources.consent, &sources.net) else {
            return paper::printed(client, job, paper, None, zone, now, clock).await;
        };
        let Some((ticket, messages)) = consent.thread(job.thread) else {
            return paper::printed(client, job, paper, None, zone, now, clock).await;
        };
        let consented = move |id: MessageId| messages.contains(&id);
        let (consent, net) = (consent.clone(), net.0.clone());
        let fetch = move |urls: &[String]| {
            // Called by the document's builder while it awaits nothing else, so this task is
            // handed over to a blocking one for as long as the images take.
            let fetched = tokio::task::block_in_place(|| fetch_all(net.as_ref(), urls, WAIT));
            if consent.stands(ticket) {
                fetched
            } else {
                BTreeMap::new()
            }
        };
        let pictures = Remote {
            consented: Arc::new(consented),
            fetch: Arc::new(fetch),
        };
        paper::printed(client, job, paper, Some(pictures), zone, now, clock).await
    }

    /// Fetch `urls` through `net`, all at once, and wait at most `wait` for them: those that
    /// came back a raster image to show, as `data:` URIs ([`data_uri`], as the Reader view draws
    /// them). A fetch that never answers (the fetcher drops it) ends the wait for it early.
    fn fetch_all(
        net: &dyn FetchImage,
        urls: &[String],
        wait: Duration,
    ) -> BTreeMap<String, String> {
        let deadline = Instant::now() + wait;
        let (send, answers) = std::sync::mpsc::channel();
        for url in urls {
            let send = send.clone();
            let asked = url.clone();
            net.get(
                url.clone(),
                Box::new(move |got| {
                    #[expect(
                        clippy::let_underscore_must_use,
                        reason = "the fake server's client may have hung up first"
                    )]
                    let _ = send.send((asked, got));
                }),
            );
        }
        drop(send);
        let mut fetched = BTreeMap::new();
        for _ in urls {
            let left = deadline.saturating_duration_since(Instant::now());
            let Ok((url, got)) = answers.recv_timeout(left) else {
                break;
            };
            if let Some(uri) = data_uri(&got) {
                fetched.insert(url, uri);
            }
        }
        fetched
    }

    /// The call that puts a PDF in front of the person: `(pdf, title)`.
    type Dialog = dyn Fn(&[u8], &str) -> Result<PrintOutcome, PrintError> + Send + Sync;

    /// How a printout reaches paper: the system's print dialog (`ui_blitz::print_dialog`), or,
    /// in a test, whatever the test puts in its place. A root context: the window without one
    /// uses the system's.
    ///
    /// It also holds whether a print is under way, so a second Print while the first one's
    /// dialog is up says so and starts nothing.
    #[derive(Clone)]
    pub struct Printer {
        dialog: Arc<Dialog>,
        busy: Arc<AtomicBool>,
    }

    impl std::fmt::Debug for Printer {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("Printer")
                .field("busy", &self.busy.load(Ordering::Relaxed))
                .finish_non_exhaustive()
        }
    }

    impl Printer {
        /// A printer whose dialog is `dialog`, called with the PDF and its title off the UI
        /// thread, and answering as `ui_blitz::print_dialog` would. For tests: no real dialog.
        pub fn with_dialog(
            dialog: impl Fn(&[u8], &str) -> Result<PrintOutcome, PrintError> + Send + Sync + 'static,
        ) -> Printer {
            Printer {
                dialog: Arc::new(dialog),
                busy: Arc::new(AtomicBool::new(false)),
            }
        }

        /// The system's print dialog, one print at a time across the process. In this crate's
        /// tests and the window's (`testing`), a dialog that refuses: a window drawn by a test
        /// never opens a real one.
        fn system() -> Printer {
            static BUSY: std::sync::LazyLock<Arc<AtomicBool>> =
                std::sync::LazyLock::new(|| Arc::new(AtomicBool::new(false)));
            if cfg!(any(test, feature = "testing")) {
                return Printer::with_dialog(|_, _| {
                    Err(PrintError::NoViewer(
                        "there is no print dialog in tests".to_owned(),
                    ))
                });
            }
            Printer {
                dialog: Arc::new(ui_blitz::print_dialog),
                busy: Arc::clone(&BUSY),
            }
        }

        /// Claim this printer for one print, or `None` while another holds it.
        pub fn claim(&self) -> Option<Claim> {
            (!self.busy.swap(true, Ordering::AcqRel)).then(|| Claim(Arc::clone(&self.busy)))
        }
    }

    /// A print under way. Dropping it, however the print ended (a panic included), frees the
    /// printer.
    pub struct Claim(Arc<AtomicBool>);

    impl std::fmt::Debug for Claim {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("Claim").finish_non_exhaustive()
        }
    }

    impl Drop for Claim {
        fn drop(&mut self) {
            self.0.store(false, Ordering::Release);
        }
    }

    /// What a second Print says while the first is under way.
    pub const BUSY: &str = "Finish the open print dialog first.";

    /// [`crate::reader::print`]: the PDF built and handed to the dialog on a blocking thread
    /// (the layout is slow next to a click, and the dialog blocks until it is answered), and
    /// what became of it said in a toast.
    pub fn print_on_paper(job: Job) {
        let said = motion();
        let printer = try_consume_context::<Printer>().unwrap_or_else(Printer::system);
        let Some(claim) = printer.claim() else {
            tell_through(said, BUSY.to_owned());
            return;
        };
        let client = mail_ui_kit::live::client();
        let paper = Paper::from_env();
        let sources = Sources::window();
        let hours = mail_ui_kit::clock::hours();
        dioxus::core::spawn_forever(async move {
            let _claim = claim;
            let words = print_through(
                &client,
                job,
                &paper,
                &printer,
                &sources,
                Dated {
                    zone: &jiff::tz::TimeZone::system(),
                    now: Timestamp::now(),
                    clock: hours,
                },
            )
            .await;
            tell_through(said, words);
        });
    }

    /// When and where a printout is dated: the zone its times are shown in, the moment it is made,
    /// and the clock they are read on.
    pub struct Dated<'a> {
        pub zone: &'a TimeZone,
        pub now: Timestamp,
        pub clock: mail_logic::when::HourCycle,
    }

    impl std::fmt::Debug for Dated<'_> {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("Dated").finish_non_exhaustive()
        }
    }

    /// Build `job` with the remote images `sources` consents to, make it a PDF on `paper`, hand
    /// it to `printer`'s dialog, and say what became of it. The layout and the dialog run on a
    /// blocking thread.
    pub async fn print_through(
        client: &mail_core::client::Client,
        job: Job,
        paper: &Paper,
        printer: &Printer,
        sources: &Sources,
        dated: Dated<'_>,
    ) -> String {
        let Dated { zone, now, clock } = dated;
        let printed = made(client, job, paper, sources, zone, now, clock).await;
        let (paper, printer) = (*paper, printer.clone());
        let done = tokio::task::spawn_blocking(move || {
            let printed = printed?;
            let pdf = paper::pdf(&printed, &paper)?;
            let title = mail_domain::subject_or_none(&printed.subject).into_owned();
            Ok::<_, String>(said((printer.dialog)(&pdf, &title)))
        })
        .await
        .unwrap_or_else(|error| Err(format!("it stopped early: {error}")));
        match done {
            Ok(words) => words,
            Err(why) => {
                log::warn!("print: {why}");
                format!("Couldn\u{2019}t print: {why}")
            }
        }
    }

    /// What the toast says of how a print ended.
    pub fn said(outcome: Result<PrintOutcome, PrintError>) -> String {
        match outcome {
            Ok(PrintOutcome::Printed) => "Sent to the printer.".to_owned(),
            Ok(PrintOutcome::Cancelled) => "Printing cancelled".to_owned(),
            Ok(PrintOutcome::Opened(path)) => {
                format!("Opened in your PDF viewer: {}", path.display())
            }
            Err(why) => {
                log::warn!("print: {why}");
                format!("Couldn\u{2019}t print: {why}")
            }
        }
    }

    /// What Save for printing writes: the PDF Print would make, on the locale's paper.
    pub async fn saved_bytes(
        client: &mail_core::client::Client,
        job: Job,
        sources: &Sources,
        zone: &TimeZone,
        now: Timestamp,
        clock: mail_logic::when::HourCycle,
    ) -> Result<(String, Vec<u8>), String> {
        let paper = Paper::from_env();
        let printed = made(client, job, &paper, sources, zone, now, clock).await?;
        tokio::task::spawn_blocking(move || {
            let pdf = paper::pdf(&printed, &paper)?;
            Ok((printed.subject, pdf))
        })
        .await
        .map_err(|error| error.to_string())?
    }
}
