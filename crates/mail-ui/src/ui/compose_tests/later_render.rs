//! Send later and templates in the real window's layout, drawn for the style lint.

use super::render::with_identities;
use super::*;
use crate::compose::composer::desk::Outgoing;
use crate::compose::composer::life::{self, Anyway, Sent};
use crate::compose::composer::page::{Float, When};
use crate::compose::composer::templates::pick;
use crate::ui::app::App;
use crate::ui::fixtures::{Work, key, settle_quiet, work};

/// What happens in the window before the page is dressed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Before {
    /// The page is sent for tomorrow 08:00, so the pill and the Scheduled place show it.
    Schedule,
    /// Two templates are kept on the page's account, and the page is left empty.
    KeepTemplates,
}

/// The window with a page open and dressed, after `before`.
async fn window(dress: impl FnOnce(&mut Page), before: Before) -> (String, Work) {
    let (schedule, templates) = (before == Before::Schedule, before == Before::KeepTemplates);
    crate::ui::fixtures::dispatching();
    let built = work().await;
    with_identities(&built).await;
    let client = crate::ui::fixtures::client(&built.store);
    let mut dom = VirtualDom::new(App)
        .with_root_context(client.clone())
        .with_root_context(built.dirs.clone());
    let _ = crate::ui::fixtures::rebuild_into(&mut dom);
    settle_quiet(&mut dom).await;
    key(&mut dom, "c");
    // The page opens once the client has read its draft.
    settle_quiet(&mut dom).await;
    let mut desk = dom.in_scope(crate::ui::fixtures::opened(), consume_context::<Desk>);
    let mut page = dom.in_runtime(|| {
        desk.current
            .peek()
            .unwrap_or_else(|| panic!("c opened no page"))
    });
    if templates {
        let mut taken = dom.in_runtime(|| {
            let mut write = page.write();
            write.subject = "Weekly notes".to_owned();
            type_text(
                &mut write,
                "Here is what moved this week, and what did not.",
            );
            write.float = Float::SaveTemplate("Weekly update".to_owned());
            write.clone()
        });
        crate::compose::composer::templates::save_named(
            &client,
            &mut taken,
            jiff::Timestamp::now(),
        )
        .await
        .unwrap_or_else(|why| panic!("a template: {why}"));
        let from = dom.in_runtime(|| page.peek().from.clone());
        let other = mail_core::client::testing::in_write!(built.store, |write| {
            mail_core::client::testing::core::compose::draft_new(
                &mut write,
                from.clone(),
                &[],
                "Thanks for the interview",
                "Thank you for your time today.",
                jiff::Timestamp::now(),
            )
            .await
            .unwrap_or_else(|why| panic!("{why}"))
        });
        mail_core::client::testing::in_write!(built.store, |write| {
            mail_core::client::testing::core::template::save(
                &mut write,
                other.id,
                "Interview thanks",
                jiff::Timestamp::now(),
            )
            .await
            .unwrap_or_else(|why| panic!("{why}"))
        });
        // The page's own words were the template's; it starts empty again.
        dom.in_runtime(|| {
            let mut write = page.write();
            write.subject.clear();
            write.session.doc = mail_logic::editor::Doc {
                nodes: vec![Node::plain(mail_logic::editor::ParaKind::Paragraph, "")],
            };
            write.session.caret = mail_logic::editor::Caret::at(0, 0);
            write.float = Float::Closed;
        });
    }
    if schedule {
        dom.in_runtime(|| {
            let mut write = page.write();
            write.to = vec![dana()];
            write.subject = "Offsite, Friday".to_owned();
            type_text(&mut write, "The plan for Friday, as promised.");
            write.when = When::Tomorrow;
        });
        let sent = {
            let _runtime = dioxus_core::RuntimeGuard::new(dom.runtime());
            life::send(
                &client,
                &mail_core::client::Vault::in_memory(),
                page,
                Anyway::Yes,
                jiff::SignedDuration::from_secs(5),
                life::Dated {
                    now: jiff::Timestamp::now(),
                    zone: &jiff::tz::TimeZone::system(),
                    clock: mail_logic::when::HourCycle::H23,
                },
            )
            .await
        };
        let Ok(Sent::Queued {
            draft,
            due,
            when,
            grace,
        }) = sent
        else {
            panic!("not scheduled: {sent:?}");
        };
        dom.in_runtime(|| {
            let back = page.peek().clone();
            desk.outbox.set(Some(Outgoing {
                draft,
                due,
                when,
                grace,
                page: back,
                refused: None,
            }));
        });
    }
    dom.in_runtime(|| dress(&mut page.write()));
    // A menu floats in the root's overlay, drawn on the renders after the one that asks, and the
    // lists beside the page are read from the client.
    settle_quiet(&mut dom).await;
    (dioxus_ssr::render(&dom), built)
}

/// Send-later's place and pill, and the templates menu, each in the window, for the style lint
/// in `style::tests`.
pub(in crate::ui) async fn drawn_states() -> String {
    let (scheduled, _built) = window(|_| {}, Before::Schedule).await;
    assert!(
        scheduled.contains(r#"data-place="Scheduled""#),
        "no Scheduled place: {scheduled}"
    );
    let (templates, _built) = window(
        |page| {
            type_text(page, "/");
            assert!(pick(page, crate::compose::composer::templates::START_KEY));
        },
        Before::KeepTemplates,
    )
    .await;
    assert!(templates.contains("Weekly update"), "{templates}");
    scheduled + &templates
}
