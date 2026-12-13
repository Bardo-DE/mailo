//! What the client calls in `crate::print`, over its store (file `print`).

use crate::client::CallError;
use crate::client::Client;
use crate::client::html_document::Remote;
use jiff::Timestamp;
use mail_logic::html_document::*;
use mail_logic::reader::print::{Labels, Options, Pages};
use mail_logic::when::HourCycle;

/// What the client calls in `crate::html_document`.
#[derive(Clone, Copy, Debug)]
pub struct Print<'a>(pub(super) &'a Client);

impl Client {
    /// `crate::html_document`, over this client's store.
    pub fn print(&self) -> Print<'_> {
        Print(self)
    }
}

impl Print<'_> {
    /// `crate::html_document::document`.
    pub async fn document(
        &self,
        id: uuid::Uuid,
        zone: &jiff::tz::TimeZone,
        now: Timestamp,
        pages: Pages,
        clock: HourCycle,
    ) -> Result<Printed, CallError> {
        let zone = zone.clone();
        self.0
            .on_runtime(async move |client| {
                crate::html_document::document(client.store(), id, &zone, now, pages, clock)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::html_document::document_with`, its [`Options`] made of `pages`, `clock`, `labels`,
    /// `style` and `missing_note`, and its pictures `remote`.
    pub async fn document_with(
        &self,
        id: uuid::Uuid,
        zone: &jiff::tz::TimeZone,
        now: Timestamp,
        (pages, clock): (Pages, HourCycle),
        words: (Labels<'static>, &str, Option<&'static str>),
        remote: Option<Remote>,
    ) -> Result<Printed, CallError> {
        let (labels, style, missing_note) = words;
        let (zone, style) = (zone.clone(), style.to_owned());
        self.0
            .on_runtime(async move |client| {
                let options = Options {
                    pages,
                    labels,
                    style: &style,
                    missing_note,
                    clock,
                };
                let pictures = remote.as_ref().map(|remote| Pictures {
                    consented: &*remote.consented,
                    fetch: &*remote.fetch,
                });
                crate::html_document::document_with(
                    client.store(),
                    id,
                    &zone,
                    now,
                    &options,
                    pictures.as_ref(),
                )
                .await
                .map_err(crate::client::CallError::from)
            })
            .await
    }
}
