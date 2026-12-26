//! Changing a draft from the command line, and the ways to start one from a message already here:
//! `mailo edit`, `mailo again`, `mailo redirect`, and `mailo drafts <id>`, which prints one whole.

use super::groups::everyone;
use super::{Recipients, remedy};
use clap::ValueEnum;
use jiff::Timestamp;
use mail_core::error::CoreError;
use mail_core::signature::every;
use mail_core::{Store, StoreError};
use mail_domain::{
    Address, DeliveryReport, Draft, DraftId, Identity, MessageId, Priority, ReceiptRequest,
    SendState, Signature,
};

/// How urgent a message says it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Urgency {
    High,
    Normal,
    Low,
}

impl From<Urgency> for Priority {
    fn from(urgency: Urgency) -> Self {
        match urgency {
            Urgency::High => Priority::High,
            Urgency::Normal => Priority::Normal,
            Urgency::Low => Priority::Low,
        }
    }
}

/// `mailo edit`: what is given takes the place of what the draft has; the rest stays.
#[derive(Debug, Clone, PartialEq, Eq, clap::Args)]
#[command(group(clap::ArgGroup::new("change").required(true).multiple(true).args([
    "to", "cc", "bcc", "no_cc", "no_bcc", "subject", "from", "read_text", "priority", "receipt",
    "delivery",
])))]
pub struct Edit {
    /// The draft's id, as `drafts` prints it
    pub draft: DraftId,
    /// Who it goes to: a@b[,c@d], or a contact group's name
    #[arg(long, value_name = "ADDRESSES")]
    pub to: Vec<Recipients>,
    /// Who gets a copy
    #[arg(long, value_name = "ADDRESSES")]
    pub cc: Vec<Recipients>,
    /// Nobody gets a copy
    #[arg(long, conflicts_with = "cc")]
    pub no_cc: bool,
    /// Who gets a copy the others are not told of
    #[arg(long, value_name = "ADDRESSES")]
    pub bcc: Vec<Recipients>,
    /// Nobody gets a hidden copy
    #[arg(long, conflicts_with = "bcc")]
    pub no_bcc: bool,
    #[arg(long)]
    pub subject: Option<String>,
    /// The address to send it from: an account's, or one of its aliases
    #[arg(long, value_name = "ADDRESS")]
    pub from: Option<String>,
    /// Read the whole text anew from stdin, signature and quoted message included
    #[arg(long = "text")]
    pub read_text: bool,
    /// How urgent it says it is
    #[arg(long, value_enum, value_name = "HOW")]
    pub priority: Option<Urgency>,
    /// Whether it asks the recipients to confirm they displayed it
    #[arg(long = "request-receipt", value_enum, value_name = "ON-OR-OFF")]
    pub receipt: Option<super::Switch>,
    /// Whether it asks the servers to report its delivery
    #[arg(long = "delivery-report", value_enum, value_name = "ON-OR-OFF")]
    pub delivery: Option<super::Switch>,
    /// What stdin held, read by [`super::exec::prepare`] for `--text`.
    #[arg(skip)]
    pub text: String,
}

/// Who the edit's To, Cc and Bcc name.
struct Named {
    to: Vec<Address>,
    cc: Vec<Address>,
    bcc: Vec<Address>,
}

impl Edit {
    /// `draft` as this makes it. The address it leaves from is the store's to change.
    fn over(&self, draft: Draft, named: Named, now: Timestamp) -> Draft {
        let list = |given: Vec<Address>, none: bool, had: Vec<Address>| match (given, none) {
            (_, true) => Vec::new(),
            (given, false) if given.is_empty() => had,
            (given, false) => given,
        };
        // Text typed here is all the message says: the composer's HTML of what it said before
        // goes with it. Kept as `format=flowed`, as every draft's text is.
        let (text, html) = if self.read_text {
            (mail_logic::editor::plain_to_flowed(&self.text), None)
        } else {
            (draft.text, draft.html)
        };
        Draft {
            to: list(named.to, false, draft.to),
            cc: list(named.cc, self.no_cc, draft.cc),
            bcc: list(named.bcc, self.no_bcc, draft.bcc),
            subject: self.subject.clone().unwrap_or(draft.subject),
            text,
            html,
            priority: self.priority.map_or(draft.priority, Priority::from),
            receipt: self.receipt.map_or(draft.receipt, |on| match on {
                super::Switch::On => ReceiptRequest::Requested,
                super::Switch::Off => ReceiptRequest::Unrequested,
            }),
            delivery: self.delivery.map_or(draft.delivery, |on| match on {
                super::Switch::On => DeliveryReport::Requested,
                super::Switch::Off => DeliveryReport::Unrequested,
            }),
            updated: now,
            ..draft
        }
    }
}

/// Change a draft that is not on its way, and print it as it is now.
pub(super) async fn edit(store: &Store, edit: &Edit, now: Timestamp) -> Result<String, String> {
    if edit.read_text && edit.text.trim().is_empty() {
        return Err("there is no text on stdin; the draft is as it was".to_owned());
    }
    let from = match &edit.from {
        Some(address) => Some(sends_as(store, address).await?),
        None => None,
    };
    let named = Named {
        to: everyone(store, &edit.to).await?,
        cc: everyone(store, &edit.cc).await?,
        bcc: everyone(store, &edit.bcc).await?,
    };
    rewrite(store, edit, named, from, now)
        .await
        .map_err(remedy::error)
}

/// Everyone who sends as `address`.
async fn sends_as(store: &Store, address: &str) -> Result<Vec<Identity>, String> {
    let mut read = store.read().await.map_err(remedy::error)?;
    let found: Vec<Identity> = every(&mut read)
        .await
        .map_err(remedy::error)?
        .into_iter()
        .map(|(identity, _)| identity)
        .filter(|identity| identity.from.email.as_str().eq_ignore_ascii_case(address))
        .collect();
    if found.is_empty() {
        return Err(format!(
            "no account sends as {address:?}; `mailo account list` shows them"
        ));
    }
    Ok(found)
}

/// Write the change. `from` is who can send as the address asked for: more than one when two
/// accounts have the same alias, and then the draft's own account keeps it.
async fn rewrite(
    store: &Store,
    edit: &Edit,
    named: Named,
    from: Option<Vec<Identity>>,
    now: Timestamp,
) -> Result<String, CoreError> {
    let mut write = store.write().await?;
    let had = stored(mail_core::read::draft(&mut write, edit.draft).await?)?;
    let from = from.and_then(|found| {
        found
            .iter()
            .find(|identity| identity.account == had.account)
            .or(found.first())
            .map(|identity| identity.id)
    });
    let changed = edit.over(had, named, now);
    mail_core::compose::save(&mut write, &changed).await?;
    let changed = match from {
        Some(identity) => {
            mail_core::compose::move_draft_to_identity(&mut write, changed.id, identity, now)
                .await?
        }
        None => changed,
    };
    // Its copy in the server's Drafts, where one is kept, follows it.
    mail_core::compose::keep_on_server(&mut write, changed.id, now).await?;
    let said = whole(&changed, &every(&mut write).await?);
    write.commit().await?;
    Ok(said)
}

/// `mailo drafts <id>`.
pub(super) async fn show(store: &Store, draft: DraftId) -> Result<String, CoreError> {
    let mut read = store.read().await?;
    let draft = stored(mail_core::read::draft(&mut read, draft).await?)?;
    Ok(whole(&draft, &every(&mut read).await?))
}

/// `mailo again`: a new draft that says what `message` said, to whom it said it.
pub(super) async fn again(
    store: &Store,
    message: MessageId,
    now: Timestamp,
) -> Result<String, CoreError> {
    let mut write = store.write().await?;
    let draft = mail_core::compose::draft_again(&mut write, message, now).await?;
    mail_core::compose::keep_on_server(&mut write, draft.id, now).await?;
    let said = whole(&draft, &every(&mut write).await?);
    write.commit().await?;
    Ok(said)
}

/// `mailo redirect`: pass `message` on to `to` as it came.
pub(super) async fn redirect(
    store: &Store,
    message: MessageId,
    to: &[Recipients],
    now: Timestamp,
) -> Result<String, String> {
    let to = everyone(store, to).await?;
    let mut write = store.write().await.map_err(remedy::error)?;
    // No time to take it back in: it leaves on the next sync, which is asked for by hand.
    mail_core::compose::redirect(&mut write, message, &to, jiff::SignedDuration::ZERO, now)
        .await
        .map_err(remedy::error)?;
    write.commit().await.map_err(remedy::error)?;
    Ok(format!(
        "redirected to {}\n\ndeliver it with: mailo sync\n",
        Address::join(&to)
    ))
}

fn stored(draft: Option<Draft>) -> Result<Draft, StoreError> {
    draft.ok_or(StoreError::NotFound { what: "draft" })
}

/// A draft, headers and text; `senders` is everyone a message can be from.
fn whole(draft: &Draft, senders: &[(Identity, Vec<Signature>)]) -> String {
    let mut out = format!("draft {}\n", draft.id);
    if let Some((from, _)) = senders.iter().find(|(from, _)| from.id == draft.identity) {
        putln!(out, "  from    {}", from.from);
    }
    for (header, addresses) in [("to", &draft.to), ("cc", &draft.cc), ("bcc", &draft.bcc)] {
        if !addresses.is_empty() {
            putln!(out, "  {header:<8}{}", Address::join(addresses));
        }
    }
    putln!(
        out,
        "  subject {}",
        mail_domain::subject_or_none(&draft.subject)
    );
    if draft.state != SendState::Editing {
        putln!(out, "  {}", draft.state.word());
    }
    match draft.priority {
        Priority::High => out.push_str("  high priority\n"),
        Priority::Low => out.push_str("  low priority\n"),
        Priority::Normal => {}
    }
    if draft.receipt == ReceiptRequest::Requested {
        out.push_str("  asks for a read receipt\n");
    }
    if draft.delivery == DeliveryReport::Requested {
        out.push_str("  asks for a delivery report\n");
    }
    for attachment in &draft.attachments {
        putln!(out, "  attached {}", attachment.name);
    }
    putln!(out, "\n{}", draft.text.trim_end());
    out
}
