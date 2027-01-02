//! New mail, said out loud.
//!
//! Three questions, kept apart. *Which* of the messages a pass stored deserve a word is a pure
//! function of each message and a few facts about the user ([`verdict`]). *How many* words a burst
//! gets is another ([`batch`]). *Where* the words go is a seam ([`Notifier`]): the desktop's
//! notification server in the binary, a recorder in the tests, which must never raise a real one.
//!
//! The glue between them, [`announce`], is the only part that reads the store, and it reads it
//! after the pass: the pass applies the server's flags and fetches bodies after it stores a
//! header, so "is this still unread, is it still in the inbox" is the store's current answer and
//! not the one the header fetch built.
//!
//! A notification is the ordinary new-mail banner, the sender and the subject, as every mail
//! app's is. A one-time code in the message is never read into it, never offered on it and never
//! copied on arrival: it shows in a message's open reader, and nowhere a locked screen can read.

pub mod floor;

use mail_logic::notify::{
    Heard, Interest, Notifier, Places, Setting, Verdict, Whom, batch, heard, verdict,
};

use crate::error::CoreError;
use crate::error::Logged;
use jiff::Timestamp;
use mail_domain::AccountId;
use mail_domain::{EmailAddress, Message, MessageId};
use mail_logic::own::Own;
use mail_store::{Reads, Store, StoreError};
use std::collections::HashSet;
use std::path::Path;

const FILE_NAME: &str = "notify.json";

#[derive(Debug, Default, serde::Deserialize)]
struct Stored {
    #[serde(default)]
    notifications: Setting,
}

/// What `notify.json` said, or on when there is none or it cannot be read. Never written.
pub fn load(dir: &Path) -> Setting {
    crate::config::read_json::<Stored>(dir, FILE_NAME).notifications
}

/// Whether a watch announces what it fetches.
#[derive(Clone, Copy)]
pub enum Announce<'a> {
    /// `mailo sync`, `mailo watch --no-notify`, or notifications turned off.
    Quietly,
    To {
        store: &'a Store,
        notifier: &'a dyn Notifier,
        /// Whose mail is said, asked as each pass ends: the person's setting changed meanwhile
        /// is followed from the next pass.
        whom: &'a (dyn Fn() -> Whom + Sync),
    },
}

impl std::fmt::Debug for Announce<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Announce::Quietly => f.write_str("Quietly"),
            Announce::To { .. } => f.write_str("To(..)"),
        }
    }
}

/// Who `whom` means in the store now: everyone, or the VIPs it holds.
pub async fn heard_of(whom: Whom, reads: &mut impl Reads) -> Heard {
    match whom {
        Whom::Everyone => Heard::Everyone,
        Whom::Vips => Heard::Only(crate::vip::read(reads).await),
    }
}

/// Announce what one account's pass stored, returning how many notifications were raised.
///
/// `noted` are the arrivals a rule asked to be told of ([`RuleAction::Notify`]): those are said
/// wherever the rules filed them and whether or not they are read ([`heard`]).
///
/// Arms the account's floor on its first watched pass, whether or not anything arrived — the
/// pass that arms it is the start of "new", and everything dated before it is backfill.
///
/// `whom` is the person's "Notify for": under [`Whom::Vips`] only mail from a VIP is said, the
/// VIPs read from the store as the pass ends, so one marked a moment ago is heard at once.
///
/// [`RuleAction::Notify`]: mail_domain::RuleAction::Notify
pub async fn announce(
    store: &Store,
    account: AccountId,
    arrived: &[MessageId],
    noted: &[MessageId],
    notifier: &dyn Notifier,
    whom: Whom,
    now: Timestamp,
) -> Result<usize, CoreError> {
    let floor = floor::armed(store, &account, now).await?;
    if arrived.is_empty() {
        return Ok(0);
    }
    let interest = notifier.interest();
    // What is said is decided over one snapshot, read after the floor is armed.
    let mut read = store.read().await?;
    if !account_heard(&mut read, &account, &interest).await? {
        return Ok(0);
    }
    let own = own_addresses(&mut read).await?;
    let heard = heard_of(whom, &mut read).await;
    let followed = match interest.places {
        Places::Inbox => HashSet::new(),
        Places::Followed => followed_messages(&mut read, &account, arrived).await?,
    };
    // A message gone again already, expunged by the sweep of the same pass, has nothing to
    // announce.
    let mut held: Vec<(Message, mail_domain::Snooze)> = Vec::with_capacity(arrived.len());
    for id in arrived {
        let Some(message) = crate::read::message(&mut read, *id)
            .await
            .or_log("an arrived message could not be read")
            .flatten()
        else {
            continue;
        };
        let snooze = crate::read::summary(&mut read, message.thread)
            .await
            .or_log("a conversation's snooze could not be read")
            .flatten()
            .map(|summary| summary.snooze)
            // A conversation that is gone is not snoozed.
            .unwrap_or_default();
        held.push((message, snooze));
    }
    let announced: Vec<&Message> = held
        .iter()
        .filter(|(message, snooze)| {
            let followed = followed.contains(&message.id);
            // A rule's Notify is the person's own ask for this message, so whose mail is heard
            // does not apply to it; the floor and the user's own mail still do.
            let said = if noted.contains(&message.id) {
                let asked = verdict(
                    message,
                    *snooze,
                    &own,
                    &Heard::Everyone,
                    floor,
                    now,
                    followed,
                );
                self::heard(asked)
            } else {
                verdict(message, *snooze, &own, &heard, floor, now, followed)
            };
            said == Verdict::Announce
        })
        .map(|(message, _)| message)
        .collect();
    let notifications = batch(account, &announced);
    for notification in &notifications {
        notifier.show(notification);
    }
    Ok(notifications.len())
}

/// Whether `interest` wants to hear about `account`'s mail.
pub(crate) async fn account_heard(
    reads: &mut impl Reads,
    account: &AccountId,
    interest: &Interest,
) -> Result<bool, StoreError> {
    if interest.muted.is_empty() {
        return Ok(true);
    }
    Ok(mail_store::account::get(reads, account)
        .await?
        .is_none_or(|stored| interest.hears(&stored.plan.address)))
}

/// Which of `arrived`, a pass's new messages, are held in a mailbox of `account` that its server
/// lists as followed and that is not the Inbox or a place nobody is waiting on: a folder the
/// person made, or the server's own without a special use. Asked of the arrivals alone, so a
/// pass costs what it brought and not what the followed folders hold.
async fn followed_messages(
    reads: &mut impl Reads,
    account: &AccountId,
    arrived: &[MessageId],
) -> Result<HashSet<MessageId>, StoreError> {
    let folders: Vec<mail_domain::Folder> = mail_store::folder::list(reads, account)
        .await?
        .into_iter()
        .map(|stored| stored.folder)
        .collect();
    let mut held = HashSet::new();
    for mailbox in mail_logic::accounts::followed(&folders) {
        held.extend(
            mail_store::remote::addresses_in(reads, &mailbox, arrived)
                .await?
                .into_iter()
                .map(|(message, _)| message),
        );
    }
    Ok(held)
}

/// Every address the user sends from: each account's own, and each identity's.
pub async fn own_addresses(reads: &mut impl Reads) -> Result<Own, StoreError> {
    let accounts = mail_store::account::list(reads).await?;
    let identities = mail_store::account::identity_addresses(reads).await?;
    let addresses: Vec<EmailAddress> = accounts
        .into_iter()
        .flat_map(|account| {
            // An address the store holds that is no address is not one the user writes from.
            let own = account.plan.address.parse::<EmailAddress>().into_iter();
            own.chain(
                account
                    .plan
                    .identities
                    .into_iter()
                    .map(|identity| identity.from.email),
            )
        })
        .chain(
            identities
                .iter()
                // Text that is no address names no mailbox: it can match or reach nobody, so it is left out.
                .filter_map(|address| address.parse().ok()),
        )
        .collect();
    Ok(Own::new(addresses))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::support_tests::account;
    use mail_domain::{MailboxRole, ReadState, Snooze, ThreadId};
    use mail_logic::notify::Quiet;
    use mail_logic::vip::Vips;

    use mail_domain::{Address, Body, MessageKey, Star};

    fn at(hour: i8) -> Timestamp {
        jiff::civil::date(2026, 9, 24)
            .at(hour, 0, 0, 0)
            .to_zoned(jiff::tz::TimeZone::UTC)
            .unwrap()
            .timestamp()
    }

    fn message(n: u128, from: (&str, &str), subject: &str) -> Message {
        Message {
            id: MessageId::from_uuid(uuid::Uuid::from_u128(0x9000 + n)),
            thread: ThreadId::from_uuid(uuid::Uuid::from_u128(0x7000 + n)),
            account: account(),
            key: MessageKey::Rfc(
                mail_domain::RfcMessageId::parse(&format!("m{n}@example.test")).unwrap(),
            ),
            date: at(12),
            from: Some(Address {
                name: (!from.0.is_empty()).then(|| from.0.to_owned()),
                email: from.1.parse().unwrap(),
            }),
            reply_to: Vec::new(),
            to: Vec::new(),
            cc: Vec::new(),
            bcc: Vec::new(),
            subject: subject.to_owned(),
            in_reply_to: None,
            references: Vec::new(),
            rfc_message_id: None,
            read: ReadState::Unread,
            star: Star::Unstarred,
            flag: mail_domain::Hue::Red,
            marks: Default::default(),
            mailbox: MailboxRole::Inbox,
            labels: Vec::new(),
            body: Body::Absent,
            attachments: Vec::new(),
        }
    }

    #[test]
    fn the_old_file_is_read_leniently_and_is_on_without_it() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()), Setting::On, "on by default");
        std::fs::write(dir.path().join(FILE_NAME), r#"{"notifications":"off"}"#).unwrap();
        assert_eq!(load(dir.path()), Setting::Off);
        std::fs::write(dir.path().join(FILE_NAME), b"not json").unwrap();
        assert_eq!(load(dir.path()), Setting::On, "an unreadable file is on");
    }

    #[test]
    fn mail_in_a_followed_mailbox_is_announced_only_when_followed_mailboxes_are_asked_for() {
        let own = Own::default();
        let with = |role: MailboxRole| {
            let mut m = message(1, ("Ada", "ada@example.test"), "lunch");
            m.mailbox = role;
            m
        };
        let ask = |role: MailboxRole, followed: bool| {
            verdict(
                &with(role),
                Snooze::Inactive,
                &own,
                &Heard::Everyone,
                at(9),
                at(13),
                followed,
            )
        };
        let cases = [
            (
                "a followed folder, asked",
                MailboxRole::Archive,
                true,
                Verdict::Announce,
            ),
            (
                "a followed folder, not asked",
                MailboxRole::Archive,
                false,
                Verdict::Quiet(Quiet::Elsewhere(MailboxRole::Archive)),
            ),
            (
                "the inbox either way",
                MailboxRole::Inbox,
                false,
                Verdict::Announce,
            ),
            (
                "junk is never waited on",
                MailboxRole::Spam,
                true,
                Verdict::Quiet(Quiet::Elsewhere(MailboxRole::Spam)),
            ),
            (
                "nor trash",
                MailboxRole::Trash,
                true,
                Verdict::Quiet(Quiet::Elsewhere(MailboxRole::Trash)),
            ),
            (
                "nor sent",
                MailboxRole::Sent,
                true,
                Verdict::Quiet(Quiet::Elsewhere(MailboxRole::Sent)),
            ),
        ];
        for (name, role, followed, expect) in cases {
            assert_eq!(ask(role, followed), expect, "{name}");
        }
    }

    #[tokio::test]
    async fn vips_only_hears_the_vips_the_store_holds() {
        let (_dir, store) = mail_store::testing::open().await;
        let mut read = store.read().await.unwrap();
        assert_eq!(
            heard_of(Whom::Vips, &mut read).await,
            Heard::Only(Vips::default()),
            "VIPs only with nobody marked hears nobody"
        );
    }
}
