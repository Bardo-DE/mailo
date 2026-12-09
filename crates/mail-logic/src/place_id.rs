//! What a place is known by: stored in `settings.toml` and in a Space's recall file, and found
//! again after a restart, a rename or a new label.

use mail_domain::{AccountId, LabelId, MailboxRef, ViewId};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// One of mailo's own places: the ones every mail app has, and the few mailo adds. Each is
/// fixed, so each is named by its variant and not by what the window calls it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum OwnPlace {
    /// The inbox.
    Inbox,
    /// Conversations with a starred message.
    Starred,
    /// Conversations snoozed and still away.
    Snoozed,
    /// The archive.
    Archive,
    /// Sent mail.
    Sent,
    /// The drafts table.
    Drafts,
    /// Messages held to leave at a time the person chose.
    Scheduled,
    /// Spam.
    Spam,
    /// The trash.
    Trash,
    /// Pinned conversations.
    Pinned,
    /// Sent mail with a follow-up reminder.
    Waiting,
    /// Conversations the person opened, newest first.
    History,
    /// Conversations with the people marked as VIPs.
    Vips,
}

impl OwnPlace {
    /// Every own place, in listed order.
    pub const ALL: [OwnPlace; 13] = [
        OwnPlace::Inbox,
        OwnPlace::Starred,
        OwnPlace::Snoozed,
        OwnPlace::Archive,
        OwnPlace::Sent,
        OwnPlace::Drafts,
        OwnPlace::Scheduled,
        OwnPlace::Spam,
        OwnPlace::Trash,
        OwnPlace::Pinned,
        OwnPlace::Waiting,
        OwnPlace::History,
        OwnPlace::Vips,
    ];

    /// The word that stands for it in a [`PlaceId`]'s text.
    const fn word(self) -> &'static str {
        match self {
            OwnPlace::Inbox => "inbox",
            OwnPlace::Starred => "starred",
            OwnPlace::Snoozed => "snoozed",
            OwnPlace::Archive => "archive",
            OwnPlace::Sent => "sent",
            OwnPlace::Drafts => "drafts",
            OwnPlace::Scheduled => "scheduled",
            OwnPlace::Spam => "spam",
            OwnPlace::Trash => "trash",
            OwnPlace::Pinned => "pinned",
            OwnPlace::Waiting => "waiting",
            OwnPlace::History => "history",
            OwnPlace::Vips => "vips",
        }
    }
}

/// What a place is, apart from what it is called, so a rename keeps it remembered.
///
/// A label called "Archive" and the Archive place are different ids. The text form (what
/// `settings.toml` and the recall file hold, and what keys a map) is `inbox`, `label:<uuid>`,
/// `folder:<account>:<path>` and `view:<uuid>`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PlaceId {
    /// One of mailo's own places, mailbox roles among them.
    Own(OwnPlace),
    /// A label the person made or a provider's folder or category that became one.
    Label(LabelId),
    /// A server folder with no role and no label behind it.
    Folder(MailboxRef),
    /// A saved view.
    View(ViewId),
}

impl PlaceId {
    /// The inbox, the first place.
    pub const INBOX: PlaceId = PlaceId::Own(OwnPlace::Inbox);
}

impl fmt::Display for PlaceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlaceId::Own(own) => f.write_str(own.word()),
            PlaceId::Label(id) => write!(f, "label:{id}"),
            PlaceId::Folder(mailbox) => write!(f, "folder:{}:{}", mailbox.account, mailbox.path),
            PlaceId::View(id) => write!(f, "view:{id}"),
        }
    }
}

/// Text that does not name a place.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("not a place: {0:?}")]
pub struct ParsePlaceIdError(String);

impl FromStr for PlaceId {
    type Err = ParsePlaceIdError;

    fn from_str(text: &str) -> Result<Self, ParsePlaceIdError> {
        let refused = || ParsePlaceIdError(text.to_owned());
        if let Some(own) = OwnPlace::ALL.into_iter().find(|own| own.word() == text) {
            return Ok(PlaceId::Own(own));
        }
        let (kind, rest) = text.split_once(':').ok_or_else(refused)?;
        match kind {
            "label" => rest.parse().map(PlaceId::Label).map_err(|_| refused()),
            "view" => rest.parse().map(PlaceId::View).map_err(|_| refused()),
            "folder" => {
                let (account, path) = rest.split_once(':').ok_or_else(refused)?;
                Ok(PlaceId::Folder(MailboxRef {
                    account: AccountId::parse(account).map_err(|_| refused())?,
                    path: path.to_owned(),
                }))
            }
            _ => Err(refused()),
        }
    }
}

impl Serialize for PlaceId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for PlaceId {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_domain::id::new_account_id;

    #[test]
    fn every_place_id_reads_back_from_its_text() {
        let mut ids: Vec<PlaceId> = OwnPlace::ALL.into_iter().map(PlaceId::Own).collect();
        ids.push(PlaceId::Label(LabelId::generate()));
        ids.push(PlaceId::View(ViewId::generate()));
        for path in ["Work", "Work/2026", "a:b", "[Gmail]/All Mail"] {
            ids.push(PlaceId::Folder(MailboxRef {
                account: new_account_id(),
                path: path.to_owned(),
            }));
        }
        for id in ids {
            assert_eq!(id.to_string().parse::<PlaceId>(), Ok(id.clone()), "{id}");
            let json = serde_json::to_string(&id).unwrap();
            assert_eq!(serde_json::from_str::<PlaceId>(&json).unwrap(), id);
        }
    }

    #[test]
    fn the_stored_text_is_plain() {
        assert_eq!(PlaceId::INBOX.to_string(), "inbox");
        assert_eq!(PlaceId::Own(OwnPlace::Vips).to_string(), "vips");
        let id = LabelId::generate();
        assert_eq!(PlaceId::Label(id).to_string(), format!("label:{id}"));
    }

    #[test]
    fn text_that_names_no_place_is_refused() {
        for text in [
            "",
            "Inbox",
            "place:Inbox",
            "label:",
            "label:x",
            "view:1",
            "folder:Work",
            "folder:A B:x",
        ] {
            assert!(text.parse::<PlaceId>().is_err(), "{text:?}");
        }
    }
}
