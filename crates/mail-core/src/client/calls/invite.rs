//! What the client calls in `crate::invite`, over its store (file `invite`).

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
    pub async fn answer(
        &self,
        message: MessageId,
        attendance: Attendance,
        comment: Option<&str>,
        now: Timestamp,
    ) -> Result<Answered, CallError> {
        crate::invite::answer(self.0.store(), message, attendance, comment, now).await
            .map_err(crate::client::CallError::from)
    }

    /// `crate::invite::export`.
    pub async fn export(&self, message: MessageId) -> Result<Vec<u8>, CallError> {
        crate::invite::export(self.0.store(), message).await.map_err(crate::client::CallError::from)
    }

    /// The event of `message`'s invitation as Add to Calendar puts it in a calendar: with the
    /// answer the reader gave it, when that answer is to this version of it. Times are
    /// written in `zone`.
    pub async fn event_to_add(
        &self,
        message: MessageId,
        zone: &jiff::tz::TimeZone,
    ) -> Result<account_calendar::Event, CallError> {
        let store = self.0.store();
        let answered = match state(store, &store.message(message).map_err(CallError::from)?).await
            .map_err(CallError::from)?
        {
            InviteState::Shown { invite, answered } => answered
                .filter(|answer| answer.sequence >= invite.sequence)
                .map(|answer| answer.attendance),
            _ => None,
        };
        event_of(store, message, answered, zone).await.map_err(CallError::from)
    }

    /// `crate::invite::event_of`, as `message`'s invitation reads once `attendance` is
    /// the answer.
    pub async fn event_answered(
        &self,
        message: MessageId,
        attendance: Attendance,
        zone: &jiff::tz::TimeZone,
    ) -> Result<account_calendar::Event, CallError> {
        event_of(self.0.store(), message, Some(attendance), zone).await.map_err(CallError::from)
    }

    /// The `UID` of the event `message` cancels: `NoInvitation` when it cancels none.
    pub async fn cancelled_uid(&self, message: MessageId) -> Result<String, CallError> {
        let store = self.0.store();
        match state(store, &store.message(message).map_err(CallError::from)?).await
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
    pub async fn propose(
        &self,
        message: MessageId,
        start: Timestamp,
        comment: Option<&str>,
        now: Timestamp,
    ) -> Result<Proposed, CallError> {
        crate::invite::propose(self.0.store(), message, start, comment, now).await
            .map_err(CallError::from)
    }
}
