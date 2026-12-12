//! Draining the outbox to a JMAP server: the same operations, in the same order, with the same
//! settle and undo rules as [`crate::runtime::AccountEngine::drain_outbox`].
//!
//! Each operation is one request. Flags, filing, moving to a folder, copying, labels and keywords
//! are `Email/set` patches; an upload is `Email/import`; a send is an import and an
//! `EmailSubmission/set` together; folder work is `Mailbox/set`; a draft's copy in Drafts is an
//! `Email/query` for the copies already there, an import and an `Email/set` destroying those
//! found. Destroying an email is done for one reason only — the user deleted it forever from
//! Trash or Junk — and is checked against the server's own view before it is asked for.

use super::{Client, JmapEngine, email_ids};
use crate::net::NetError;
use crate::runtime::sending::{self, Login, Outcome, Then};
use crate::runtime::{Logged, RuntimeError, SyncReport};
use jiff::Timestamp;
use mail_domain::{
    BlobHash, DeliveryReport, JmapEmailId, JmapMailboxId, MailboxRef, MailboxRole, OutboxId,
    ProtoOp, RemoteRef, SendState, SystemFlag,
};
use mail_proto::jmap::{
    self, CORE, Dsn, EmailSummary, Filed, Identity, Ids, MAIL, Mailboxes, SUBMISSION, SetResult,
    Submission,
};
use mail_proto::{ProtoError, ProtoOutcome, Refusal};
use mail_logic::dispatch::Dispatch;
use mail_store::outbox::{self, Settle};
use mail_store::remote;
use serde_json::{Map, Value};
use std::collections::HashMap;

/// One message to submit: the frozen bytes, the envelope, whether a delivery report is asked
/// for, and when it leaves (stamped into its `Date`).
struct Sending<'a> {
    raw: BlobHash,
    mail_from: &'a str,
    rcpt_to: &'a [String],
    delivery: DeliveryReport,
    leaving: Option<Timestamp>,
}

impl JmapEngine {
    /// Drain the outbox into `report`, stopping at the first failure so nothing overtakes it.
    pub(super) async fn drain_into(
        &mut self,
        now: Timestamp,
        report: &mut SyncReport,
    ) -> Result<(), RuntimeError> {
        let due = {
            let mut read = self.store.read().await?;
            outbox::due(&mut read, &self.account, now).await?
        };
        for entry in due {
            let id = entry.id;
            // Addressed as it is reached, as `AccountEngine::drain_outbox` does. A JMAP id does
            // not change when an email moves, so this finds the same one; it matters only for a
            // message this client no longer holds, or holds at no address.
            let op = match self.addressed(id).await? {
                Dispatch::Send(op) => op,
                Dispatch::Wait => continue,
                Dispatch::Moot => {
                    crate::runtime::pass::settle(&self.store, &self.account, id, Settle::Ok, now)
                        .await?;
                    continue;
                }
                // Not reached: only an IMAP move leaves a message with no address. Refused all
                // the same, as `AccountEngine::drain_outbox` refuses it, rather than kept for good.
                Dispatch::Lost(reason) => {
                    crate::runtime::pass::given_up(
                        &self.store,
                        &self.account,
                        id,
                        reason,
                        now,
                        report,
                    )
                    .await?;
                    continue;
                }
            };
            let entry = outbox::Entry { op, ..entry };
            let draft = match &entry.op {
                ProtoOp::Submit { draft, .. } => Some(*draft),
                _ => None,
            };
            let mut upload = match &entry.op {
                ProtoOp::Append {
                    mailbox,
                    flags,
                    raw,
                    ..
                } => Some((mailbox.clone(), flags.clone(), *raw)),
                _ => None,
            };
            if let Some(draft) = draft {
                self.mark_draft(draft, SendState::Sending, now).await;
            }
            let attempted = entry.op.clone();
            let mut accepted = None;
            let settled = match self.run(entry.op, draft.map(|_| now)).await {
                Ok(outcome) => {
                    accepted = Some(outcome);
                    sending::settle(&attempted, Login::Shared, Outcome::Accepted, now)
                }
                Err(e) => {
                    self.forget_if_stale(&e);
                    sending::settle(
                        &attempted,
                        Login::Shared,
                        // A JMAP operation is one request: nothing is done in part.
                        Outcome::Refused {
                            error: &e,
                            done: Vec::new(),
                            said: String::new(),
                        },
                        now,
                    )
                }
            };
            if let Some(heard) = &settled.heard {
                report.saw(heard);
            }
            report.needs_attention.extend(settled.notes.iter().cloned());
            for step in &settled.then {
                match step {
                    Then::SettleRow(row) => {
                        crate::runtime::pass::settle(
                            &self.store,
                            &self.account,
                            id,
                            row.clone(),
                            now,
                        )
                        .await?;
                    }
                    Then::KeepUpload => {
                        if let (
                            Some(upload),
                            Some(ProtoOutcome::Appended {
                                remote: Some(remote),
                            }),
                        ) = (upload.take(), accepted.take())
                        {
                            report.appended += 1;
                            if let Err(e) = self.keep_appended(upload, remote, now).await {
                                report.needs_attention.push(format!(
                                    "uploaded, but not kept here until the next sync: {e}"
                                ));
                            }
                        }
                    }
                    // The server files the copy of what it sends, and a sync reads it back.
                    Then::KeepSentCopy => {}
                    Then::Mark(draft, mark) => {
                        self.mark_draft(*draft, mark.clone().state(None), now).await;
                    }
                    Then::DropDraftCopies(draft) => {
                        // Its copy in Drafts goes, at the next drain. Sent whatever becomes of it.
                        if let Err(e) = self.drop_draft_copies(*draft, now).await {
                            report.needs_attention.push(format!(
                                "sent, but its draft may still be in Drafts on the server: {e}"
                            ));
                        }
                    }
                }
            }
            report.submitted += usize::from(settled.submitted);
            report.outbox_settled += usize::from(settled.settled);
            if settled.halt {
                break;
            }
        }
        let mut read = self.store.read().await?;
        report.still_queued = outbox::due(
            &mut read,
            &self.account,
            now + jiff::SignedDuration::from_hours(24 * 365),
        )
        .await
        .or_log("the entries still queued could not be counted")
        .map_or(0, |due| due.len());
        Ok(())
    }

    /// What entry `id` asks of the server now, pointed at where its messages are.
    async fn addressed(&self, id: OutboxId) -> Result<Dispatch, RuntimeError> {
        let mut read = self.store.read().await?;
        let scope = outbox::dispatch_scope(&mut read, id).await?;
        let places = crate::read::each(scope, async |message| {
            remote::place_of(&mut read, message)
                .await
                .map(|place| (message, place))
        })
        .await
        .into_iter()
        .collect::<Result<HashMap<_, _>, _>>()?;
        Ok(outbox::dispatch(&mut read, id, &outbox::places_of(&places)).await?)
    }

    async fn mark_draft(&self, draft: mail_domain::DraftId, state: SendState, now: Timestamp) {
        crate::runtime::sending::mark_draft(&self.store, draft, state, now).await;
    }

    /// The bytes of the blob `raw`, from a snapshot of their own.
    async fn bytes_of(&self, raw: BlobHash) -> Result<Vec<u8>, RuntimeError> {
        let mut read = self.store.read().await?;
        Ok(crate::compose::bytes_of(&mut read, &raw).await?)
    }

    /// Queue the removal of a sent draft's copies from the server's Drafts mailbox
    /// ([`crate::runtime::server_drafts`]), where the server has one.
    async fn drop_draft_copies(
        &self,
        draft: mail_domain::DraftId,
        now: Timestamp,
    ) -> Result<(), RuntimeError> {
        let Some(path) = self.mailboxes.as_ref().and_then(|m| {
            m.id_for_role(MailboxRole::Drafts)
                .and_then(|drafts| m.path(drafts))
        }) else {
            return Ok(());
        };
        let mut write = self.store.write().await?;
        let Some(draft) = crate::read::draft(&mut write, draft).await? else {
            // Deleted while it was on its way: nothing here names its copies any more.
            return Ok(());
        };
        let mailbox = MailboxRef {
            account: self.account.clone(),
            path,
        };
        crate::runtime::server_drafts::queue_drop(&mut write, &draft, mailbox, now).await?;
        write.commit().await?;
        Ok(())
    }

    /// Keep a message this client just uploaded, at the id the server gave it.
    async fn keep_appended(
        &self,
        (mailbox, flags, raw): (MailboxRef, Vec<SystemFlag>, BlobHash),
        remote: RemoteRef,
        now: Timestamp,
    ) -> Result<(), RuntimeError> {
        let bytes = self.bytes_of(raw).await?;
        let role = self
            .mailboxes
            .as_ref()
            .map_or(MailboxRole::Archive, |m| m.roles().filed_as(&mailbox.path));
        crate::runtime::assemble::appended(
            &self.store,
            self.account.clone(),
            crate::runtime::assemble::Destination {
                mailbox: self.mailbox(),
                role,
            },
            remote,
            bytes,
            &flags,
            now,
        )
        .await?;
        Ok(())
    }

    /// `mailboxes`, or the list read again if it lacks any of `paths`.
    ///
    /// A label or folder made here a moment ago is a mailbox the queue created just before, and
    /// the list this engine holds predates it: look again before refusing.
    async fn mailboxes_with(
        &mut self,
        paths: &[String],
        mailboxes: Mailboxes,
    ) -> Result<Mailboxes, RuntimeError> {
        if paths
            .iter()
            .all(|path| mailboxes.id_for_path(path).is_some())
        {
            return Ok(mailboxes);
        }
        self.mailboxes = None;
        self.refresh_mailboxes(self.clock.now()).await
    }

    /// Do one operation. `leaving` is when a submission leaves, stamped into its `Date`.
    async fn run(
        &mut self,
        op: ProtoOp,
        leaving: Option<Timestamp>,
    ) -> Result<ProtoOutcome, RuntimeError> {
        let client = self.client().await?.clone();
        let mailboxes = match &self.mailboxes {
            Some(m) => m.clone(),
            None => self.refresh_mailboxes(self.clock.now()).await?,
        };
        let account = client.session.account.clone();
        let patch_each = |remotes: &[RemoteRef], patch: Map<String, Value>| {
            email_ids(remotes)
                .into_iter()
                .map(|id| (id, patch.clone()))
                .collect::<Vec<_>>()
        };
        match op {
            ProtoOp::SetFlags {
                remotes,
                read,
                star,
            } => {
                let update = patch_each(&remotes, jmap::flags_patch(read, star));
                self.set(&client, update, Vec::new()).await
            }
            ProtoOp::SetFlag { remotes, hue } => {
                let update = patch_each(&remotes, jmap::flag_patch(hue));
                self.set(&client, update, Vec::new()).await
            }
            ProtoOp::SetMailbox { remotes, role } => {
                let update = patch_each(&remotes, jmap::filing_patch(role, &mailboxes)?);
                self.set(&client, update, Vec::new()).await
            }
            ProtoOp::SetLabels {
                remotes,
                add,
                remove,
            } => {
                let mailboxes = self.mailboxes_with(&add, mailboxes).await?;
                let update = patch_each(&remotes, jmap::labels_patch(&add, &remove, &mailboxes)?);
                self.set(&client, update, Vec::new()).await
            }
            ProtoOp::File { remotes, folder } => {
                let mailboxes = self
                    .mailboxes_with(std::slice::from_ref(&folder), mailboxes)
                    .await?;
                let update = patch_each(&remotes, jmap::file_patch(&folder, &mailboxes)?);
                self.set(&client, update, Vec::new()).await
            }
            // A copy within one account is the same email in one more mailbox: that mailbox
            // added to its `mailboxIds`, and none taken away.
            ProtoOp::Copy { remotes, folder } => {
                let add = [folder];
                let mailboxes = self.mailboxes_with(&add, mailboxes).await?;
                let update = patch_each(&remotes, jmap::labels_patch(&add, &[], &mailboxes)?);
                self.set(&client, update, Vec::new()).await
            }
            ProtoOp::AddKeyword { remotes, keyword } => {
                let update = patch_each(&remotes, jmap::keyword_patch(keyword));
                self.set(&client, update, Vec::new()).await
            }
            ProtoOp::Expunge { remotes } => {
                let doomed = self.in_trash_only(&client, &mailboxes, &remotes).await?;
                self.set(&client, Vec::new(), doomed).await
            }
            ProtoOp::Destroy { remotes } => {
                let doomed = self.destroyable(&client, &mailboxes, &remotes).await?;
                self.set(&client, Vec::new(), doomed).await
            }
            ProtoOp::Append {
                mailbox,
                flags,
                date,
                raw,
            } => {
                let target = match mailboxes.id_for_path(&mailbox.path) {
                    Some(id) => id.clone(),
                    None => {
                        return Err(permanent(format!(
                            "the server has no mailbox called {:?}",
                            mailbox.path
                        )));
                    }
                };
                let bytes = self.bytes_of(raw).await?;
                let blob = client.upload(bytes).await?;
                let keywords: Vec<&str> = flags.iter().map(keyword_of).collect();
                let call = jmap::email_import(&account, &blob, &target, &keywords, date, "i");
                let responses = client.call(&[CORE, MAIL], &[call]).await?;
                let result = SetResult::parse(responses.answer("i", "Email/import")?)?;
                if let Some(e) = result.first_refusal("uploading the message") {
                    return Err(e.into());
                }
                let remote = result
                    .created
                    .iter()
                    .find_map(|(_, v)| v.get("id").and_then(Value::as_str))
                    .map(|id| RemoteRef::Jmap {
                        email_id: JmapEmailId::from(id),
                    });
                Ok(ProtoOutcome::Appended { remote })
            }
            ProtoOp::Submit {
                raw,
                mail_from,
                rcpt_to,
                delivery,
                ..
            } => {
                let sending = Sending {
                    raw,
                    mail_from: &mail_from,
                    rcpt_to: &rcpt_to,
                    delivery,
                    leaving,
                };
                self.submit(&client, &mailboxes, sending).await
            }
            ProtoOp::KeepDraft {
                draft,
                mailbox,
                message_id,
            } => {
                // Made from the draft as it stands now; nothing to put there, nothing done.
                let copy = {
                    let mut read = self.store.read().await?;
                    crate::runtime::server_drafts::copy(&mut read, draft).await?
                };
                let Some(raw) = copy else {
                    return Ok(ProtoOutcome::Applied);
                };
                self.draft_copy(&client, &mailboxes, &mailbox, &message_id, Some(raw))
                    .await
            }
            ProtoOp::DropDraft {
                mailbox,
                message_id,
                ..
            } => {
                self.draft_copy(&client, &mailboxes, &mailbox, &message_id, None)
                    .await
            }
            ProtoOp::Folder(work) => {
                let args = jmap::folder_work(&work, &mailboxes)?;
                let call = jmap::mailbox_set(&account, args, "f");
                let responses = client.call(&[CORE, MAIL], &[call]).await?;
                let result = SetResult::parse(responses.answer("f", "Mailbox/set")?)?;
                if let Some(e) = result.first_refusal("changing the folder") {
                    return Err(e.into());
                }
                // The list changed; the next use lists it again.
                self.mailboxes = None;
                Ok(ProtoOutcome::Applied)
            }
            other => Err(RuntimeError::Net(NetError::Unsupported(format!(
                "a JMAP account does not queue {other:?}"
            )))),
        }
    }

    /// One `Email/set`, succeeding when every email was changed or is already gone.
    async fn set(
        &self,
        client: &Client,
        update: Vec<(JmapEmailId, Map<String, Value>)>,
        destroy: Vec<JmapEmailId>,
    ) -> Result<ProtoOutcome, RuntimeError> {
        if update.is_empty() && destroy.is_empty() {
            return Ok(ProtoOutcome::Applied);
        }
        let account = &client.session.account;
        let call = jmap::email_set(account, update, destroy, "s");
        let responses = client.call(&[CORE, MAIL], &[call]).await?;
        let result = SetResult::parse(responses.answer("s", "Email/set")?)?;
        match result.first_refusal("changing the message") {
            Some(e) => Err(e.into()),
            None => Ok(ProtoOutcome::Applied),
        }
    }

    /// Which of `remotes` the server holds in the Trash and nowhere else.
    ///
    /// The only emails this client will destroy. An email that is also in the inbox or under a
    /// label is not the user's rubbish, whatever this client last believed.
    async fn in_trash_only(
        &self,
        client: &Client,
        mailboxes: &jmap::Mailboxes,
        remotes: &[RemoteRef],
    ) -> Result<Vec<JmapEmailId>, RuntimeError> {
        let Some(trash) = mailboxes.id_for_role(MailboxRole::Trash) else {
            return Ok(Vec::new());
        };
        let ids = email_ids(remotes);
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let account = &client.session.account;
        let call = jmap::email_get(account, Ids::Listed(ids), &["id", "mailboxIds"], "t");
        let responses = client.call(&[CORE, MAIL], &[call]).await?;
        Ok(
            EmailSummary::parse_list(responses.answer("t", "Email/get")?)?
                .into_iter()
                .filter(|e| e.mailbox_ids.iter().all(|m| m == trash) && !e.mailbox_ids.is_empty())
                .map(|e| e.id)
                .collect(),
        )
    }

    /// The ids of `remotes`, when the server holds every one of them in Trash or Junk and
    /// nowhere else: what "Delete forever" may destroy with `Email/set` (RFC 8621 §4.6).
    ///
    /// All or none. An email another client has since filed anywhere else is not rubbish any
    /// more, and destroying the rest while refusing it would leave that one gone here and kept
    /// there; refused whole, the deletion is undone and the next sync shows each where it is.
    /// An id the server no longer has is already what was asked for, and is left out.
    async fn destroyable(
        &self,
        client: &Client,
        mailboxes: &jmap::Mailboxes,
        remotes: &[RemoteRef],
    ) -> Result<Vec<JmapEmailId>, RuntimeError> {
        let bins: Vec<&JmapMailboxId> = [MailboxRole::Trash, MailboxRole::Spam]
            .into_iter()
            .filter_map(|role| mailboxes.id_for_role(role))
            .collect();
        let ids = email_ids(remotes);
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let account = &client.session.account;
        let call = jmap::email_get(account, Ids::Listed(ids), &["id", "mailboxIds"], "t");
        let responses = client.call(&[CORE, MAIL], &[call]).await?;
        let found = EmailSummary::parse_list(responses.answer("t", "Email/get")?)?;
        if let Some(kept) = found
            .iter()
            .find(|e| e.mailbox_ids.is_empty() || !e.mailbox_ids.iter().all(|m| bins.contains(&m)))
        {
            return Err(permanent(format!(
                "email {} is no longer only in Trash or Junk on the server, so nothing was \
                 deleted",
                kept.id
            )));
        }
        Ok(found.into_iter().map(|e| e.id).collect())
    }

    /// Put `raw` in the Drafts mailbox at `mailbox` in place of the draft's copies already there
    /// ([`ProtoOp::KeepDraft`]), or with no `raw` only remove them ([`ProtoOp::DropDraft`]).
    ///
    /// As over IMAP: the copies are found by the draft's `Message-ID` first (`Email/query`, with
    /// `Email/get` of where each is and its keywords), the new copy imported with `$draft` and
    /// `$seen`, and then those found destroyed, so a request cut off part way leaves a copy too
    /// many and never none. Only an email with `$draft`, in Drafts and nowhere else, is
    /// destroyed: one another client has since filed anywhere else is not a draft any more, and
    /// one without the keyword is not a copy at all. The sent message itself carries the same
    /// `Message-ID`, and on a server with no Sent mailbox it is kept in Drafts: destroying it
    /// would take the only copy of what was sent. A Drafts mailbox gone since this was queued
    /// leaves nothing to keep a copy in, and nothing is done.
    async fn draft_copy(
        &self,
        client: &Client,
        mailboxes: &jmap::Mailboxes,
        mailbox: &MailboxRef,
        message_id: &str,
        raw: Option<Vec<u8>>,
    ) -> Result<ProtoOutcome, RuntimeError> {
        let Some(drafts) = mailboxes.id_for_path(&mailbox.path).cloned() else {
            return Ok(ProtoOutcome::Applied);
        };
        if mailboxes.id_for_role(MailboxRole::Drafts) != Some(&drafts) {
            return Err(permanent(format!(
                "{:?} is not the server's Drafts mailbox, so no draft was kept in it",
                mailbox.path
            )));
        }
        let account = &client.session.account;
        let calls = [
            jmap::draft_query(account, &drafts, message_id, "q"),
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
                .filter(|e| e.keywords.iter().any(|k| k.eq_ignore_ascii_case("$draft")))
                .filter(|e| !e.mailbox_ids.is_empty() && e.mailbox_ids.iter().all(|m| *m == drafts))
                .map(|e| e.id)
                .collect();
        if let Some(bytes) = raw {
            let blob = client.upload(bytes).await?;
            let keywords = [SystemFlag::Draft, SystemFlag::Seen].map(|f| keyword_of(&f));
            let call = jmap::email_import(account, &blob, &drafts, &keywords, None, "i");
            let responses = client.call(&[CORE, MAIL], &[call]).await?;
            let result = SetResult::parse(responses.answer("i", "Email/import")?)?;
            if let Some(e) = result.first_refusal("keeping the draft on the server") {
                return Err(e.into());
            }
        }
        self.set(client, Vec::new(), found).await
    }

    /// Send one frozen message: upload it, import it into Drafts, submit it.
    async fn submit(
        &mut self,
        client: &Client,
        mailboxes: &jmap::Mailboxes,
        sending: Sending<'_>,
    ) -> Result<ProtoOutcome, RuntimeError> {
        let Sending {
            raw,
            mail_from,
            rcpt_to,
            delivery,
            leaving,
        } = sending;
        if client.session.submission == Submission::Absent {
            return Err(ProtoError::Unsupported(
                "this JMAP account may not send (no urn:ietf:params:jmap:submission)".to_owned(),
            )
            .into());
        }
        let identities = self.identities(client).await?;
        let identity = jmap::choose_identity(&identities, mail_from).ok_or_else(|| {
            permanent(format!(
                "the server lists no identity for {mail_from}, so it would refuse to send as it"
            ))
        })?;
        let frozen = self.bytes_of(raw).await?;
        let message = match leaving {
            Some(at) => email_headers::date::replace(&frozen, crate::runtime::crypto::instant(at)),
            None => frozen,
        };
        let resent = email_headers::date::is_resent(&message);
        let blob = client.upload(message).await?;
        let filed = Filed {
            drafts: mailboxes.id_for_role(MailboxRole::Drafts).cloned(),
            sent: mailboxes.id_for_role(MailboxRole::Sent).cloned(),
        };
        let calls = jmap::submission(
            &client.session.account,
            &blob,
            identity,
            mail_from,
            rcpt_to,
            &filed,
            // A server that did not list DSN is not asked for it: it may refuse the whole send.
            match client.session.dsn {
                Dsn::Offered => delivery,
                Dsn::Absent => DeliveryReport::Unrequested,
            },
        )?;
        let responses = client.call(&[CORE, MAIL, SUBMISSION], &calls).await?;
        let sent = jmap::submitted(&responses)
            .map_err(|e| crate::runtime::sending::redirect_refused(e.into(), resent))?;
        Ok(ProtoOutcome::Submitted {
            remote: Some(RemoteRef::Jmap {
                email_id: sent.email_id,
            }),
        })
    }

    /// The identities this account may send as, asked for once per engine.
    async fn identities(&mut self, client: &Client) -> Result<Vec<Identity>, RuntimeError> {
        if let Some(known) = &self.identities {
            return Ok(known.clone());
        }
        let call = jmap::identity_get(&client.session.account, "i");
        let responses = client.call(&[CORE, SUBMISSION], &[call]).await?;
        let identities = Identity::parse_list(responses.answer("i", "Identity/get")?)?;
        self.identities = Some(identities.clone());
        Ok(identities)
    }
}

fn permanent(text: String) -> RuntimeError {
    RuntimeError::Proto(ProtoError::Refused {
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
