//! What the client does in `mail-core` for a caller that has no store: the same calls, with the
//! store the client's.
//!
//! Each handle ([`Client::compose`], [`Client::template`], …) is named for the `mail-core` module
//! it calls, and each of its methods for the function, taking what that function takes but the
//! store. They run on the caller's thread, as a small read or write the caller needs the answer to
//! at once.

mod act {
    use crate::client::Client;
    use mail_domain::*;
    use mail_logic::undo::Undo;

    /// What the client calls in `crate::act`.
    #[derive(Clone, Copy, Debug)]
    pub struct Act<'a>(pub(super) &'a Client);

    impl Client {
        /// `crate::act`, over this client's store.
        pub fn acting(&self) -> Act<'_> {
            Act(self)
        }
    }

    impl Act<'_> {
        /// `crate::act::perform`.
        pub fn perform(&self, thread: ThreadId, op: Op) -> Option<Undo> {
            crate::act::perform(self.0.store(), thread, op)
        }

        /// `crate::act::take_back`.
        pub fn take_back(&self, entry: &Undo) -> bool {
            crate::act::take_back(self.0.store(), entry)
        }
    }
}
pub use act::Act;

mod attach {
    use crate::client::CallError;
    use crate::client::Client;
    use mail_domain::*;
    use std::path::{Path, PathBuf};

    /// What the client calls in `crate::attach`.
    #[derive(Clone, Copy, Debug)]
    pub struct Attach<'a>(pub(super) &'a Client);

    impl Client {
        /// `crate::attach`, over this client's store.
        pub fn attach(&self) -> Attach<'_> {
            Attach(self)
        }
    }

    impl Attach<'_> {
        /// `crate::attach::save`.
        pub fn save(
            &self,
            message: MessageId,
            index: usize,
            dir: &Path,
        ) -> Result<PathBuf, CallError> {
            crate::attach::save(self.0.store(), message, index, dir)
                .map_err(crate::client::CallError::from)
        }
    }
}
pub use attach::Attach;

mod compose {
    use crate::client::CallError;
    use crate::client::Client;
    use jiff::Timestamp;
    use mail_domain::AccountId;
    use mail_domain::*;
    use mail_logic::compose::*;

    /// What the client calls in `crate::compose`.
    #[derive(Clone, Copy, Debug)]
    pub struct Compose<'a>(pub(super) &'a Client);

    impl Client {
        /// `crate::compose`, over this client's store.
        pub fn compose(&self) -> Compose<'_> {
            Compose(self)
        }
    }

    impl Compose<'_> {
        /// `crate::compose::account_for`.
        pub fn account_for(&self, wanted: Option<&str>) -> Result<AccountId, CallError> {
            crate::compose::account_for(self.0.store(), wanted)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::compose::attach_bytes`.
        pub fn attach_bytes(
            &self,
            draft: DraftId,
            name: &str,
            bytes: &[u8],
            now: Timestamp,
        ) -> Result<Draft, CallError> {
            crate::compose::attach_bytes(self.0.store(), draft, name, bytes, now)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::compose::attached_to`.
        pub fn attached_to(&self, draft: &Draft) -> Vec<(String, String)> {
            crate::compose::attached_to(self.0.store(), draft)
        }

        /// `crate::compose::discard`.
        pub fn discard(&self, draft: DraftId) -> Result<String, CallError> {
            crate::compose::discard(self.0.store(), draft).map_err(crate::client::CallError::from)
        }

        /// `crate::compose::draft_forward`.
        pub fn draft_forward(
            &self,
            message: MessageId,
            to: &[Address],
            body: &str,
            now: Timestamp,
        ) -> Result<Draft, CallError> {
            crate::compose::draft_forward(self.0.store(), message, to, body, now)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::compose::draft_forward_attached`.
        pub fn draft_forward_attached(
            &self,
            message: MessageId,
            to: &[Address],
            body: &str,
            now: Timestamp,
        ) -> Result<Draft, CallError> {
            crate::compose::draft_forward_attached(self.0.store(), message, to, body, now)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::compose::draft_mailto`.
        pub fn draft_mailto(
            &self,
            account: AccountId,
            link: &email_headers::MailtoUri,
            now: Timestamp,
        ) -> Result<Draft, CallError> {
            crate::compose::draft_mailto(self.0.store(), account, link, now)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::compose::draft_new`.
        pub fn draft_new(
            &self,
            account: AccountId,
            to: &[Address],
            subject: &str,
            body: &str,
            now: Timestamp,
        ) -> Result<Draft, CallError> {
            crate::compose::draft_new(self.0.store(), account, to, subject, body, now)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::compose::draft_reply`.
        pub fn draft_reply(
            &self,
            message: MessageId,
            scope: ReplyScope,
            body: &str,
            now: Timestamp,
        ) -> Result<Draft, CallError> {
            crate::compose::draft_reply(self.0.store(), message, scope, body, now)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::compose::identity_of`.
        pub fn identity_of(
            &self,
            account: AccountId,
            wanted: Option<IdentityId>,
        ) -> Result<Identity, CallError> {
            crate::compose::identity_of(self.0.store(), account, wanted)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::compose::move_draft_to`.
        pub fn move_draft_to(
            &self,
            draft: DraftId,
            account: AccountId,
            now: Timestamp,
        ) -> Result<Draft, CallError> {
            crate::compose::move_draft_to(self.0.store(), draft, account, now)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::compose::queue_with`.
        pub fn queue_with(
            &self,
            secrets: &crate::secrets::Vault,
            ask: mail_logic::protection::Ask<'_>,
            draft: DraftId,
            leaves: Leaves,
            now: Timestamp,
        ) -> Result<(Draft, mail_domain::mime::Posting), crate::client::protect::SendError>
        {
            crate::compose::queue_with(self.0.store(), secrets, ask, draft, leaves, now)
                .map_err(crate::client::protect::SendError::from)
        }

        /// `crate::compose::save`.
        pub fn save(&self, draft: &Draft) -> Result<(), CallError> {
            crate::compose::save(self.0.store(), draft).map_err(crate::client::CallError::from)
        }

        /// `crate::compose::sending_accounts`.
        pub fn sending_accounts(&self) -> Vec<(String, AccountId)> {
            crate::compose::sending_accounts(self.0.store())
        }

        /// `crate::compose::attach_inline`.
        pub fn attach_inline(
            &self,
            draft: DraftId,
            name: &str,
            bytes: &[u8],
            now: Timestamp,
        ) -> Result<(Draft, mail_domain::ContentId), CallError> {
            crate::compose::attach_inline(self.0.store(), draft, name, bytes, now)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::compose::copy_myself`.
        pub fn copy_myself(&self, draft: DraftId, to: Myself) -> Result<Draft, CallError> {
            crate::compose::copy_myself(self.0.store(), draft, to)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::compose::draft_again`.
        pub fn draft_again(&self, message: MessageId, now: Timestamp) -> Result<Draft, CallError> {
            crate::compose::draft_again(self.0.store(), message, now)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::compose::draft_answer`.
        pub fn draft_answer(
            &self,
            message: MessageId,
            to: Answer,
            quote: Quote<'_>,
            now: Timestamp,
            placement: mail_logic::signature::Placement,
        ) -> Result<Draft, CallError> {
            crate::compose::draft_answer(self.0.store(), message, to, quote, now, placement)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::compose::inline_parts`.
        pub fn inline_parts(&self, draft: &Draft) -> Vec<mail_domain::mime::ParsedPart> {
            crate::compose::inline_parts(self.0.store(), draft)
        }

        /// `crate::compose::keep_on_server`.
        pub fn keep_on_server(&self, draft: DraftId, now: Timestamp) -> Result<bool, CallError> {
            crate::compose::keep_on_server(self.0.store(), draft, now)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::compose::move_draft_to_identity`.
        pub fn move_draft_to_identity(
            &self,
            draft: DraftId,
            identity: IdentityId,
            now: Timestamp,
        ) -> Result<Draft, CallError> {
            crate::compose::move_draft_to_identity(self.0.store(), draft, identity, now)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::compose::queue_sized`.
        pub fn queue_sized(
            &self,
            secrets: &crate::secrets::Vault,
            ask: mail_logic::protection::Ask<'_>,
            draft: DraftId,
            leaves: Leaves,
            pictures: mail_logic::picture::PictureSize,
            now: Timestamp,
        ) -> Result<(Draft, mail_domain::mime::Posting), crate::client::protect::SendError>
        {
            crate::compose::queue_sized(self.0.store(), secrets, ask, draft, leaves, pictures, now)
                .map_err(crate::client::protect::SendError::from)
        }

        /// `crate::compose::queue_reminding`.
        pub fn queue_reminding(
            &self,
            secrets: &crate::secrets::Vault,
            ask: mail_logic::protection::Ask<'_>,
            (draft, pictures): (DraftId, mail_logic::picture::PictureSize),
            (leaves, remind): (Leaves, Option<Timestamp>),
            now: Timestamp,
        ) -> Result<(Draft, mail_domain::mime::Posting), crate::client::protect::SendError>
        {
            crate::compose::queue_reminding(
                self.0.store(),
                secrets,
                ask,
                (draft, pictures),
                (leaves, remind),
                now,
            )
            .map_err(crate::client::protect::SendError::from)
        }

        /// `crate::compose::withdraw_redirect`.
        pub fn withdraw_redirect(&self, redirected: &Redirected) -> Result<(), CallError> {
            crate::compose::withdraw_redirect(self.0.store(), redirected)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::compose::written_as`.
        pub fn written_as(&self, message: MessageId) -> Option<Written> {
            crate::compose::written_as(self.0.store(), message)
        }

        /// `crate::compose::unsend`.
        pub fn unsend(&self, draft: DraftId, now: Timestamp) -> Result<Draft, CallError> {
            crate::compose::unsend(self.0.store(), draft, now)
                .map_err(crate::client::CallError::from)
        }
    }
}
pub use compose::Compose;

mod contacts {
    use crate::client::CallError;
    use crate::client::Client;
    use mail_logic::contacts::*;

    /// What the client calls in `crate::contacts`.
    #[derive(Clone, Copy, Debug)]
    pub struct Contacts<'a>(pub(super) &'a Client);

    impl Client {
        /// `crate::contacts`, over this client's store.
        pub fn book(&self) -> Contacts<'_> {
            Contacts(self)
        }
    }

    impl Contacts<'_> {
        /// `crate::contacts::export`.
        pub fn export(&self) -> Result<String, CallError> {
            crate::contacts::export(self.0.store()).map_err(crate::client::CallError::from)
        }

        /// `crate::contacts::import`.
        pub fn import(&self, bytes: &[u8]) -> Result<Imported, CallError> {
            crate::contacts::import(self.0.store(), bytes).map_err(crate::client::CallError::from)
        }
    }
}
pub use contacts::Contacts;

mod contacts_groups {
    use crate::client::CallError;
    use crate::client::Client;
    use crate::client::book::{GroupError, Labelled, Offer};
    use mail_store::{Group, GroupId};

    /// What the client calls in `crate::contacts::groups`.
    #[derive(Clone, Copy, Debug)]
    pub struct ContactsGroups<'a>(pub(super) &'a Client);

    impl Client {
        /// `crate::contacts::groups`, over this client's store.
        pub fn contacts_groups(&self) -> ContactsGroups<'_> {
            ContactsGroups(self)
        }
    }

    impl ContactsGroups<'_> {
        /// `crate::contacts::groups::offers`.
        pub fn offers(&self, typed: &str) -> Vec<Offer> {
            crate::contacts::groups::offers(self.0.store(), typed)
                .into_iter()
                .map(Offer::from)
                .collect()
        }

        /// `crate::contacts::groups::add`.
        pub fn add(&self, id: &GroupId, typed: &str) -> Result<Group, GroupError> {
            crate::contacts::groups::add(self.0.store(), id, typed).map_err(GroupError::from)
        }

        /// `crate::contacts::groups::create`.
        pub fn create(&self, name: &str) -> Result<Group, GroupError> {
            crate::contacts::groups::create(self.0.store(), name).map_err(GroupError::from)
        }

        /// `crate::contacts::groups::forget`.
        pub fn forget(&self, id: &GroupId) -> Result<(), GroupError> {
            crate::contacts::groups::forget(self.0.store(), id).map_err(GroupError::from)
        }

        /// `crate::contacts::groups::listed`.
        pub fn listed(&self, filter: &str) -> Result<Vec<Group>, CallError> {
            crate::contacts::groups::listed(self.0.store(), filter)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::contacts::groups::members`.
        pub fn members(&self, group: &Group) -> Vec<(String, Labelled)> {
            crate::contacts::groups::members(self.0.store(), group)
                .into_iter()
                .map(|(uri, labelled)| (uri, Labelled::from(labelled)))
                .collect()
        }

        /// `crate::contacts::groups::remove`.
        pub fn remove(&self, id: &GroupId, uri: &str) -> Result<Group, GroupError> {
            crate::contacts::groups::remove(self.0.store(), id, uri).map_err(GroupError::from)
        }

        /// `crate::contacts::groups::rename`.
        pub fn rename(&self, id: &GroupId, name: &str) -> Result<Group, GroupError> {
            crate::contacts::groups::rename(self.0.store(), id, name).map_err(GroupError::from)
        }
    }
}
pub use contacts_groups::ContactsGroups;

mod contacts_people {
    use crate::client::CallError;
    use crate::client::Client;
    use crate::client::book::{Added, PersonError};
    use mail_domain::pim::vcard::Details;
    use mail_store::{CardId, PersonCard};

    /// What the client calls in `crate::contacts::people`.
    #[derive(Clone, Copy, Debug)]
    pub struct ContactsPeople<'a>(pub(super) &'a Client);

    impl Client {
        /// `crate::contacts::people`, over this client's store.
        pub fn people(&self) -> ContactsPeople<'_> {
            ContactsPeople(self)
        }
    }

    impl ContactsPeople<'_> {
        /// `crate::contacts::people::add_sender`.
        pub fn add_sender(&self, address: &str, name: &str) -> Result<Added, PersonError> {
            crate::contacts::people::add_sender(self.0.store(), address, name)
                .map(Added::from)
                .map_err(PersonError::from)
        }

        /// `crate::contacts::people::create`.
        pub fn create(&self, details: &Details) -> Result<PersonCard, PersonError> {
            crate::contacts::people::create(self.0.store(), details).map_err(PersonError::from)
        }

        /// `crate::contacts::people::forget`.
        pub fn forget(&self, id: &CardId) -> Result<(), PersonError> {
            crate::contacts::people::forget(self.0.store(), id).map_err(PersonError::from)
        }

        /// `crate::contacts::people::listed`.
        pub fn listed(&self, filter: &str) -> Result<Vec<PersonCard>, CallError> {
            crate::contacts::people::listed(self.0.store(), filter)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::contacts::people::photo_of`.
        pub fn photo_of(&self, address: &str) -> Option<String> {
            crate::contacts::people::photo_of(self.0.store(), address)
        }

        /// `crate::contacts::people::save`.
        pub fn save(&self, id: &CardId, details: &Details) -> Result<PersonCard, PersonError> {
            crate::contacts::people::save(self.0.store(), id, details).map_err(PersonError::from)
        }
    }
}
pub use contacts_people::ContactsPeople;

mod export {
    use crate::client::CallError;
    use crate::client::Client;
    use crate::client::files::Target;
    use jiff::Timestamp;
    use mail_domain::*;
    use mail_logic::transfer::{Exported, RawHead};
    use std::path::{Path, PathBuf};

    /// What the client calls in `crate::export`.
    #[derive(Clone, Copy, Debug)]
    pub struct Export<'a>(pub(super) &'a Client);

    impl Client {
        /// `crate::export`, over this client's store.
        pub fn export(&self) -> Export<'_> {
            Export(self)
        }
    }

    impl Export<'_> {
        /// `crate::export::export`.
        pub fn export(
            &self,
            messages: &[MessageId],
            target: &Target,
            now: Timestamp,
            progress: &mut dyn FnMut(&Exported),
        ) -> Result<Exported, CallError> {
            crate::export::export(
                self.0.store(),
                &self.0.net().environment(),
                messages,
                &target.core(),
                now,
                progress,
            )
            .map_err(crate::client::CallError::from)
        }

        /// `crate::export::raw_head`.
        pub fn raw_head(&self, id: MessageId, limit: usize) -> Result<Option<RawHead>, CallError> {
            crate::export::raw_head(self.0.store(), id, limit)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::export::save_eml`.
        pub fn save_eml(&self, id: MessageId, dir: &Path) -> Result<Option<PathBuf>, CallError> {
            crate::export::save_eml(self.0.store(), id, dir).map_err(crate::client::CallError::from)
        }

        /// `crate::export::select`.
        pub fn select(&self, query: &str, now: Timestamp) -> Result<Vec<MessageId>, CallError> {
            crate::export::select(self.0.store(), query, now)
                .map_err(crate::client::CallError::from)
        }
    }
}
pub use export::Export;

mod folder {
    use crate::client::Client;
    use jiff::Timestamp;
    use mail_domain::AccountId;
    use mail_domain::folder::*;
    use mail_domain::*;

    /// What the client calls in `crate::folder`.
    #[derive(Clone, Copy, Debug)]
    pub struct Folder<'a>(pub(super) &'a Client);

    impl Client {
        /// `crate::folder`, over this client's store.
        pub fn folder(&self) -> Folder<'_> {
            Folder(self)
        }
    }

    impl Folder<'_> {
        /// `crate::folder::change`.
        pub fn change(
            &self,
            account: AccountId,
            work: FolderWork,
            now: Timestamp,
        ) -> Result<Applied, Refusal> {
            let accounts = self
                .0
                .net()
                .roster()
                .map_err(|e| Refusal::Store(e.to_string()))?;
            crate::folder::change(self.0.store(), &accounts, account, work, now)
        }
    }
}
pub use folder::Folder;

mod follow_up {
    use crate::client::CallError;
    use crate::client::Client;
    use crate::follow_up::*;
    use jiff::Timestamp;
    use mail_domain::*;
    use mail_logic::notify::Notifier;

    /// What the client calls in `crate::follow_up`.
    #[derive(Clone, Copy, Debug)]
    pub struct FollowUp<'a>(pub(super) &'a Client);

    impl Client {
        /// `crate::follow_up`, over this client's store.
        pub fn follow_up(&self) -> FollowUp<'_> {
            FollowUp(self)
        }
    }

    impl FollowUp<'_> {
        /// `crate::follow_up::after_queue`.
        pub fn after_queue(
            &self,
            draft: &Draft,
            raw: &[u8],
            at: Option<Timestamp>,
            set: Timestamp,
        ) -> Result<(), CallError> {
            crate::follow_up::after_queue(self.0.store(), draft, raw, at, set)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::follow_up::next_due`.
        pub fn next_due(&self) -> Option<Timestamp> {
            crate::follow_up::next_due(self.0.store())
        }

        /// `crate::follow_up::sweep_and_announce`.
        pub fn sweep_and_announce(
            &self,
            notifier: Option<&dyn Notifier>,
            now: Timestamp,
        ) -> Result<Swept, CallError> {
            crate::follow_up::sweep_and_announce(self.0.store(), notifier, now)
                .map_err(crate::client::CallError::from)
        }
    }
}
pub use follow_up::FollowUp;

mod history {
    use crate::client::Client;
    use jiff::Timestamp;
    use mail_domain::*;

    /// What the client calls in `crate::history`.
    #[derive(Clone, Copy, Debug)]
    pub struct History<'a>(pub(super) &'a Client);

    impl Client {
        /// `crate::history`, over this client's store.
        pub fn history(&self) -> History<'_> {
            History(self)
        }
    }

    impl History<'_> {
        /// `crate::history::record`.
        pub fn record(&self, thread: ThreadId, now: Timestamp) {
            crate::history::record(self.0.store(), thread, now)
        }
    }
}
pub use history::History;

mod invite {
    use crate::Store as _;
    use crate::client::CallError;
    use crate::client::Client;
    use crate::error::CoreError;
    use crate::invite::*;
    use jiff::Timestamp;
    use mail_domain::invite::Answered;
    use mail_domain::*;

    /// What the client calls in `crate::invite`.
    #[derive(Clone, Copy, Debug)]
    pub struct Invite<'a>(pub(super) &'a Client);

    impl Client {
        /// `crate::invite`, over this client's store.
        pub fn invite(&self) -> Invite<'_> {
            Invite(self)
        }
    }

    impl Invite<'_> {
        /// `crate::invite::answer`.
        pub fn answer(
            &self,
            message: MessageId,
            attendance: Attendance,
            comment: Option<&str>,
            now: Timestamp,
        ) -> Result<Answered, CallError> {
            crate::invite::answer(self.0.store(), message, attendance, comment, now)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::invite::export`.
        pub fn export(&self, message: MessageId) -> Result<Vec<u8>, CallError> {
            crate::invite::export(self.0.store(), message).map_err(crate::client::CallError::from)
        }

        /// The event of `message`'s invitation as Add to Calendar puts it in a calendar: with the
        /// answer the reader gave it, when that answer is to this version of it. Times are
        /// written in `zone`.
        pub fn event_to_add(
            &self,
            message: MessageId,
            zone: &jiff::tz::TimeZone,
        ) -> Result<account_calendar::Event, CallError> {
            let store = self.0.store();
            let answered = match state(store, &store.message(message).map_err(CallError::from)?)
                .map_err(CallError::from)?
            {
                InviteState::Shown { invite, answered } => answered
                    .filter(|answer| answer.sequence >= invite.sequence)
                    .map(|answer| answer.attendance),
                _ => None,
            };
            event_of(store, message, answered, zone).map_err(CallError::from)
        }

        /// `crate::invite::event_of`, as `message`'s invitation reads once `attendance` is
        /// the answer.
        pub fn event_answered(
            &self,
            message: MessageId,
            attendance: Attendance,
            zone: &jiff::tz::TimeZone,
        ) -> Result<account_calendar::Event, CallError> {
            event_of(self.0.store(), message, Some(attendance), zone).map_err(CallError::from)
        }

        /// The `UID` of the event `message` cancels: `NoInvitation` when it cancels none.
        pub fn cancelled_uid(&self, message: MessageId) -> Result<String, CallError> {
            let store = self.0.store();
            match state(store, &store.message(message).map_err(CallError::from)?)
                .map_err(CallError::from)?
            {
                InviteState::Shown { invite, .. }
                    if invite.kind == mail_domain::pim::Kind::Cancelled =>
                {
                    Ok(invite.uid)
                }
                _ => Err(CoreError::from(InviteError::NoInvitation).into()),
            }
        }

        /// `crate::invite::propose`.
        pub fn propose(
            &self,
            message: MessageId,
            start: Timestamp,
            comment: Option<&str>,
            now: Timestamp,
        ) -> Result<Proposed, CallError> {
            crate::invite::propose(self.0.store(), message, start, comment, now)
                .map_err(CallError::from)
        }
    }
}
pub use invite::Invite;

mod pgp {
    use crate::client::Client;
    use crate::protect::Seal;
    use jiff::Timestamp;
    use mail_domain::*;

    /// What the client calls in `crate::pgp`.
    #[derive(Clone, Copy, Debug)]
    pub struct Pgp<'a>(pub(super) &'a Client);

    impl Client {
        /// `crate::pgp`, over this client's store.
        pub fn pgp(&self) -> Pgp<'_> {
            Pgp(self)
        }
    }

    impl Pgp<'_> {
        /// `crate::pgp::OpenPgp::check`.
        pub fn check(
            &self,
            draft: &Draft,
            identity: &Identity,
            now: Timestamp,
        ) -> Result<(), crate::client::protect::PgpError> {
            crate::pgp::OpenPgp::check(self.0.store(), draft, identity, now)
                .map_err(crate::client::protect::PgpError::from)
        }

        /// `crate::pgp::own_key`.
        pub fn own_key(
            &self,
            address: &str,
        ) -> Result<Option<PgpKey>, crate::client::protect::PgpError> {
            crate::pgp::own_key(self.0.store(), address)
                .map_err(crate::client::protect::PgpError::from)
        }
    }
}
pub use pgp::Pgp;

mod pgp_keys {
    use crate::client::Client;
    use crate::pgp::keys::*;
    use email_crypto::openpgp::Fingerprint;
    use jiff::Timestamp;
    use mail_domain::*;
    use mail_logic::protection::WithSecret;

    /// What the client calls in `crate::pgp::keys`.
    #[derive(Clone, Copy, Debug)]
    pub struct PgpKeys<'a>(pub(super) &'a Client);

    impl Client {
        /// `crate::pgp::keys`, over this client's store.
        pub fn keys(&self) -> PgpKeys<'_> {
            PgpKeys(self)
        }
    }

    impl PgpKeys<'_> {
        /// `crate::pgp::keys::delete`.
        pub fn delete(
            &self,
            secrets: &crate::secrets::Vault,
            key: &PgpKey,
            with_secret: WithSecret,
        ) -> Result<(), crate::client::protect::PgpError> {
            crate::pgp::keys::delete(self.0.store(), secrets, key, with_secret)
                .map_err(crate::client::protect::PgpError::from)
        }

        /// `crate::pgp::keys::export_secret`.
        pub fn export_secret(
            &self,
            secrets: &crate::secrets::Vault,
            key: &PgpKey,
        ) -> Result<String, crate::client::protect::PgpError> {
            crate::pgp::keys::export_secret(self.0.store(), secrets, key)
                .map_err(crate::client::protect::PgpError::from)
        }

        /// `crate::pgp::keys::generate`.
        pub fn generate(
            &self,
            secrets: &crate::secrets::Vault,
            address: &str,
            now: Timestamp,
        ) -> Result<PgpKey, crate::client::protect::PgpError> {
            crate::pgp::keys::generate(self.0.store(), secrets, address, now)
                .map_err(crate::client::protect::PgpError::from)
        }

        /// `crate::pgp::keys::import`.
        pub fn import(
            &self,
            secrets: &crate::secrets::Vault,
            bytes: &[u8],
            now: Timestamp,
        ) -> Result<Vec<Imported>, crate::client::protect::PgpError> {
            crate::pgp::keys::import(self.0.store(), secrets, bytes, now)
                .map_err(crate::client::protect::PgpError::from)
        }

        /// `crate::pgp::keys::restore`.
        pub fn restore(&self, key: &PgpKey) -> Result<(), crate::client::protect::PgpError> {
            crate::pgp::keys::restore(self.0.store(), key)
                .map_err(crate::client::protect::PgpError::from)
        }

        /// `crate::pgp::keys::verify`.
        pub fn verify(
            &self,
            fingerprint: Fingerprint,
        ) -> Result<(), crate::client::protect::PgpError> {
            crate::pgp::keys::verify(self.0.store(), fingerprint)
                .map_err(crate::client::protect::PgpError::from)
        }
    }
}
pub use pgp_keys::PgpKeys;

mod preview {
    use crate::client::Client;
    use mail_domain::*;
    use mail_logic::attachment_image::*;

    /// What the client calls in `crate::attachment_image`.
    #[derive(Clone, Copy, Debug)]
    pub struct Preview<'a>(pub(super) &'a Client);

    impl Client {
        /// `crate::attachment_image`, over this client's store.
        pub fn preview(&self) -> Preview<'_> {
            Preview(self)
        }
    }

    impl Preview<'_> {
        /// `crate::attachment_image::load`.
        pub fn load(
            &self,
            message: MessageId,
            index: usize,
        ) -> Result<(Kind, Vec<u8>), Unavailable> {
            crate::attachment_image::load(self.0.store(), message, index)
        }
    }
}
pub use preview::Preview;

mod print {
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
        pub fn document(
            &self,
            id: uuid::Uuid,
            zone: &jiff::tz::TimeZone,
            now: Timestamp,
            pages: Pages,
            clock: HourCycle,
        ) -> Result<Printed, CallError> {
            crate::html_document::document(self.0.store(), id, zone, now, pages, clock)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::html_document::document_with`.
        pub fn document_with(
            &self,
            id: uuid::Uuid,
            zone: &jiff::tz::TimeZone,
            now: Timestamp,
            options: &Options<'_>,
            pictures: Option<&Pictures<'_>>,
        ) -> Result<Printed, CallError> {
            crate::html_document::document_with(self.0.store(), id, zone, now, options, pictures)
                .map_err(crate::client::CallError::from)
        }
    }
}
pub use print::Print;

mod query {
    use crate::client::Client;
    use mail_domain::*;

    /// What the client calls in `crate::query`.
    #[derive(Clone, Copy, Debug)]
    pub struct Query<'a>(pub(super) &'a Client);

    impl Client {
        /// `crate::query`, over this client's store.
        pub fn query(&self) -> Query<'_> {
            Query(self)
        }
    }

    impl Query<'_> {
        /// `crate::query::known_labels`.
        pub fn known_labels(&self) -> Vec<(String, LabelId)> {
            crate::query::known_labels(self.0.store())
        }

        /// `crate::vip::read`.
        pub fn vips(&self) -> mail_logic::vip::Vips {
            crate::vip::read(self.0.store())
        }

        /// `crate::vip::listed`.
        pub fn listed_vips(&self) -> Result<Vec<crate::vip::Vip>, crate::client::CallError> {
            crate::vip::listed(self.0.store()).map_err(crate::client::CallError::from)
        }

        /// `crate::vip::set`.
        pub fn set_vip(
            &self,
            address: &str,
            name: Option<&str>,
            mark: mail_logic::vip::Mark,
        ) -> Result<(), crate::client::CallError> {
            crate::vip::set(self.0.store(), address, name, mark)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::query::known_accounts`.
        pub fn known_accounts(&self) -> Vec<(String, mail_domain::AccountId)> {
            crate::query::known_accounts(self.0.store())
        }
    }
}
pub use query::Query;

mod receipt {
    use crate::client::CallError;
    use crate::client::Client;
    use crate::receipt::*;
    use jiff::Timestamp;
    use mail_domain::*;

    /// What the client calls in `crate::receipt`.
    #[derive(Clone, Copy, Debug)]
    pub struct Receipt<'a>(pub(super) &'a Client);

    impl Client {
        /// `crate::receipt`, over this client's store.
        pub fn receipt(&self) -> Receipt<'_> {
            Receipt(self)
        }
    }

    impl Receipt<'_> {
        /// `crate::receipt::answer`.
        pub fn answer(
            &self,
            message: MessageId,
            answer: ReceiptAnswer,
            now: Timestamp,
        ) -> Result<Settled, CallError> {
            crate::receipt::answer(self.0.store(), message, answer, now)
                .map_err(crate::client::CallError::from)
        }
    }
}
pub use receipt::Receipt;

mod rules_manage {
    use crate::client::CallError;
    use crate::client::Client;
    use jiff::Timestamp;
    use mail_domain::AccountId;
    use mail_domain::*;
    use mail_logic::rules::ListedRule;
    use mail_logic::rules::manage::Draft;
    use mail_logic::rules::manage::*;

    /// What the client calls in `crate::rules::manage`.
    #[derive(Clone, Copy, Debug)]
    pub struct RulesManage<'a>(pub(super) &'a Client);

    impl Client {
        /// `crate::rules::manage`, over this client's store.
        pub fn rules_manage(&self) -> RulesManage<'_> {
            RulesManage(self)
        }
    }

    impl RulesManage<'_> {
        /// `crate::rules::manage::conversations`.
        pub fn conversations(&self, account: AccountId, now: Timestamp) -> usize {
            crate::rules::manage::conversations(self.0.store(), account, now)
        }

        /// `crate::rules::manage::delete`.
        pub fn delete(&self, rule: &Rule) -> Result<(), CallError> {
            crate::rules::manage::delete(self.0.store(), rule)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::rules::manage::labels`.
        pub fn labels(&self, account: AccountId) -> Vec<(String, LabelId)> {
            crate::rules::manage::labels(self.0.store(), account)
        }

        /// `crate::rules::manage::listed`.
        pub fn listed(&self, account: AccountId) -> Result<Vec<ListedRule>, CallError> {
            crate::rules::manage::listed(self.0.store(), account)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::rules::manage::matching`.
        pub fn matching(
            &self,
            account: AccountId,
            filter: Filter,
            now: Timestamp,
        ) -> Result<u64, CallError> {
            crate::rules::manage::matching(self.0.store(), account, filter, now)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::rules::manage::reorder`.
        pub fn reorder(&self, account: AccountId, id: RuleId, step: Step) -> Result<(), CallError> {
            crate::rules::manage::reorder(self.0.store(), account, id, step)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::rules::manage::restore`.
        pub fn restore(&self, rule: &Rule) -> Result<(), CallError> {
            crate::rules::manage::restore(self.0.store(), rule)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::rules::manage::run`.
        pub fn run(
            &self,
            rule: &Rule,
            now: Timestamp,
            report: &(dyn Fn(usize) + Sync),
        ) -> Result<crate::arrival::Arrived, CallError> {
            crate::rules::manage::run(self.0.store(), rule, now, report)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::rules::manage::save`.
        pub fn save(
            &self,
            account: AccountId,
            draft: &Draft,
            zone: &jiff::tz::TimeZone,
        ) -> Result<Rule, crate::client::saved::SaveError> {
            crate::rules::manage::save(self.0.store(), account, draft, zone)
                .map_err(crate::client::saved::SaveError::from)
        }

        /// `crate::rules::manage::switch`.
        pub fn switch(&self, rule: &Rule, state: RuleState) -> Result<(), CallError> {
            crate::rules::manage::switch(self.0.store(), rule, state)
                .map_err(crate::client::CallError::from)
        }
    }
}
pub use rules_manage::RulesManage;

mod smime_certs {
    use crate::client::Client;
    use crate::smime::certs::*;
    use email_crypto::smime::Fingerprint;
    use jiff::Timestamp;
    use mail_domain::*;
    use mail_logic::protection::WithSecret;

    /// What the client calls in `crate::smime::certs`.
    #[derive(Clone, Copy, Debug)]
    pub struct SmimeCerts<'a>(pub(super) &'a Client);

    impl Client {
        /// `crate::smime::certs`, over this client's store.
        pub fn certs(&self) -> SmimeCerts<'_> {
            SmimeCerts(self)
        }
    }

    impl SmimeCerts<'_> {
        /// `crate::smime::certs::delete`.
        pub fn delete(
            &self,
            secrets: &crate::secrets::Vault,
            cert: &SmimeCert,
            with_secret: WithSecret,
        ) -> Result<(), crate::client::protect::SmimeError> {
            crate::smime::certs::delete(self.0.store(), secrets, cert, with_secret)
                .map_err(crate::client::protect::SmimeError::from)
        }

        /// `crate::smime::certs::import`.
        pub fn import(
            &self,
            secrets: &crate::secrets::Vault,
            bytes: &[u8],
            password: &dyn Fn() -> Option<String>,
            now: Timestamp,
        ) -> Result<Vec<Imported>, crate::client::protect::SmimeError> {
            crate::smime::certs::import(self.0.store(), secrets, bytes, password, now)
                .map_err(crate::client::protect::SmimeError::from)
        }

        /// `crate::smime::certs::restore`.
        pub fn restore(&self, cert: &SmimeCert) -> Result<(), crate::client::protect::SmimeError> {
            crate::smime::certs::restore(self.0.store(), cert)
                .map_err(crate::client::protect::SmimeError::from)
        }

        /// `crate::smime::certs::trust`.
        pub fn trust(
            &self,
            fingerprint: Fingerprint,
            trust: KeyTrust,
        ) -> Result<(), crate::client::protect::SmimeError> {
            crate::smime::certs::trust(self.0.store(), fingerprint, trust)
                .map_err(crate::client::protect::SmimeError::from)
        }
    }
}
pub use smime_certs::SmimeCerts;

mod smime {
    use crate::client::Client;
    use crate::protect::Seal;
    use jiff::Timestamp;
    use mail_domain::*;

    /// What the client calls in `crate::smime`.
    #[derive(Clone, Copy, Debug)]
    pub struct Smime<'a>(pub(super) &'a Client);

    impl Client {
        /// `crate::smime`, over this client's store.
        pub fn smime(&self) -> Smime<'_> {
            Smime(self)
        }
    }

    impl Smime<'_> {
        /// `crate::smime::Smime::check`.
        pub fn check(
            &self,
            draft: &Draft,
            identity: &Identity,
            now: Timestamp,
        ) -> Result<(), crate::client::protect::SmimeError> {
            crate::smime::Smime::check(self.0.store(), draft, identity, now)
                .map_err(crate::client::protect::SmimeError::from)
        }

        /// `crate::smime::own_cert`.
        pub fn own_cert(
            &self,
            address: &str,
            now: Timestamp,
        ) -> Result<Option<SmimeCert>, crate::client::protect::SmimeError> {
            crate::smime::own_cert(self.0.store(), address, now)
                .map_err(crate::client::protect::SmimeError::from)
        }
    }
}
pub use smime::Smime;

mod snooze {
    use crate::client::CallError;
    use crate::client::Client;
    use jiff::Timestamp;
    use mail_domain::*;

    /// What the client calls in `crate::snooze`.
    #[derive(Clone, Copy, Debug)]
    pub struct Snooze<'a>(pub(super) &'a Client);

    impl Client {
        /// `crate::snooze`, over this client's store.
        pub fn snooze(&self) -> Snooze<'_> {
            Snooze(self)
        }
    }

    impl Snooze<'_> {
        /// `crate::snooze::pin`.
        pub fn pin(&self, thread: ThreadId, now: Timestamp) -> Result<bool, CallError> {
            crate::snooze::pin(self.0.store(), thread, now).map_err(crate::client::CallError::from)
        }
    }
}
pub use snooze::Snooze;

mod sync {
    use crate::client::Client;
    use mail_domain::AccountId;

    /// What the client calls in `crate::sync`.
    #[derive(Clone, Copy, Debug)]
    pub struct Sync<'a>(pub(super) &'a Client);

    impl Client {
        /// `crate::sync`, over this client's store.
        pub fn sync(&self) -> Sync<'_> {
            Sync(self)
        }
    }

    impl Sync<'_> {
        /// `crate::sync::local_accounts`.
        pub fn local_accounts(&self) -> Vec<AccountId> {
            crate::sync::local_accounts(self.0.store())
        }
    }
}
pub use sync::Sync;

mod template {
    use crate::client::CallError;
    use crate::client::Client;
    use jiff::Timestamp;
    use mail_domain::*;

    /// What the client calls in `crate::template`.
    #[derive(Clone, Copy, Debug)]
    pub struct Templates<'a>(pub(super) &'a Client);

    impl Client {
        /// `crate::template`, over this client's store.
        pub fn template(&self) -> Templates<'_> {
            Templates(self)
        }
    }

    impl Templates<'_> {
        /// `crate::template::all`.
        pub fn all(&self) -> Result<Vec<(String, Template)>, CallError> {
            crate::template::all(self.0.store()).map_err(crate::client::CallError::from)
        }

        /// `crate::template::delete`.
        pub fn delete(&self, template: TemplateId) -> Result<String, CallError> {
            crate::template::delete(self.0.store(), template)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::template::save`.
        pub fn save(
            &self,
            draft: DraftId,
            name: &str,
            now: Timestamp,
        ) -> Result<Template, CallError> {
            crate::template::save(self.0.store(), draft, name, now)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::template::start`.
        pub fn start(
            &self,
            template: TemplateId,
            to: &[Address],
            now: Timestamp,
        ) -> Result<Draft, CallError> {
            crate::template::start(self.0.store(), template, to, now)
                .map_err(crate::client::CallError::from)
        }
    }
}
pub use template::Templates;

mod transfer {
    use crate::client::CallError;
    use crate::client::Client;
    use crate::client::files::Source;
    use jiff::Timestamp;
    use mail_domain::AccountId;
    use mail_logic::transfer::{Destination, Imported, Upload};

    /// What the client calls in `crate::transfer`.
    #[derive(Clone, Copy, Debug)]
    pub struct Transfer<'a>(pub(super) &'a Client);

    impl Client {
        /// `crate::transfer`, over this client's store.
        pub fn transfer(&self) -> Transfer<'_> {
            Transfer(self)
        }
    }

    impl Transfer<'_> {
        /// `crate::transfer::import_into`.
        pub fn import_into(
            &self,
            source: &Source,
            into: &Destination,
            now: Timestamp,
            progress: &mut dyn FnMut(&Imported),
        ) -> Result<(Imported, Option<AccountId>), CallError> {
            let accounts = self.0.net().roster()?;
            crate::transfer::import_into(self.0.store(), &accounts, &source.0, into, now, progress)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::transfer::selection_size`.
        pub fn selection_size(&self, query: &str, now: Timestamp) -> Result<usize, CallError> {
            crate::transfer::selection_size(self.0.store(), query, now)
                .map_err(crate::client::CallError::from)
        }

        /// `crate::transfer::upload_folders`.
        pub fn upload_folders(&self) -> Vec<Upload> {
            crate::transfer::upload_folders(self.0.store())
        }
    }
}
pub use transfer::Transfer;

mod more;
pub use more::*;
