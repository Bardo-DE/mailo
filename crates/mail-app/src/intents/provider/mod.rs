//! Mailo as an intent provider: what the router asks of it, answered over the store.
//!
//! [`Provider`] is the typed side of `org.bardo.IntentProvider1` and knows nothing of the bus:
//! `serve` decodes the router's JSON, calls it and encodes what it returns, so everything here
//! runs in a test against a store and nothing else.

mod act;
mod contacts;
mod drafts;
mod find;
mod threads;
mod token;

use super::wire::{
    AppRefusal, Context, EntityId, EntityRef, Hit, Invocation, Label, Labelled, Outcome, Output,
    Preview, Privacy, SuggestAsk, UndoFault, Undoable, Visible,
};
use act::Act;
use mail_core::Store;
use mail_domain::app::DESKTOP_ID;
use mail_logic::undo::UndoStack;
use mail_ui_model::ask::Ask;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use token::Token;

/// Mailo's side of the router's calls.
pub struct Provider {
    store: Arc<Store>,
    /// For a message that is signed or encrypted when it is sent: the keys' passphrases and
    /// the credentials the keyring holds.
    secrets: mail_core::Vault,
    /// What conversation actions did, newest last: the undo tokens name entries of it. In
    /// memory, so a token outlives neither this process nor the window's own Cmd+Z stack, which
    /// is another process's.
    stack: Mutex<UndoStack>,
    /// Shows a conversation, or a new message to a person, in mailo's window:
    /// [`Opener::window`], or a test's stand-in.
    opener: Opener,
    /// How the person keeps the hours of the day, for the times the answers write.
    hours: mail_logic::when::HourCycle,
    /// What time it is, for the drafts it makes and the searches it dates.
    clock: mail_core::Clock,
}

/// What the open actions do with what they show (a conversation for `mail.thread.open`, a new
/// message to a person for `mail.contact.open`) and the activation token that came with the call:
/// show it in a window, or say why it could not.
#[derive(Clone)]
pub struct Opener(Arc<Open>);

/// Showing an ask, with the activation token the call carried.
type Open = dyn Fn(&dyn Ask, Option<&str>) -> Showing + Send + Sync;

/// An ask on its way to a window.
type Showing = Pin<Box<dyn Future<Output = Result<(), String>> + Send>>;

impl std::fmt::Debug for Opener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Opener(..)")
    }
}

impl Opener {
    /// An opener that does `open`: it reads the ask at once, and answers with the work of showing
    /// it.
    pub fn new<F>(open: impl Fn(&dyn Ask, Option<&str>) -> F + Send + Sync + 'static) -> Opener
    where
        F: Future<Output = Result<(), String>> + Send + 'static,
    {
        Opener(Arc::new(
            move |ask: &dyn Ask, token: Option<&str>| -> Showing { Box::pin(open(ask, token)) },
        ))
    }

    /// The window's: hand the conversation or the link to the window that is running, as
    /// `mailo open` and `mailo mailto:…` do, with the token so it may take the keyboard, or start
    /// one on it when none is.
    pub fn window() -> Opener {
        Opener::new(|ask, token| {
            let (uri, args) = (ask.uri(), ask.args());
            let token = token.map(str::to_owned);
            async move {
                let profile = mail_os::process::profile();
                if mail_os::handoff::deliver(profile.id(), &uri, token.as_deref()).await {
                    return Ok(());
                }
                let me = std::env::current_exe().map_err(|why| why.to_string())?;
                let mut started = std::process::Command::new(me);
                if let Some(token) = token {
                    started.env("XDG_ACTIVATION_TOKEN", token);
                }
                let mut child = started
                    .args(args)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .map_err(|why| format!("could not start a window: {why}"))?;
                // Waited for off this thread, so the window is not left a zombie when it closes.
                std::thread::spawn(move || child.wait());
                Ok(())
            }
        })
    }
}

impl std::fmt::Debug for Provider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Provider(..)")
    }
}

/// An outcome that says what it did, perhaps with the token that takes it back.
fn outcome(said: Option<String>, undo: Option<Token>, value: Option<Labelled<Output>>) -> Outcome {
    Outcome {
        value,
        said,
        show: Preview::None,
        undo: undo.map_or(Undoable::No, |token| Undoable::Yes(token.to_string())),
        follow: super::wire::Follow::Nothing,
    }
}

/// A store or core failure, as the words the router is answered with.
fn failed(why: impl std::fmt::Display) -> AppRefusal {
    AppRefusal::Failed(why.to_string())
}

impl Provider {
    /// A provider over `store`, sending with `secrets`, opening conversations with `opener`.
    pub fn new(store: Arc<Store>, secrets: mail_core::Vault, opener: Opener) -> Provider {
        Provider {
            store,
            secrets,
            stack: Mutex::new(UndoStack::default()),
            opener,
            hours: mail_logic::when::HourCycle::default(),
            clock: mail_core::Clock::system(),
        }
    }

    /// The same, telling the time by `clock`: the wall's until it is told.
    #[must_use]
    pub fn with_clock(self, clock: mail_core::Clock) -> Provider {
        Provider { clock, ..self }
    }

    /// The same, writing the hours of the day by `hours`: twenty-four until it is told.
    pub fn with_hours(self, hours: mail_logic::when::HourCycle) -> Provider {
        Provider { hours, ..self }
    }

    /// The actions mailo answers, by the names the manifest gives them.
    pub fn actions() -> Vec<&'static str> {
        act::ALL.iter().map(|(name, _)| *name).collect()
    }

    /// `Perform`: do what the invocation names.
    pub async fn perform(&self, invocation: &Invocation) -> Result<Outcome, AppRefusal> {
        match Act::named(&invocation.action).ok_or(AppRefusal::Unsupported)? {
            Act::Search => self.search_action(invocation).await,
            Act::Read => self.read(invocation).await,
            Act::Open => self.open(invocation).await,
            Act::Contacts => self.contacts(invocation).await,
            Act::OpenContact => self.open_contact(invocation).await,
            Act::Thread(kind) => self.on_threads(kind, invocation).await,
            Act::CreateDraft => self.create_draft(invocation).await,
            Act::Send => self.send(invocation).await,
            Act::Forward => self.forward(invocation).await,
        }
    }

    /// `DryRun`: what the action would do, for the person to read first. Only what sends mail has
    /// anything to show.
    pub async fn dry_run(&self, invocation: &Invocation) -> Result<Preview, AppRefusal> {
        match Act::named(&invocation.action).ok_or(AppRefusal::Unsupported)? {
            Act::Send => self.preview_send(invocation),
            Act::Forward => self.preview_forward(invocation).await,
            _ => Ok(Preview::None),
        }
    }

    /// `Undo`: take back what a token names. A token that is not mailo's, or was used, or came
    /// from a mailo that has stopped, is `Gone`.
    pub async fn undo(&self, token: &str) -> Result<(), UndoFault> {
        match Token::parse(token).ok_or(UndoFault::Gone)? {
            Token::Stack(handle) => self.take_back_stack(handle).await,
            Token::Discard(draft) => self.discard(draft).await,
            Token::Unsend(drafts) => self.unsend(&drafts).await,
        }
    }

    /// `Search`: conversations a text finds.
    pub async fn search(&self, text: &str) -> Vec<Hit> {
        self.search_hits(text).await
    }

    /// `Preview`: a conversation, at a glance.
    pub async fn preview(&self, entity: &EntityId) -> Preview {
        self.preview_of(entity).await
    }

    /// `Suggest`: options for a parameter. Mailo has none to offer: a label or an address is
    /// typed.
    pub fn suggest(&self, _ask: &SuggestAsk) -> Vec<EntityRef> {
        Vec::new()
    }

    /// `Context`: what the person is looking at. A process with no window is looking at nothing,
    /// and says so as a private window, which the router reports as the app alone.
    pub fn context(&self) -> Context {
        Context {
            app: DESKTOP_ID.to_owned(),
            window: Labelled {
                value: String::new(),
                label: Label::own(DESKTOP_ID),
            },
            here: super::wire::Here::Nowhere,
            selection: super::wire::Selection::Nothing,
            visible: Visible {
                kind: None,
                items: Vec::new(),
                total: 0,
            },
            text_target: super::wire::TextTarget::None,
            privacy: Privacy::Private,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
