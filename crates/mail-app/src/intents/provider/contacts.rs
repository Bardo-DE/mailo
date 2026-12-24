//! The person's address book: finding someone in it, and who an entity of it names.
//!
//! A contact is keyed by its address, as the store keys it. What the book holds is the person's
//! own (names they gave, addresses they wrote to), so it is labelled trusted, unlike the mail it
//! was learned from.

use super::{Provider, failed, outcome};
use crate::intents::wire::{
    AppRefusal, EntityId, Invocation, Label, Labelled, Outcome, Output, Target,
};
use mail_domain::Address;
use mail_domain::app::DESKTOP_ID;
use mail_ui_model::ask;

/// The most a contact search answers with.
const LIMIT: usize = 25;

fn contact_id(address: &str) -> EntityId {
    EntityId {
        app: DESKTOP_ID.to_owned(),
        kind: "mail.contact".to_owned(),
        key: address.to_owned(),
    }
}

impl Provider {
    /// `mail.contact.search`: the people whose name or address the query matches, best first.
    pub(super) async fn contacts(&self, invocation: &Invocation) -> Result<Outcome, AppRefusal> {
        let query = invocation.text("query").ok_or(AppRefusal::NeedsParam {
            param: "query".to_owned(),
            options: Vec::new(),
        })?;
        let mut read = self.store.read().await.map_err(failed)?;
        let found = mail_core::contacts::find(&mut read, query, LIMIT)
            .await
            .map_err(failed)?;
        let said = match found.len() {
            0 => "Nobody found".to_owned(),
            1 => "Found 1 contact".to_owned(),
            n => format!("Found {n} contacts"),
        };
        let ids = Labelled {
            value: Output::Entities(found.iter().map(|c| contact_id(&c.address)).collect()),
            label: Label::contacts(&invocation.space),
        };
        Ok(outcome(Some(said), None, Some(ids)))
    }

    /// `mail.contact.open`: a new message to the person, in mailo's window. The launcher's Enter
    /// on a person; it answers nothing, the composer is the answer.
    pub(super) async fn open_contact(
        &self,
        invocation: &Invocation,
    ) -> Result<Outcome, AppRefusal> {
        let Target::Entities(named) = &invocation.target else {
            return Err(AppRefusal::Unsupported);
        };
        let [id] = named.as_slice() else {
            return Err(AppRefusal::Unsupported);
        };
        let address = self.contact_address(id).await?;
        let showing = (self.opener.0)(
            &ask::Mailto::to(&address.email),
            invocation.activation.as_deref(),
        );
        showing.await.map_err(AppRefusal::Failed)?;
        Ok(outcome(None, None, None))
    }

    /// The address a `mail.contact` entity names, or why not.
    pub(super) async fn contact_address(&self, id: &EntityId) -> Result<Address, AppRefusal> {
        if id.app != DESKTOP_ID || id.kind != "mail.contact" {
            return Err(AppRefusal::NotFound(id.clone()));
        }
        let mut read = self.store.read().await.map_err(failed)?;
        let contact = mail_core::contacts::get(&mut read, &id.key)
            .await
            .map_err(failed)?
            .ok_or_else(|| AppRefusal::NotFound(id.clone()))?;
        Ok(Address {
            name: contact.name,
            email: contact
                .address
                .parse()
                .map_err(|_| AppRefusal::NotFound(id.clone()))?,
        })
    }
}
