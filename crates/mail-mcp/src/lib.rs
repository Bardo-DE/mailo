//! A person's mail for their own assistant: the tools of a Model Context Protocol server.
//!
//! An assistant finds mail, reads it, and writes drafts. It never sends: a message is written by
//! whoever sent it, and one that tells the assistant what to do must not be able to make mail go
//! out. The person presses Send, in mailo.
//!
//! What it may touch is the accounts the person allowed ([`Host::allowed`]), asked again at every
//! call, and every tool goes through the one door that says so ([`desk::Desk`]).
//!
//! [`serve`] speaks over whatever pipe it is given; the program hands it stdin and stdout.

mod desk;
mod shown;
mod tools;

#[cfg(test)]
mod tests;

use mail_core::Mail;
use mail_domain::DraftId;
use mail_logic::compose::Writing;
use rmcp::ServiceExt as _;
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncWrite};

/// What the program says for the person, asked at each call: a choice made in Settings counts from
/// the next one.
pub trait Host: Send + Sync + 'static {
    /// Which of `addresses` an assistant may use: none unless the person chose.
    fn allowed(&self, addresses: Vec<String>) -> Vec<String>;

    /// How the person's messages are started: their copies, their signature.
    fn writing(&self) -> Writing;

    /// Open `draft` in mailo's window, for the person to read and send.
    fn open(&self, draft: DraftId) -> impl Future<Output = Result<(), String>> + Send;
}

/// Why the server stopped before its client was done.
#[derive(Debug, thiserror::Error)]
pub enum ServeError {
    #[error("the assistant did not start as one does: {0}")]
    Start(String),
    #[error("the connection ended badly: {0}")]
    Lost(String),
}

/// Serve `mail` over `input` and `output` until the client closes them.
pub async fn serve(
    mail: Mail,
    host: impl Host,
    input: impl AsyncRead + Send + Unpin + 'static,
    output: impl AsyncWrite + Send + Unpin + 'static,
) -> Result<(), ServeError> {
    tools::Tools::new(desk::Desk::new(mail, Arc::new(host)))
        .serve((input, output))
        .await
        .map_err(|why| ServeError::Start(why.to_string()))?
        .waiting()
        .await
        .map(drop)
        .map_err(|why| ServeError::Lost(why.to_string()))
}
