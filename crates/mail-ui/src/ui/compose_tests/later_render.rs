//! Send later and templates in the real window's layout, drawn for the style lint.

use super::render::with_identities;
use super::*;
use crate::ui::app::App;
use crate::ui::fixtures::{Work, key, work};
use mail_ui_compose::compose::desk::Outgoing;
use mail_ui_compose::compose::life::{self, Anyway, Sent};
use mail_ui_compose::compose::page::{Float, When};
use mail_ui_compose::compose::templates::pick;

/// What happens in the window before the page is dressed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Before {
    /// The page is sent for tomorrow 08:00, so the pill and the Scheduled place show it.
    Schedule,
    /// Two templates are kept on the page's account, and the page is left empty.
    KeepTemplates,
}

/// The window with a page open and dressed, after `before`.
fn window(dress: impl FnOnce(&mut Page), before: Before) -> (String, Work) {
    let (schedule, templates) = (before == Before::Schedule, before == Before::KeepTemplates);
    crate::ui::fixtures::dispatching();
    let built = work();
    with_identities(&built);
    let mut dom = VirtualDom::new(App)
        .with_root_context(crate::ui::fixtures::client(&built.store))
        .with_root_context(built.dirs.clone());
    let _ = crate::ui::fixtures::rebuild_into(&mut dom);
    key(&mut dom, "c");
    let mut desk = dom.in_scope(dioxus_core::ScopeId::APP, consume_context::<Desk>);
    let mut page = dom.in_runtime(|| {
        desk.current
            .peek()
            .unwrap_or_else(|| panic!("c opened no page"))
    });
    if templates {
        let kept = dom.in_runtime(|| {
            let mut write = page.write();
            write.subject = "Weekly notes".to_owned();
            type_text(
                &mut write,
                "Here is what moved this week, and what did not.",
            );
            write.float = Float::SaveTemplate("Weekly update".to_owned());
            mail_ui_compose::compose::templates::save_named(
                &crate::ui::fixtures::client(&built.store),
                &mut write,
                jiff::Timestamp::now(),
            )
        });
        kept.unwrap_or_else(|why| panic!("a template: {why}"));
        let other = mail_client::testing::core::compose::draft_new(
            &built.store,
            dom.in_runtime(|| page.peek().from.clone()),
            &[],
            "Thanks for the interview",
            "Thank you for your time today.",
            jiff::Timestamp::now(),
        )
        .unwrap_or_else(|why| panic!("{why}"));
        mail_client::testing::core::template::save(
            &built.store,
            other.id,
            "Interview thanks",
            jiff::Timestamp::now(),
        )
        .unwrap_or_else(|why| panic!("{why}"));
        // The page's own words were the template's; it starts empty again.
        dom.in_runtime(|| {
            let mut write = page.write();
            write.subject.clear();
            write.session.doc = mail_editor::Doc {
                nodes: vec![Node::plain(mail_editor::ParaKind::Paragraph, "")],
            };
            write.session.caret = mail_editor::Caret::at(0, 0);
            write.float = Float::Closed;
        });
    }
    if schedule {
        dom.in_scope(dioxus_core::ScopeId::APP, || {
            let mut write = page.write();
            write.to = vec![dana()];
            write.subject = "Offsite, Friday".to_owned();
            type_text(&mut write, "The plan for Friday, as promised.");
            write.when = When::Tomorrow;
            let sent = life::send(
                &crate::ui::fixtures::client(&built.store),
                &mail_client::SigningKeys::new(std::sync::Arc::new(
                    mail_client::testing::MapSigningStore::default(),
                )),
                &mut write,
                Anyway::Yes,
                jiff::SignedDuration::from_secs(5),
                life::Dated {
                    now: jiff::Timestamp::now(),
                    zone: &jiff::tz::TimeZone::system(),
                    clock: mail_logic::when::Clock::H24,
                },
            );
            let Ok(Sent::Queued {
                draft,
                due,
                when,
                grace,
            }) = sent
            else {
                panic!("not scheduled: {sent:?}");
            };
            let back = write.clone();
            drop(write);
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
    // A menu floats in the root's overlay, drawn on the renders after the one that asks.
    crate::ui::fixtures::drain(&mut dom);
    (dioxus_ssr::render(&dom), built)
}

/// Send-later's place and pill, and the templates menu, each in the window, for the style lint
/// in `style::tests`.
pub(in crate::ui) fn drawn_states() -> String {
    let (scheduled, _built) = window(|_| {}, Before::Schedule);
    assert!(
        scheduled.contains(r#"data-place="Scheduled""#),
        "no Scheduled place: {scheduled}"
    );
    let (templates, _built) = window(
        |page| {
            type_text(page, "/");
            assert!(pick(page, mail_ui_compose::compose::templates::START_KEY));
        },
        Before::KeepTemplates,
    );
    assert!(templates.contains("Weekly update"), "{templates}");
    scheduled + &templates
}
