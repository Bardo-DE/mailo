//! Changing a JMAP account.
//!
//! Flags, filing, moving to a folder, copying, labels and keywords are `Email/set` patches; an
//! upload is `Email/import`; a send is an import and an `EmailSubmission/set` together; folder
//! work is `Mailbox/set`; the copies of drafts in Drafts are [`super::drafts`]'s. Destroying an
//! email is done only
//! for one the user deleted forever from Trash or Junk, and is checked against the server's own
//! view before it is asked for.
//!
//! `Email/set` answers for each email apart (RFC 8620 §5.3), so one refused does not mean the
//! others were not changed.

use super::{Client, Jmap, at, email_ids};
use crate::{Action, Answer, Did, Drafts, Error, Got, Letter, Remote, Submit};
use mail_domain::{
    DeliveryReport, FolderWork, JmapEmailId, JmapMailboxId, MailboxRole, RemoteRef, SystemFlag,
};
use mail_proto::jmap::{
    self, CORE, Dsn, EmailSummary, Filed, Identity, Ids, MAIL, Mailboxes, MethodError, SUBMISSION,
    SetResult, Submission,
};
use mail_proto::{ProtoError, Refusal};
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

type Patch = Map<String, Value>;

impl Jmap {
    /// `mailboxes`, or the list read again if it lacks any of `paths`.
    ///
    /// A label or folder made here a moment ago is a mailbox the queue created just before, and
    /// the list held here predates it: look again before refusing.
    async fn mailboxes_with(
        &self,
        client: &Client,
        paths: &[String],
        mailboxes: Mailboxes,
    ) -> Result<Mailboxes, Error> {
        if paths
            .iter()
            .all(|path| mailboxes.id_for_path(path).is_some())
        {
            return Ok(mailboxes);
        }
        *self.mailboxes.lock().await = None;
        self.current_mailboxes(client).await
    }

    /// `mailboxes`, with one made for each of `labels` that has none. A label here is a mailbox
    /// there, and one the person made is not on the server until something wears it.
    async fn labelled(
        &self,
        client: &Client,
        labels: &[String],
        mut mailboxes: Mailboxes,
    ) -> Result<Mailboxes, Error> {
        for label in labels {
            for path in jmap::lineage(label) {
                if mailboxes.id_for_path(&path).is_some() {
                    continue;
                }
                self.refolder(client, &FolderWork::Create { path }, &mailboxes)
                    .await?;
                mailboxes = self.current_mailboxes(client).await?;
            }
        }
        Ok(mailboxes)
    }

    /// `mailboxes`, with an Archive made for mail filed there on a server that has none: an
    /// email must be in some mailbox, so it cannot only leave the inbox.
    async fn with_archive(
        &self,
        client: &Client,
        role: MailboxRole,
        mailboxes: Mailboxes,
    ) -> Result<Mailboxes, Error> {
        if role != MailboxRole::Archive || mailboxes.id_for_role(role).is_some() {
            return Ok(mailboxes);
        }
        self.set_mailboxes(client, jmap::make_archive(&mailboxes))
            .await?;
        self.current_mailboxes(client).await
    }

    /// Change the mailboxes themselves; the next use lists them again.
    async fn refolder(
        &self,
        client: &Client,
        work: &FolderWork,
        mailboxes: &Mailboxes,
    ) -> Result<(), Error> {
        self.set_mailboxes(client, jmap::folder_work(work, mailboxes)?)
            .await
    }

    async fn set_mailboxes(&self, client: &Client, args: Patch) -> Result<(), Error> {
        let call = jmap::mailbox_set(&client.session.account, args, "f");
        let responses = client.call(&[CORE, MAIL], &[call]).await?;
        let result = SetResult::parse(responses.answer("f", "Mailbox/set")?)?;
        if let Some(e) = result.first_refusal("changing the folder") {
            return Err(e.into());
        }
        *self.mailboxes.lock().await = None;
        Ok(())
    }

    async fn act(&self, action: Action, did: &mut Vec<Did>) -> Result<(), Error> {
        let client = self.session().await?;
        let mailboxes = self.known_mailboxes(&client).await?;
        let (remotes, patch) = match action {
            Action::Flags {
                remotes,
                read,
                star,
            } => (remotes, jmap::flags_patch(read, star)),
            Action::Hue { remotes, hue } => (remotes, jmap::flag_patch(hue)),
            Action::Keyword {
                remotes,
                keyword,
                membership,
            } => (remotes, jmap::keyword_patch(keyword, membership)),
            Action::Role { remotes, role } => {
                let mailboxes = self.with_archive(&client, role, mailboxes).await?;
                (remotes, jmap::filing_patch(role, &mailboxes)?)
            }
            Action::Labels {
                remotes,
                add,
                remove,
            } => {
                let mailboxes = self.mailboxes_with(&client, &add, mailboxes).await?;
                let mailboxes = self.labelled(&client, &add, mailboxes).await?;
                (remotes, jmap::labels_patch(&add, &remove, &mailboxes)?)
            }
            Action::File { remotes, folder } => {
                let into = std::slice::from_ref(&folder);
                let mailboxes = self.mailboxes_with(&client, into, mailboxes).await?;
                (remotes, jmap::file_patch(&folder, &mailboxes)?)
            }
            // A copy within one account is the same email in one more mailbox: that mailbox
            // added to its `mailboxIds`, and none taken away.
            Action::Copy { remotes, folder } => {
                let add = [folder];
                let mailboxes = self.mailboxes_with(&client, &add, mailboxes).await?;
                (remotes, jmap::labels_patch(&add, &[], &mailboxes)?)
            }
            Action::Expunge { remotes } => {
                let doomed = self.in_trash_only(&client, &mailboxes, &remotes).await?;
                return self.set(&client, Vec::new(), doomed, did).await;
            }
            Action::Destroy { remotes } => {
                let doomed = self.destroyable(&client, &mailboxes, &remotes).await?;
                return self.set(&client, Vec::new(), doomed, did).await;
            }
            Action::Append {
                folder,
                flags,
                date,
                raw,
            } => {
                let target = mailboxes.id_for_path(&folder).ok_or_else(|| {
                    permanent(format!("the server has no mailbox called {folder:?}"))
                })?;
                let blob = client.upload(raw).await?;
                let keywords: Vec<&str> = flags.iter().map(keyword_of).collect();
                let account = &client.session.account;
                let call = jmap::email_import(account, &blob, target, &keywords, date, "i");
                let made = imported(&client, call, "uploading the message").await?;
                did.push(Did::Kept(made));
                return Ok(());
            }
            Action::DropDraft { folder, message_id } => {
                return self
                    .drop_drafts(&client, &mailboxes, &folder, &message_id, did)
                    .await;
            }
            Action::Folder(work) => {
                return self.refolder(&client, &work, &mailboxes).await;
            }
        };
        let update = email_ids(&remotes)
            .into_iter()
            .map(|id| (id, patch.clone()))
            .collect();
        self.set(&client, update, Vec::new(), did).await
    }

    /// One `Email/set`: `did` has every email changed or already gone, and it succeeds when that
    /// is all of them.
    pub(super) async fn set(
        &self,
        client: &Client,
        update: Vec<(JmapEmailId, Patch)>,
        destroy: Vec<JmapEmailId>,
        did: &mut Vec<Did>,
    ) -> Result<(), Error> {
        if update.is_empty() && destroy.is_empty() {
            return Ok(());
        }
        let asked: Vec<JmapEmailId> = update
            .iter()
            .map(|(id, _)| id)
            .chain(&destroy)
            .cloned()
            .collect();
        let call = jmap::email_set(&client.session.account, update, destroy, "s");
        let responses = client.call(&[CORE, MAIL], &[call]).await?;
        let result = SetResult::parse(responses.answer("s", "Email/set")?)?;
        let done = |id: &JmapEmailId| {
            let id = id.as_str();
            result
                .updated
                .iter()
                .chain(&result.destroyed)
                .any(|d| d == id)
                || result.refused.iter().any(|(r, e)| r == id && e.not_found())
        };
        did.extend(
            asked
                .iter()
                .filter(|id| done(id))
                .map(|id| Did::Changed(at(id))),
        );
        match result.first_refusal("changing the message") {
            Some(e) => Err(e.into()),
            None => Ok(()),
        }
    }

    /// Where the server holds each of `ids` now.
    async fn filed(&self, client: &Client, ids: Ids) -> Result<Vec<EmailSummary>, Error> {
        let call = jmap::email_get(&client.session.account, ids, &["id", "mailboxIds"], "t");
        let responses = client.call(&[CORE, MAIL], &[call]).await?;
        Ok(EmailSummary::parse_list(
            responses.answer("t", "Email/get")?,
        )?)
    }

    /// Which of `remotes` the server holds in the Trash and nowhere else.
    ///
    /// An email that is also in the inbox or under a label is not the user's rubbish, whatever
    /// this client last believed.
    async fn in_trash_only(
        &self,
        client: &Client,
        mailboxes: &Mailboxes,
        remotes: &[RemoteRef],
    ) -> Result<Vec<JmapEmailId>, Error> {
        let ids = email_ids(remotes);
        let Some(trash) = mailboxes.id_for_role(MailboxRole::Trash) else {
            return Ok(Vec::new());
        };
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let found = self.filed(client, Ids::Listed(ids)).await?;
        let sent = mailboxes.id_for_role(MailboxRole::Sent);
        Ok(found
            .into_iter()
            .filter(|e| binned(e, &[trash], sent))
            .map(|e| e.id)
            .collect())
    }

    /// The ids of `remotes`, when the server holds every one of them in Trash or Junk and
    /// filed nowhere else ([`binned`]): what "Delete forever" may destroy with `Email/set`
    /// (RFC 8621 §4.6).
    ///
    /// All or none. An email another client has since filed anywhere else is not rubbish any
    /// more, and destroying the rest while refusing it would leave that one gone here and kept
    /// there; refused whole, the deletion is undone and the next sync shows each where it is.
    /// An id the server no longer has is already what was asked for, and is left out.
    async fn destroyable(
        &self,
        client: &Client,
        mailboxes: &Mailboxes,
        remotes: &[RemoteRef],
    ) -> Result<Vec<JmapEmailId>, Error> {
        let bins: Vec<&JmapMailboxId> = [MailboxRole::Trash, MailboxRole::Spam]
            .into_iter()
            .filter_map(|role| mailboxes.id_for_role(role))
            .collect();
        let ids = email_ids(remotes);
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let found = self.filed(client, Ids::Listed(ids)).await?;
        let sent = mailboxes.id_for_role(MailboxRole::Sent);
        if let Some(kept) = found.iter().find(|e| !binned(e, &bins, sent)) {
            return Err(permanent(format!(
                "email {} is no longer only in Trash or Junk on the server, so nothing was \
                 deleted",
                kept.id
            )));
        }
        Ok(found.into_iter().map(|e| e.id).collect())
    }

    /// Destroy every copy of the draft whose `Message-ID` is `message_id` in the Drafts mailbox
    /// at `folder`.
    ///
    /// Only an email with `$draft`, in Drafts and nowhere else, is destroyed: one another client
    /// has since filed anywhere else is not a draft any more, and one without the keyword is not
    /// a copy at all. The sent message itself carries the same `Message-ID`, and on a server with
    /// no Sent mailbox it is kept in Drafts: destroying it would take the only copy of what was
    /// sent. A Drafts mailbox gone since this was queued leaves nothing to remove.
    async fn drop_drafts(
        &self,
        client: &Client,
        mailboxes: &Mailboxes,
        folder: &str,
        message_id: &str,
        did: &mut Vec<Did>,
    ) -> Result<(), Error> {
        let Some(drafts) = mailboxes.id_for_path(folder) else {
            return Ok(());
        };
        if mailboxes.id_for_role(MailboxRole::Drafts) != Some(drafts) {
            return Err(permanent(format!(
                "{folder:?} is not the server's Drafts mailbox, so nothing was removed from it"
            )));
        }
        let account = &client.session.account;
        let calls = [
            jmap::draft_query(account, drafts, message_id, "q"),
            jmap::email_get(
                account,
                Ids::ResultOf {
                    call: "q".to_owned(),
                    name: "Email/query",
                    path: "/ids",
                },
                &["id", "mailboxIds", "keywords"],
                "g",
            ),
        ];
        let responses = client.call(&[CORE, MAIL], &calls).await?;
        let found: Vec<JmapEmailId> =
            EmailSummary::parse_list(responses.answer("g", "Email/get")?)?
                .into_iter()
                .filter(|e| is_draft(e, drafts))
                .map(|e| e.id)
                .collect();
        self.set(client, Vec::new(), found, did).await
    }

    /// Send one message: upload it, import it into Drafts, submit it. Answers where it is.
    async fn send(&self, letter: Letter) -> Result<RemoteRef, Error> {
        let Letter {
            raw,
            mail_from,
            rcpt_to,
            delivery,
        } = letter;
        let client = self.session().await?;
        let mailboxes = self.known_mailboxes(&client).await?;
        if client.session.submission == Submission::Absent {
            return Err(ProtoError::Unsupported(
                "this JMAP account may not send (no urn:ietf:params:jmap:submission)".to_owned(),
            )
            .into());
        }
        let identities = self.identities(&client).await?;
        let identity = jmap::choose_identity(&identities, &mail_from).ok_or_else(|| {
            permanent(format!(
                "the server lists no identity for {mail_from}, so it would refuse to send as it"
            ))
        })?;
        let blob = client.upload(raw).await?;
        let filed = Filed {
            drafts: mailboxes.id_for_role(MailboxRole::Drafts).cloned(),
            sent: mailboxes.id_for_role(MailboxRole::Sent).cloned(),
        };
        let calls = jmap::submission(
            &client.session.account,
            &blob,
            identity,
            &mail_from,
            &rcpt_to,
            &filed,
            // A server that did not list DSN is not asked for it: it may refuse the whole send.
            match client.session.dsn {
                Dsn::Offered => delivery,
                Dsn::Absent => DeliveryReport::Unrequested,
            },
        )?;
        let responses = client
            .call(&[CORE, MAIL, SUBMISSION], &calls)
            .await
            .map_err(Error::after_handing_over)?;
        // "Some, but not all, expected changes described by the method occurred" (RFC 8620
        // §3.6.2): of a submission, that it may be on its way.
        if let Err(MethodError::Refused { kind, .. }) =
            responses.answer("send", "EmailSubmission/set")
            && kind == "serverPartialFail"
        {
            return Err(Error::Unanswered);
        }
        let sent = jmap::submitted(&responses).map_err(|e| Error::from(e).after_handing_over())?;
        Ok(at(&sent.email_id))
    }

    /// The identities this account may send as, asked for once.
    async fn identities(&self, client: &Client) -> Result<Vec<Identity>, Error> {
        let mut held = self.identities.lock().await;
        if let Some(known) = &*held {
            return Ok(known.clone());
        }
        let call = jmap::identity_get(&client.session.account, "i");
        let responses = client.call(&[CORE, SUBMISSION], &[call]).await?;
        let identities = Identity::parse_list(responses.answer("i", "Identity/get")?)?;
        *held = Some(identities.clone());
        Ok(identities)
    }
}

impl Remote for Jmap {
    fn drafts(&self) -> Option<&dyn Drafts> {
        Some(self)
    }

    /// Each action is one request that changes anything, so there is nowhere to stop it part way:
    /// `cancel` is looked at before it.
    fn carry_out<'a>(
        &'a self,
        action: Action,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Got<Did>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Got::none(Error::Cancelled);
            }
            let mut got = Vec::new();
            let end = self.act(action, &mut got).await;
            Got {
                got,
                end: self.noted(end).await,
            }
        })
    }
}

impl Submit for Jmap {
    fn submit<'a>(
        &'a self,
        letter: Letter,
        cancel: &'a CancellationToken,
    ) -> Answer<'a, Result<Option<RemoteRef>, Error>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            let sent = self.send(letter).await;
            self.noted(sent).await.map(Some)
        })
    }
}

/// Whether `email` has `$draft` and is in the Drafts mailbox `drafts` alone.
pub(super) fn is_draft(email: &EmailSummary, drafts: &JmapMailboxId) -> bool {
    email
        .keywords
        .iter()
        .any(|k| k.eq_ignore_ascii_case("$draft"))
        && only_in(email, &[drafts])
}

/// Run one `Email/import`, answering where the message went if the server said.
pub(super) async fn imported(
    client: &Client,
    call: jmap::Call,
    what: &str,
) -> Result<Option<RemoteRef>, Error> {
    let responses = client.call(&[CORE, MAIL], &[call]).await?;
    let result = SetResult::parse(responses.answer("i", "Email/import")?)?;
    if let Some(e) = result.first_refusal(what) {
        return Err(e.into());
    }
    Ok(result
        .created
        .iter()
        .find_map(|(_, v)| v.get("id").and_then(Value::as_str))
        .map(|id| at(&JmapEmailId::from(id))))
}

/// Whether `email` is in one of `bins` and filed nowhere else. Sent beside a bin is not a
/// filing: it records that the message was sent, and a sent message moved to the bin may keep it.
fn binned(email: &EmailSummary, bins: &[&JmapMailboxId], sent: Option<&JmapMailboxId>) -> bool {
    email.mailbox_ids.iter().any(|m| bins.contains(&m))
        && email
            .mailbox_ids
            .iter()
            .all(|m| bins.contains(&m) || Some(m) == sent)
}

/// Whether `email` is in some of `mailboxes` and no other.
fn only_in(email: &EmailSummary, mailboxes: &[&JmapMailboxId]) -> bool {
    !email.mailbox_ids.is_empty() && email.mailbox_ids.iter().all(|m| mailboxes.contains(&m))
}

pub(super) fn permanent(text: String) -> Error {
    Error::Proto(ProtoError::Refused {
        kind: Refusal::Permanent,
        text,
    })
}

/// The JMAP keyword for an IMAP system flag (RFC 8621 §4.1.1).
fn keyword_of(flag: &SystemFlag) -> &'static str {
    match flag {
        SystemFlag::Seen => "$seen",
        SystemFlag::Answered => "$answered",
        SystemFlag::Flagged => "$flagged",
        SystemFlag::Draft => "$draft",
    }
}
