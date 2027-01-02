//! Templates: keep a draft as one, start a draft from one or put one into a draft, change one,
//! and tidy up. A rule that replies names its template, so a rename moves the rule with it.
//!
//! Local only, and deliberately so: a template never goes to the server's Drafts folder, where
//! another client would list it as a message waiting to be sent. See `mail_domain::template`.
//!
//! The store keeps a Reply-To on a draft and on a template that [`Draft`] and [`Template`] have no
//! place for: it goes from a draft to the template made of it, and from a template to the draft
//! started from it, by the records.

use crate::compose::{DraftError, draft_of, inline_parts, save as save_draft, within_limits};
use crate::error::CoreError;
use crate::signature::resigned;
use jiff::Timestamp;
use mail_domain::*;
use mail_logic::compose::doc::doc_of;
use mail_logic::editor::{
    Node, Object, Pos, apply_all, insertion, plain_to_flowed, to_flowed, to_html,
};
use mail_logic::signature::Placement;
use mail_store::draft::{self, TemplateRecord};
use mail_store::{Reads, StoreError, Write};

/// The template `id` as it is stored, or the [`StoreError::NotFound`] that says there is none.
async fn kept(reads: &mut impl Reads, id: TemplateId) -> Result<TemplateRecord, StoreError> {
    draft::template(reads, id)
        .await?
        .ok_or(StoreError::NotFound { what: "template" })
}

/// Keep `draft` as a template called `name`, returning it. The draft is left where it was.
pub async fn save(
    write: &mut Write,
    draft: DraftId,
    name: &str,
    now: Timestamp,
) -> Result<Template, CoreError> {
    let stored = draft_of(write, draft).await?;
    let template = Template::from_draft(&stored, name, now);
    let reply_to = draft::get(write, draft)
        .await?
        .map(|record| record.reply_to)
        // A draft that is not stored has none, and `draft_of` found it.
        .unwrap_or_default();
    let record = TemplateRecord {
        reply_to,
        ..TemplateRecord::from(&template)
    };
    draft::put_template(write, &record).await?;
    Ok(template)
}

/// Start a new draft from a template, returning it. The template is left as it was.
///
/// `to`, when not empty, replaces the template's `To`: the usual reason to start from a
/// template is the same words to someone else. `Cc` and `Bcc` come from the template as kept.
pub async fn start(
    write: &mut Write,
    template: TemplateId,
    to: &[Address],
    now: Timestamp,
) -> Result<Draft, CoreError> {
    let record = kept(write, template).await?;
    let reply_to = record.reply_to.clone();
    let mut draft = Template::from(record).draft(now);
    if !to.is_empty() {
        draft.to = to.to_vec();
    }
    save_draft(write, &draft).await?;
    if !reply_to.is_empty() {
        let started = draft::get(write, draft.id)
            .await?
            .ok_or(StoreError::NotFound { what: "draft" })?;
        draft::put(
            write,
            &draft::Record {
                reply_to,
                ..started
            },
        )
        .await?;
    }
    Ok(draft)
}

/// What a template is changed to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changed {
    /// What the person calls it; blank leaves the name it has.
    pub name: String,
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
    /// Pictures put in the body that the template may not carry yet.
    pub pictures: Vec<Picture>,
}

/// A picture put in a template's body, named in its HTML by `cid`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub cid: ContentId,
    pub name: String,
    /// One of the media types a body shows ([`embeddable`]).
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

/// Change the words of `template`, returning it as it was, for [`restore`] to put back. Its
/// recipients, its files and what it asks of the send stay; a picture the new HTML no longer
/// names goes with it.
pub async fn change(
    write: &mut Write,
    template: TemplateId,
    changed: &Changed,
    now: Timestamp,
) -> Result<Deleted, CoreError> {
    let record = kept(write, template).await?;
    let had = Deleted {
        reply_to: record.reply_to.clone(),
        template: Template::from(record),
    };
    let mut next = had.template.clone();
    let name = changed.name.trim();
    if !name.is_empty() {
        next.name = name.to_owned();
    }
    next.subject.clone_from(&changed.subject);
    next.text.clone_from(&changed.text);
    next.html.clone_from(&changed.html);
    next.updated = now;
    let named = |cid: &ContentId| {
        next.html
            .as_deref()
            .is_some_and(|html| mail_domain::mime::names_cid(html, cid.as_str()))
    };
    next.attachments
        .retain(|a| a.cid.as_ref().is_none_or(&named));
    for picture in &changed.pictures {
        let held = next
            .attachments
            .iter()
            .any(|a| a.cid.as_ref() == Some(&picture.cid));
        if !held && named(&picture.cid) {
            let blob = mail_store::blob::put(write, &picture.bytes).await?;
            next.attachments.push(PendingAttachment {
                name: picture.name.clone(),
                mime: mail_domain::media_type::parse(picture.mime),
                blob,
                cid: Some(picture.cid.clone()),
            });
        }
    }
    repoint(write, &had.template, &next.name).await?;
    let record = TemplateRecord {
        reply_to: had.reply_to.clone(),
        ..TemplateRecord::from(&next)
    };
    draft::put_template(write, &record).await?;
    Ok(had)
}

/// Change a template's words to the plain `text`, and its subject to `subject`: what the command
/// line can write. Blank `text` leaves the words and `None` the subject. New words have no HTML,
/// so the old ones' formatting and pictures go; recipients and files stay.
pub async fn reword(
    write: &mut Write,
    template: TemplateId,
    subject: Option<&str>,
    text: &str,
    now: Timestamp,
) -> Result<Deleted, CoreError> {
    let had = Template::from(kept(write, template).await?);
    let words = !text.trim().is_empty();
    let changed = Changed {
        name: String::new(),
        subject: subject.map_or(had.subject, str::to_owned),
        text: if words {
            plain_to_flowed(text.trim_end())
        } else {
            had.text
        },
        html: if words { None } else { had.html },
        pictures: Vec::new(),
    };
    change(write, template, &changed, now).await
}

/// Call `template` `name`, returning it as it was, for [`restore`] to put back. A blank name
/// leaves the one it has.
pub async fn rename(
    write: &mut Write,
    template: TemplateId,
    name: &str,
    now: Timestamp,
) -> Result<Deleted, CoreError> {
    let had = Template::from(kept(write, template).await?);
    let changed = Changed {
        name: name.to_owned(),
        subject: had.subject,
        text: had.text,
        html: had.html,
        pictures: Vec::new(),
    };
    change(write, template, &changed, now).await
}

/// Before the template `had` is called `name`, point at that name the rules of its account that
/// reply with it. Refused when another template of the account has the name: a rule finds its
/// template by name, and would send the wrong one.
async fn repoint(write: &mut Write, had: &Template, name: &str) -> Result<(), CoreError> {
    if had.name == name {
        return Ok(());
    }
    let all = draft::templates(write, &had.account).await?;
    if all
        .iter()
        .any(|other| other.id != had.id && other.name == name)
    {
        return Err(CoreError::from(DraftError::TemplateNameTaken {
            name: name.to_owned(),
        }));
    }
    // The one a rule means by the old name is the first that has it (`rules::speak`).
    let meant = all.iter().find(|other| other.name == had.name);
    if meant.is_none_or(|meant| meant.id != had.id) {
        return Ok(());
    }
    for mut rule in mail_store::rule::list(write, &had.account).await? {
        let mut moved = false;
        for action in &mut rule.actions {
            if matches!(action, RuleAction::Reply(template) if *template == had.name) {
                *action = RuleAction::Reply(name.to_owned());
                moved = true;
            }
        }
        if moved {
            mail_store::rule::put(write, &rule).await?;
        }
    }
    Ok(())
}

/// Put the files and pictures of `template` on the draft `draft`, which its words are being
/// written into: those the draft does not carry already. The words are the caller's to put
/// (`mail_logic::editor::insertion`). Refused, with nothing written, when they are more than the
/// account sends or a body may show.
pub async fn add_to(
    write: &mut Write,
    template: TemplateId,
    draft: DraftId,
    now: Timestamp,
) -> Result<Draft, CoreError> {
    let template = Template::from(kept(write, template).await?);
    let mut draft = draft_of(write, draft).await?;
    let missing: Vec<PendingAttachment> = template
        .attachments
        .into_iter()
        .filter(|new| {
            !draft.attachments.iter().any(|had| match &new.cid {
                Some(cid) => had.cid.as_ref() == Some(cid),
                None => had.cid.is_none() && had.blob == new.blob && had.name == new.name,
            })
        })
        .collect();
    if missing.is_empty() {
        return Ok(draft);
    }
    draft.attachments.extend(missing);
    within_limits(write, &draft).await?;
    draft.updated = now;
    save_draft(write, &draft).await?;
    Ok(draft)
}

/// Put `template` into the draft `draft`: its words under what is written there, above the
/// signature and the quoted original, with its files and pictures. Nothing written is replaced,
/// and the draft keeps its own recipients and subject. The window does the same at its caret.
pub async fn insert_into(
    write: &mut Write,
    template: TemplateId,
    draft: DraftId,
    now: Timestamp,
) -> Result<Draft, CoreError> {
    let piece = Template::from(kept(write, template).await?);
    let mut into = add_to(write, template, draft, now).await?;
    let piece_draft = piece.draft(now);
    let piece = doc_of(&piece_draft, &inline_parts(write, &piece_draft).await);
    let mut doc = doc_of(&into, &inline_parts(write, &into).await);
    let end = Pos::new(doc.nodes.len(), 0);
    let (ops, _) = insertion(&doc, end, &piece.nodes);
    // Edits `insertion` made of this document apply to it.
    if ops.is_empty() || apply_all(&mut doc, ops).is_err() {
        return Ok(into);
    }
    into.text = to_flowed(&doc);
    into.html = (into.html.is_some() || piece_draft.html.is_some()).then(|| to_html(&doc));
    into.updated = now;
    save_draft(write, &into).await?;
    Ok(into)
}

/// [`start`], signed: a template that carries no signature of its own gets the identity's default
/// for new mail. What starting from one does to a message that was signed.
pub async fn start_signed(
    write: &mut Write,
    template: TemplateId,
    to: &[Address],
    now: Timestamp,
) -> Result<Draft, CoreError> {
    let draft = start(write, template, to, now).await?;
    let signature =
        crate::signature::default_for(write, draft.identity, SignatureUse::NewMail).await?;
    let Some(signature) = signature else {
        return Ok(draft);
    };
    let inline = inline_parts(write, &draft).await;
    let signed_already = doc_of(&draft, &inline)
        .nodes
        .contains(&Node::Object(Object::Signature));
    if signed_already {
        return Ok(draft);
    }
    let signed = resigned(&draft, &[], Some(&signature), Placement::default(), &inline);
    save_draft(write, &signed).await?;
    Ok(signed)
}

/// A template [`delete`] took, or one [`change`] replaced, with all that was stored of it, for
/// [`restore`] to put back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deleted {
    pub template: Template,
    pub reply_to: Vec<Address>,
}

/// Delete a template, returning it as it was.
pub async fn delete(write: &mut Write, template: TemplateId) -> Result<Deleted, CoreError> {
    let record = kept(write, template).await?;
    draft::remove_template(write, template).await?;
    Ok(Deleted {
        reply_to: record.reply_to.clone(),
        template: Template::from(record),
    })
}

/// Put back a template [`delete`] took or [`change`] replaced, under its own id.
pub async fn restore(write: &mut Write, had: &Deleted) -> Result<(), CoreError> {
    if let Some(now) = draft::template(write, had.template.id).await? {
        repoint(write, &Template::from(now), &had.template.name).await?;
    }
    let record = TemplateRecord {
        reply_to: had.reply_to.clone(),
        ..TemplateRecord::from(&had.template)
    };
    draft::put_template(write, &record).await?;
    Ok(())
}

/// Every template on every account, as `(account address, template)`, accounts oldest first.
pub async fn all(reads: &mut impl Reads) -> Result<Vec<(String, Template)>, CoreError> {
    let accounts = crate::compose::sending_accounts(reads).await;
    let mut all = Vec::new();
    for (address, account) in accounts {
        let records = draft::templates(reads, &account).await?;
        all.extend(
            records
                .into_iter()
                .map(|record| (address.clone(), Template::from(record))),
        );
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compose::draft_new;
    use mail_logic::compose::Writing;
    use mail_store::testing::{self, at};

    /// A draft of `words` under `subject`, from a new store's one account.
    async fn drafted(write: &mut Write, account: &AccountId, subject: &str, words: &str) -> Draft {
        draft_new(
            write,
            account.clone(),
            &[],
            subject,
            words,
            at(1),
            &Writing::PLAIN,
        )
        .await
        .unwrap()
    }

    /// A rule that replies with a template goes on doing so when it is renamed, and when the
    /// rename is undone; another template's name is not taken, which would send that one.
    #[tokio::test]
    async fn a_rename_moves_the_rules_that_reply_with_it() {
        let (_dir, store) = testing::open().await;
        let account: AccountId = testing::id("a1");
        testing::add(&store, &account, "me@example.test").await;
        testing::add_identity(&store, &account, "me@example.test", IsDefault::Default).await;
        let mut write = store.write().await.unwrap();
        let draft = drafted(&mut write, &account, "Away", "Back on Monday").await;
        let away = save(&mut write, draft.id, "Away", at(2)).await.unwrap();
        save(&mut write, draft.id, "Other", at(2)).await.unwrap();
        let rule = Rule {
            id: RuleId::generate(),
            account: account.clone(),
            name: "Answer".to_owned(),
            position: 1,
            state: mail_domain::RuleState::Enabled,
            filter: Filter::Account(account.clone()),
            actions: vec![RuleAction::Reply("Away".to_owned())],
            after: mail_domain::AfterMatch::Continue,
            made: at(0),
            reply_days: 1,
        };
        mail_store::rule::put(&mut write, &rule).await.unwrap();

        assert!(rename(&mut write, away.id, "Other", at(3)).await.is_err());
        let had = rename(&mut write, away.id, "Holiday", at(3)).await.unwrap();
        let replies = |rules: Vec<Rule>| rules[0].actions.clone();
        assert_eq!(
            replies(mail_store::rule::list(&mut write, &account).await.unwrap()),
            [RuleAction::Reply("Holiday".to_owned())]
        );
        restore(&mut write, &had).await.unwrap();
        assert_eq!(
            replies(mail_store::rule::list(&mut write, &account).await.unwrap()),
            [RuleAction::Reply("Away".to_owned())]
        );
    }

    /// A template put into a draft goes under what is written and changes neither the subject
    /// nor the recipients.
    #[tokio::test]
    async fn a_template_put_into_a_draft_replaces_nothing() {
        let (_dir, store) = testing::open().await;
        let account: AccountId = testing::id("a1");
        testing::add(&store, &account, "me@example.test").await;
        testing::add_identity(&store, &account, "me@example.test", IsDefault::Default).await;
        let mut write = store.write().await.unwrap();
        let kept = drafted(&mut write, &account, "Price list", "Our prices follow.").await;
        let template = save(&mut write, kept.id, "Prices", at(2)).await.unwrap();
        let draft = drafted(&mut write, &account, "Re: your question", "Hello Ada,").await;

        let with = insert_into(&mut write, template.id, draft.id, at(3))
            .await
            .unwrap();
        assert_eq!(with.subject, "Re: your question");
        let words = with.text.replace("\r\n", "\n");
        assert_eq!(words.trim_end(), "Hello Ada,\n\nOur prices follow.");
    }
}
