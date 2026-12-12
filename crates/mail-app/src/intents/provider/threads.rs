//! Conversation actions: archive, star, label, snooze, and taking them back.
//!
//! The same [`mail_core::act`] the window performs with, so a conversation archived by an agent
//! is archived the way a click archives it: the patch, the work queued for the server, the undo.

use super::act::Thread;
use super::token::Token;
use super::{Provider, failed, outcome};
use crate::intents::wire::{AppRefusal, EntityId, Invocation, Outcome, Target, UndoFault};
use jiff::tz::TimeZone;
use mail_core::Store;
use mail_domain::{LabelId, Membership, Op, Snooze, Star, ThreadId};
use mail_logic::undo::Undo;

/// The conversations an action names, each as the thread it is, or the first that is not one.
pub(super) fn threads_of(invocation: &Invocation) -> Result<Vec<(EntityId, ThreadId)>, AppRefusal> {
    let Target::Entities(named) = &invocation.target else {
        return Err(AppRefusal::Unsupported);
    };
    named
        .iter()
        .map(|id| match (id.kind.as_str(), id.key.parse()) {
            ("mail.thread", Ok(key)) => Ok((id.clone(), ThreadId::from_uuid(key))),
            _ => Err(AppRefusal::NotFound(id.clone())),
        })
        .collect()
}

/// The label called `name`: exactly one, or why not.
async fn label_named(store: &Store, name: &str) -> Result<LabelId, AppRefusal> {
    let mut read = store.read().await.map_err(failed)?;
    let labels = mail_core::query::known_labels(&mut read).await;
    let found = mail_logic::query::named(&labels)(name);
    match found.as_slice() {
        [one] => Ok(*one),
        [] => Err(AppRefusal::Failed(format!(
            "there is no label called {name}"
        ))),
        _ => Err(AppRefusal::Failed(format!(
            "more than one label is called {name}"
        ))),
    }
}

/// The operation `kind` means, with its argument read from the invocation.
async fn op_of(store: &Store, kind: Thread, invocation: &Invocation) -> Result<Op, AppRefusal> {
    let missing = |param: &str| AppRefusal::NeedsParam {
        param: param.to_owned(),
        options: Vec::new(),
    };
    match kind {
        Thread::Archive => Ok(Op::Archive),
        Thread::Star => Ok(Op::SetStar(Star::Starred)),
        Thread::Unstar => Ok(Op::SetStar(Star::Unstarred)),
        Thread::Label | Thread::Unlabel => {
            let name = invocation.text("label").ok_or_else(|| missing("label"))?;
            let membership = match kind {
                Thread::Unlabel => Membership::Out,
                _ => Membership::In,
            };
            Ok(Op::Label(label_named(store, name).await?, membership))
        }
        Thread::Snooze => {
            let at = invocation
                .instant("until")
                .ok_or_else(|| missing("until"))?;
            jiff::Timestamp::from_second(at)
                .ok()
                .map(|at| Op::SetSnooze(Snooze::Until(at)))
                .ok_or_else(|| AppRefusal::Failed("that is not a time".to_owned()))
        }
    }
}

impl Provider {
    /// Do `kind` to every conversation the invocation names, or to none of them: a part that
    /// cannot be done puts back the ones before it. What was done is one entry on the undo stack.
    pub(super) async fn on_threads(
        &self,
        kind: Thread,
        invocation: &Invocation,
    ) -> Result<Outcome, AppRefusal> {
        let named = threads_of(invocation)?;
        let op = op_of(&self.store, kind, invocation).await?;
        // Asked of every one first, so that a name that is gone refuses before anything changes.
        let mut read = self.store.read().await.map_err(failed)?;
        for (id, thread) in &named {
            if mail_core::read::thread(&mut read, *thread)
                .await
                .map_err(failed)?
                .is_none()
            {
                return Err(AppRefusal::NotFound(id.clone()));
            }
        }
        drop(read);
        let mut done: Vec<Undo> = Vec::new();
        for (id, thread) in &named {
            match mail_core::act::perform(&self.store, *thread, op.clone()).await {
                Some(undo) => done.push(undo),
                None => {
                    for part in done.iter().rev() {
                        mail_core::act::take_back(&self.store, part).await;
                    }
                    return Err(AppRefusal::Stale(id.clone()));
                }
            }
        }
        let said = mail_ui_model::copy::toasts::performed_on(
            &op,
            done.len(),
            &TimeZone::system(),
            self.hours,
        );
        let handle = self
            .stack
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push_all(done);
        Ok(outcome(Some(said), handle.map(Token::Stack), None))
    }

    /// Take back one entry of the stack: every part, newest first. A part that is refused goes
    /// back on the stack as an entry of its own.
    pub(super) async fn take_back_stack(
        &self,
        handle: mail_logic::undo::UndoHandle,
    ) -> Result<(), UndoFault> {
        let parts = self
            .stack
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take(handle)
            .ok_or(UndoFault::Gone)?;
        let mut refused: Vec<Undo> = Vec::new();
        for part in parts.into_iter().rev() {
            if !mail_core::act::take_back(&self.store, &part).await {
                refused.push(part);
            }
        }
        if refused.is_empty() {
            return Ok(());
        }
        self.stack
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push_all(refused.into_iter().rev().collect());
        Err(UndoFault::Conflict)
    }
}
