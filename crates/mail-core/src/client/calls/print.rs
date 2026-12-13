//! What the client calls in `crate::print`, over its store (file `print`).

use crate::client::CallError;
use crate::client::Client;
use jiff::Timestamp;
use mail_logic::html_document::*;
use mail_logic::reader::print::{Options, Pages};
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

    /// `crate::html_document::document_with`.
    // Runs in the caller's task: `Options` and `Pictures` borrow from the caller.
    pub async fn document_with(
        &self,
        id: uuid::Uuid,
        zone: &jiff::tz::TimeZone,
        now: Timestamp,
        options: &Options<'_>,
        pictures: Option<&Pictures<'_>>,
    ) -> Result<Printed, CallError> {
        crate::html_document::document_with(self.0.store(), id, zone, now, options, pictures)
            .await
            .map_err(crate::client::CallError::from)
    }
}
