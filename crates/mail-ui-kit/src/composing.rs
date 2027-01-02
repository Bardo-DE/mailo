//! The composer's page, as the reader's column sets it: the reader is handed the page already
//! drawn, whether it answers the open conversation (it sits under that thread) or stands in for
//! the reader, and names nothing of the composer.

use dioxus::prelude::*;
use mail_domain::MessageId;
use mail_domain::mime::ParsedPart;
use std::sync::Arc;

/// A message a draft passes on with its HTML, as the composer hands it to be drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Passed {
    /// The HTML that goes under what is written.
    pub html: Arc<str>,
    /// The pictures it names.
    pub pictures: Arc<Vec<ParsedPart>>,
    /// The message passed on, by whose sender its remote images load or wait.
    pub of: Option<MessageId>,
}

/// Draws a [`Passed`] as the reader draws a message. The frame is the reader's, which the
/// composer may not name, so the window hands it over as a root context.
#[derive(Debug, Clone, Copy)]
pub struct DrawsPassed(pub fn(Passed) -> Element);

/// The page being written, drawn by the composer.
#[derive(Debug, Clone)]
pub struct Composing {
    /// Whether it answers the open conversation, so it sits under it; else it stands in for the
    /// reader.
    pub reply: bool,
    /// The page, keyed by its draft.
    pub page: Element,
}
