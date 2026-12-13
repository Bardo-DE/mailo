//! Applying rules to existing mail asks first when a rule would send.

use crate::settings::rules::apply::apply_or_ask;
use crate::ui::fixtures::{acct_account, seeded, thread_like};
use dioxus::prelude::*;
use mail_domain::ThreadId;
use mail_domain::{AfterMatch, Filter, Rule, RuleAction, RuleId, RuleState};
use mail_ui_kit::view::Shell;
use std::sync::Arc;
use std::sync::OnceLock;

#[derive(Clone)]
struct Probe(Vec<ThreadId>, Arc<OnceLock<bool>>);

#[component]
fn Asker() -> Element {
    let Probe(threads, asked) = consume_context::<Probe>();
    let shell = use_signal(Shell::default);
    use_hook(|| {
        spawn(async move {
            apply_or_ask(&mail_ui_kit::live::client(), shell, threads).await;
            asked
                .set(shell.peek().applying_rules.is_some())
                .expect("the question is answered once");
        });
    });
    rsx! {}
}

async fn with_rule(actions: Vec<RuleAction>) -> bool {
    let (store, _dir) = seeded().await;
    let thread = thread_like(&store, "hi").await;
    mail_core::client::testing::core::rules::manage::restore(
        &store,
        &Rule {
            id: RuleId::generate(),
            account: acct_account(),
            name: "Rule".to_owned(),
            position: 1,
            state: RuleState::Enabled,
            filter: Filter::All,
            actions,
            after: AfterMatch::Continue,
            made: Default::default(),
            reply_days: 4,
        },
    )
    .await
    .unwrap();
    let asked = Arc::new(OnceLock::new());
    let mut dom = VirtualDom::new(Asker)
        .with_root_context(crate::ui::fixtures::client(&store))
        .with_root_context(Probe(vec![thread], asked.clone()));
    crate::ui::fixtures::rebuild_into(&mut dom);
    crate::ui::fixtures::settle_until(
        &mut dom,
        &mut crate::ui::fixtures::Seen::default(),
        std::time::Duration::from_millis(20),
        std::time::Duration::from_secs(10),
        |_| asked.get().is_some(),
    )
    .await;
    asked.get().copied().expect("the question was answered")
}

/// Rules that reply or forward are asked about before they send; the rest apply at once.
#[tokio::test]
async fn apply_rules_asks_only_when_a_rule_would_send() {
    assert!(
        with_rule(vec![RuleAction::Reply("Away".to_owned())]).await,
        "a reply asks"
    );
    assert!(
        with_rule(vec![RuleAction::Forward("a@b.test".to_owned())]).await,
        "a forward asks"
    );
    assert!(
        !with_rule(vec![RuleAction::Archive]).await,
        "an archive does not"
    );
    assert!(
        !with_rule(vec![RuleAction::Notify]).await,
        "a notification sends nothing"
    );
}
