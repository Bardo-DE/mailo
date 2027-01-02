//! Why a draft could not be made, sent or taken back as asked.

use std::path::PathBuf;

/// A draft, a reply or a send was refused.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum DraftError {
    #[error("the draft names identity {id}, which this account no longer has")]
    IdentityGone { id: mail_domain::IdentityId },
    #[error(
        "this account has no identity to send as. It was added before identities were created \
         at setup, so it has to be added again"
    )]
    NoIdentityToSendAs,
    #[error("the account's own address stays: remove the account to stop sending as it")]
    OwnAddressStays,
    #[error("this account already sends as {address}")]
    AlreadySendsAs { address: String },
    #[error("another template is already called {name}")]
    TemplateNameTaken { name: String },
    #[error("that draft is on its way; what goes out was frozen when you sent it")]
    OnItsWay,
    /// The attachments together are more than the account sends. Sizes are said in words.
    #[error(
        "that would make {total} of attachments, and a server would refuse above {limit}. Send \
         a link instead, or split the message"
    )]
    AttachmentsTooBig { total: String, limit: String },
    #[error(
        "{name} is not a picture the body can show. PNG, JPEG, GIF and WebP can; attach it instead"
    )]
    NotAnInlineImage { name: String },
    #[error("the pictures in the body would come to more than {limit}. Attach this one instead")]
    InlineImagesTooBig { limit: String },
    #[error("{} is {size}, and a server would refuse above {limit}", .path.display())]
    FileTooBig {
        path: PathBuf,
        size: String,
        limit: String,
    },
    #[error("that draft is queued for delivery; it cannot be discarded until the send settles")]
    Queued,
    /// The time a send was set for is already behind.
    #[error("{stamp} has already passed")]
    SendTimePassed { stamp: String },
    #[error("that draft was already sent at {at}")]
    SentAt { at: jiff::Timestamp },
    #[error("that message is already being sent")]
    AlreadySending,
    #[error("that message was already sent")]
    AlreadySent,
    #[error("the submission could not be queued")]
    NotQueued,
    #[error("that draft kept changing while it was being sent")]
    Changing,
    #[error("that message names no address to write to its list (it has no List-Post header)")]
    NoListPost,
    /// A large message is kept as the parts it was downloaded in, with its attachments left on
    /// the server, so what is here is not the message as it came.
    #[error(
        "that message is large, so it was downloaded in parts and its attachments were left on \
         the server. What is here is rebuilt from those parts, with the attachments empty, and \
         attaching it would send that rather than the message as it was sent. Forward it inline \
         instead"
    )]
    RebuiltFromParts,
    #[error(
        "that message is large, so it was downloaded in parts and its attachments were left on \
         the server. What is here is rebuilt from those parts, and redirecting it would send that \
         rather than the message as it came. Forward it instead"
    )]
    RebuiltNotRedirected,
    #[error("that message is {size}, and a server would refuse above {limit}")]
    MessageTooBig { size: String, limit: String },
    #[error(
        "{address} sends through Microsoft Graph, which delivers a message to the people its own \
         headers name, so a redirect would go back to whoever it first went to"
    )]
    RedirectThroughGraph { address: String },
    /// Nothing leaves an account that is not synced.
    #[error("{address} is paused, so nothing is sent from it")]
    AccountPaused { address: String },
}

impl DraftError {
    /// The step that mends this failure, when there is one: the front end words it.
    pub fn remedy(&self) -> Option<mail_logic::remedy::Remedy> {
        match self {
            DraftError::NoIdentityToSendAs => Some(mail_logic::remedy::Remedy::ReAddAccount),
            DraftError::AccountPaused { address } => Some(mail_logic::remedy::Remedy::Resume {
                address: address.clone(),
            }),
            _ => None,
        }
    }
}
