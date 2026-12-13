//! What the client calls in `crate::rules`, over its store (file `rules_manage`).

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
    pub async fn conversations(&self, account: AccountId, now: Timestamp) -> usize {
        self.0
            .on_runtime(async move |client| {
                crate::rules::manage::conversations(client.store(), account, now).await
            })
            .await
    }

    /// `crate::rules::manage::delete`.
    pub async fn delete(&self, rule: &Rule) -> Result<(), CallError> {
        let rule = rule.clone();
        self.0
            .on_runtime(async move |client| {
                crate::rules::manage::delete(client.store(), &rule)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::rules::manage::labels`.
    pub async fn labels(&self, account: AccountId) -> Vec<(String, LabelId)> {
        self.0
            .on_runtime(async move |client| {
                crate::rules::manage::labels(client.store(), account).await
            })
            .await
    }

    /// `crate::rules::manage::listed`.
    pub async fn listed(&self, account: AccountId) -> Result<Vec<ListedRule>, CallError> {
        self.0
            .on_runtime(async move |client| {
                crate::rules::manage::listed(client.store(), account)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::rules::manage::matching`.
    pub async fn matching(
        &self,
        account: AccountId,
        filter: Filter,
        now: Timestamp,
    ) -> Result<u64, CallError> {
        self.0
            .on_runtime(async move |client| {
                crate::rules::manage::matching(client.store(), account, filter, now)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::rules::manage::reorder`.
    pub async fn reorder(
        &self,
        account: AccountId,
        id: RuleId,
        step: Step,
    ) -> Result<(), CallError> {
        self.0
            .on_runtime(async move |client| {
                crate::rules::manage::reorder(client.store(), account, id, step)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::rules::manage::restore`.
    pub async fn restore(&self, rule: &Rule) -> Result<(), CallError> {
        let rule = rule.clone();
        self.0
            .on_runtime(async move |client| {
                crate::rules::manage::restore(client.store(), &rule)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::rules::manage::run`.
    pub async fn run(
        &self,
        rule: &Rule,
        now: Timestamp,
        report: impl Fn(usize) + Send + Sync + 'static,
    ) -> Result<crate::arrival::Arrived, CallError> {
        let rule = rule.clone();
        self.0
            .on_runtime(async move |client| {
                crate::rules::manage::run(client.store(), &rule, now, &report)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }

    /// `crate::rules::manage::save`.
    pub async fn save(
        &self,
        account: AccountId,
        draft: &Draft,
        zone: &jiff::tz::TimeZone,
    ) -> Result<Rule, crate::client::saved::SaveError> {
        let (draft, zone) = (draft.clone(), zone.clone());
        self.0
            .on_runtime(async move |client| {
                crate::rules::manage::save(client.store(), account, &draft, &zone)
                    .await
                    .map_err(crate::client::saved::SaveError::from)
            })
            .await
    }

    /// `crate::rules::manage::switch`.
    pub async fn switch(&self, rule: &Rule, state: RuleState) -> Result<(), CallError> {
        let rule = rule.clone();
        self.0
            .on_runtime(async move |client| {
                crate::rules::manage::switch(client.store(), &rule, state)
                    .await
                    .map_err(crate::client::CallError::from)
            })
            .await
    }
}
