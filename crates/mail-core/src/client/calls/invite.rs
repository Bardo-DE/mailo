//! What the client calls in `crate::invite`, over its store (file `invite`).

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
        let comment = comment.map(str::to_owned);
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                let answered =
                    crate::invite::answer(&mut write, message, attendance, comment.as_deref(), now)
                        .await?;
                write.commit().await?;
                Ok(answered)
            })
            .await
    }

    /// `crate::invite::export`.
    pub async fn export(&self, message: MessageId) -> Result<Vec<u8>, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(crate::invite::export(&mut read, message).await?)
            })
            .await
    }

    /// The event of `message`'s invitation as Add to Calendar puts it in a calendar: with the
    /// answer the reader gave it, when that answer is to this version of it. Times are
    /// written in `zone`.
    pub async fn event_to_add(
        &self,
        message: MessageId,
        zone: &jiff::tz::TimeZone,
    ) -> Result<mail_domain::calendar::Event, CallError> {
        let zone = zone.clone();
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                let original = crate::compose::message_of(&mut read, message).await?;
                let answered = match state(&mut read, &original).await? {
                    InviteState::Shown { invite, answered } => answered
                        .filter(|answer| answer.sequence >= invite.sequence)
                        .map(|answer| answer.attendance),
                    _ => None,
                };
                Ok(event_of(&mut read, message, answered, &zone).await?)
            })
            .await
    }

    /// `crate::invite::event_of`, as `message`'s invitation reads once `attendance` is
    /// the answer.
    pub async fn event_answered(
        &self,
        message: MessageId,
        attendance: Attendance,
        zone: &jiff::tz::TimeZone,
    ) -> Result<mail_domain::calendar::Event, CallError> {
        let zone = zone.clone();
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                Ok(event_of(&mut read, message, Some(attendance), &zone).await?)
            })
            .await
    }

    /// The `UID` of the event `message` cancels: `NoInvitation` when it cancels none.
    pub async fn cancelled_uid(&self, message: MessageId) -> Result<String, CallError> {
        self.0
            .on_runtime(async move |client| {
                let mut read = client.store().read().await?;
                let original = crate::compose::message_of(&mut read, message).await?;
                match state(&mut read, &original).await? {
                    InviteState::Shown { invite, .. }
                        if invite.kind == mail_domain::pim::Kind::Cancelled =>
                    {
                        Ok(invite.uid)
                    }
                    _ => Err(CoreError::from(InviteError::NoInvitation).into()),
                }
            })
            .await
    }

    /// `crate::invite::propose`.
    pub async fn propose(
        &self,
        message: MessageId,
        start: Timestamp,
        comment: Option<&str>,
        now: Timestamp,
    ) -> Result<Proposed, CallError> {
        let comment = comment.map(str::to_owned);
        self.0
            .on_runtime(async move |client| {
                let mut write = client.store().write().await?;
                let proposed =
                    crate::invite::propose(&mut write, message, start, comment.as_deref(), now)
                        .await?;
                write.commit().await?;
                Ok(proposed)
            })
            .await
    }
}
