//! Hosting the accounts service's account service in this process, with the add-account window as the host
//! that draws its sheet.
//!
//! `account_sheet::host::Sheets` is the seam between the service (which runs the sheet's machine and
//! the provider's sign-in) and whoever draws: here a pair of channels. The service end, a
//! [`WindowSheets`], is handed the views and reads the person's inputs; the window's end
//! ([`Ends::window`]) is what the window draws from and answers into. Nothing crosses them but
//! the accounts service's values: a typed password travels as `SheetInput::Submit` and is gone from the window
//! the moment it is sent.

use std::sync::{Arc, Mutex};

use account_client_inproc::{HostConfig, hosted};
use account_core::consent::{ConsentAnswer, ConsentAsk};
use account_core::{AppId, ProviderHint};
use account_provider::Provider;
use account_secrets::{Secrets, SecretsError};
use account_sheet::host::{SheetError, SheetLink, SheetOpen, Sheets};
use account_sheet::{SheetInput, SheetView};
use account_wire::ParentWindow;
use tokio::sync::{mpsc, watch};

use super::provider::{Added, Seams, offered};

/// What the window is to draw.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Shown {
    /// The service has not opened the sheet yet.
    #[default]
    Nothing,
    /// This. Told again with the same view, it is a view shown again (the browser's page, on
    /// "Open Again").
    View(Box<SheetView>),
    /// The sheet is closed: the service has finished.
    Closed,
}

/// The window's end: the views to draw and where its answers go.
#[derive(Debug, Clone)]
pub struct WindowEnd {
    pub views: watch::Receiver<Shown>,
    pub inputs: mpsc::UnboundedSender<SheetInput>,
}

/// The service's end, as `account_sheet::host::Sheets`.
#[derive(Debug)]
pub struct WindowSheets {
    views: Arc<watch::Sender<Shown>>,
    inputs: Mutex<Option<mpsc::UnboundedReceiver<SheetInput>>>,
}

/// The two ends of one conversation.
pub fn ends() -> (WindowEnd, WindowSheets) {
    let (views, seen) = watch::channel(Shown::Nothing);
    let (answers, inputs) = mpsc::unbounded_channel();
    (
        WindowEnd {
            views: seen,
            inputs: answers,
        },
        WindowSheets {
            views: Arc::new(views),
            inputs: Mutex::new(Some(inputs)),
        },
    )
}

/// An open conversation: what is shown, and what the person did.
#[derive(Debug)]
pub struct WindowLink {
    views: Arc<watch::Sender<Shown>>,
    inputs: mpsc::UnboundedReceiver<SheetInput>,
}

impl SheetLink for WindowLink {
    async fn update(&mut self, view: SheetView) -> Result<(), SheetError> {
        self.views
            .send(Shown::View(Box::new(view)))
            .map_err(|_| SheetError::Closed)
    }

    async fn input(&mut self) -> Result<SheetInput, SheetError> {
        self.inputs.recv().await.ok_or(SheetError::Closed)
    }
}

// Dropping the link ends the sheet: the window closes with it.
impl Drop for WindowLink {
    fn drop(&mut self) {
        self.views.send_replace(Shown::Closed);
    }
}

impl Sheets for WindowSheets {
    type Link = WindowLink;

    async fn consent(&self, _ask: ConsentAsk, _window: &ParentWindow) -> ConsentAnswer {
        // mailo asks for no one's consent: it is the only caller of its own service.
        ConsentAnswer::Dismissed
    }

    async fn conversation(&self, open: SheetOpen) -> Result<WindowLink, SheetError> {
        let inputs = self
            .inputs
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
            .ok_or(SheetError::Unavailable)?;
        self.views.send_replace(Shown::View(Box::new(open.view)));
        Ok(WindowLink {
            views: Arc::clone(&self.views),
            inputs,
        })
    }
}

/// The account service has no secrets of its own to keep: the provider files nothing with it
/// (mailo keeps its accounts' secrets itself, in the client's keyring).
#[derive(Debug, Clone, Copy)]
pub struct NoSecrets;

impl Secrets for NoSecrets {
    async fn put(
        &self,
        _key: &account_core::SecretKey,
        _value: &account_core::Credential,
    ) -> Result<(), SecretsError> {
        Err(SecretsError::Unavailable)
    }

    async fn get(
        &self,
        _key: &account_core::SecretKey,
    ) -> Result<account_core::Credential, SecretsError> {
        Err(SecretsError::Missing)
    }

    async fn delete(&self, _key: &account_core::SecretKey) -> Result<(), SecretsError> {
        Ok(())
    }

    async fn delete_account(&self, _account: &account_core::AccountId) -> Result<(), SecretsError> {
        Ok(())
    }
}

/// Who asks the service: this app, hosting it itself.
fn caller() -> AppId {
    AppId {
        name: account_core::AppName::parse(mail_domain::app::DESKTOP_ID)
            .unwrap_or_else(|_| unreachable!("a reverse-DNS name")),
        isolation: account_core::Isolation::InProcess,
    }
}

/// How an add ended, as the window needs to know it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// An account was added.
    Added,
    /// The person closed the sheet, or it ended without one.
    NoAccount,
}

/// Run the add-account conversation to its end: the service over `providers`, the sheet through
/// `sheets`. Resolves when the sheet closes.
pub async fn run<P: Provider + 'static>(providers: Vec<P>, sheets: WindowSheets) -> Ended {
    let service = hosted(HostConfig::new(caller(), providers, NoSecrets, sheets));
    match service
        .accounts()
        .add(ProviderHint::Any, &ParentWindow::Unparented)
        .await
    {
        Ok(_) => Ended::Added,
        Err(_) => Ended::NoAccount,
    }
}

/// [`run`] for mail: the providers mailo offers, over `seams`, with the address of the account the
/// person is signing in again already typed, if one is. `added` is told what was added.
pub async fn run_mail(
    seams: &Seams,
    added: &Added,
    prefill: Option<String>,
    sheets: WindowSheets,
) -> Ended {
    run(offered(seams, added, prefill), sheets).await
}
