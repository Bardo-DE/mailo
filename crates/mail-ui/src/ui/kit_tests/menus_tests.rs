use crate::ui::app::App;
use crate::ui::fixtures::{acct_account, dispatching, inbox_query, realistic};
use dioxus::prelude::*;
use dioxus_core::{NoOpMutations, VirtualDom};
use mail_core::client::testing::{SqliteStore, Store};
use mail_domain::*;
use mail_logic::when::HourCycle;
use mail_ui_kit::menu::Right;
use mail_ui_kit::ops::apply_label;

/// Labels, in both directions.
///
/// `OpKind::AddLabel` has no `Op` because `Op::Label` carries a payload, and `op_for` returns
/// `None` for it, so the row's own "Label" button has to open a picker of its own.
mod naming_a_conversation {
    use super::*;

    fn a_label(store: &SqliteStore, name: &str) -> LabelId {
        let id = LabelId::generate();
        mail_core::client::testing::seed::seed_label(
            store,
            id,
            acct_account(),
            name,
            mail_domain::LabelOrigin::Provider,
        );
        id
    }

    #[test]
    fn a_label_can_be_put_on_and_taken_off_again() {
        let (store, _dir) = realistic();
        let travel = a_label(&store, "travel");
        let thread = store
            .threads(&inbox_query(), jiff::Timestamp::now())
            .unwrap()
            .items[0]
            .id;

        assert!(apply_label(
            &crate::ui::fixtures::client(&store),
            thread,
            travel,
            Membership::In
        ));
        assert!(
            store
                .thread(thread)
                .unwrap()
                .summary
                .labels
                .contains(&travel),
            "the label never landed"
        );

        assert!(apply_label(
            &crate::ui::fixtures::client(&store),
            thread,
            travel,
            Membership::Out
        ));
        assert!(
            !store
                .thread(thread)
                .unwrap()
                .summary
                .labels
                .contains(&travel),
            "the label would not come off"
        );
    }

    #[test]
    fn labelling_a_gmail_conversation_reaches_gmail() {
        // Under `ServerLabels::Supported` a label is the server's, not ours. The fixture's
        // capabilities are the real account's, so this is the path the user's mail takes.
        let (store, _dir) = realistic();
        let travel = a_label(&store, "travel");
        let thread = store
            .threads(&inbox_query(), jiff::Timestamp::now())
            .unwrap()
            .items[0]
            .id;

        apply_label(
            &crate::ui::fixtures::client(&store),
            thread,
            travel,
            Membership::In,
        );

        let queued = store
            .outbox_due(acct_account(), jiff::Timestamp::now())
            .unwrap();
        assert!(
            queued.iter().any(|entry| matches!(
                &entry.op,
                ProtoOp::SetLabels { add, .. } if add.iter().any(|name| name == "travel")
            )),
            "the label stopped at this machine: {:?}",
            queued.iter().map(|e| &e.op).collect::<Vec<_>>()
        );
    }

    #[tokio::test]
    async fn the_menu_opens_from_the_row_and_lists_what_there_is() {
        dispatching();
        let (store, _dir) = realistic();
        a_label(&store, "travel");
        let mut dom = VirtualDom::new(App).with_root_context(crate::ui::fixtures::client(&store));
        let seen = crate::ui::fixtures::rebuild_into(&mut dom);
        // The effect that fills `Shell::labels` runs as the store moves; one render settles it.
        dom.render_immediate(&mut NoOpMutations);

        // A row's Label… is in its menu, and opens the labels menu where that stood.
        let first = crate::ui::fixtures::listed_subjects(&dioxus_ssr::render(&dom))
            .into_iter()
            .next()
            .expect("a row");
        crate::ui::fixtures::row_action(&mut dom, &seen, &first, mail_ui_model::copy::menus::LABEL)
            .await;
        let page = dioxus_ssr::render(&dom);
        assert!(
            page.contains("aria-label=\"Labels\"") && page.contains("travel"),
            "the row's Label… opened no labels menu listing travel:\n{page}"
        );
    }
}

#[test]
fn snooze_help_is_the_time_snooze_until_resolves() {
    let now = jiff::civil::date(2026, 9, 23)
        .at(15, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp();
    let zone = jiff::tz::TimeZone::UTC;
    let items = mail_ui_kit::menus::snooze_items(now, &zone, HourCycle::H23);
    let expect = [
        ("later", mail_ui_model::copy::menus::LATER_TODAY),
        ("tomorrow", mail_ui_model::copy::menus::TOMORROW),
        ("weekend", mail_ui_model::copy::menus::THIS_WEEKEND),
        ("monday", mail_ui_model::copy::menus::NEXT_WEEK),
    ];
    // The four times, then Choose Time…, and not a glyph among them.
    assert_eq!(items.len(), expect.len() + 1);
    assert_eq!(
        items
            .last()
            .map(|item| (item.key.as_str(), item.name.as_str())),
        Some((
            mail_ui_kit::menus::CHOOSE,
            mail_ui_model::copy::menus::CHOOSE_TIME
        ))
    );
    assert!(
        items
            .iter()
            .all(|item| item.tile == mail_ui_kit::menu::Tile::None),
        "{items:?}"
    );
    for (phrase, name) in expect {
        let item = items
            .iter()
            .find(|item| item.key == phrase)
            .unwrap_or_else(|| panic!("{phrase} is not in the menu"));
        assert_eq!(item.name, name, "{phrase}");
        let at = mail_logic::snooze::snooze_until(phrase, now, &zone).expect(phrase);
        assert_eq!(
            item.right,
            Right::Hint(mail_ui_kit::menus::snooze_hint(
                at,
                now,
                &zone,
                HourCycle::H23
            )),
            "{phrase}"
        );
    }
}

#[test]
fn the_snooze_menu_writes_its_hours_by_the_persons_clock() {
    // It alone wrote twelve hours, whatever the person kept; now it follows them either way.
    let now = jiff::civil::date(2026, 9, 23)
        .at(15, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp();
    let zone = jiff::tz::TimeZone::UTC;
    let hint = |phrase: &str, clock| {
        let at = mail_logic::snooze::snooze_until(phrase, now, &zone).expect(phrase);
        mail_ui_kit::menus::snooze_hint(at, now, &zone, clock)
    };
    assert_eq!(hint("later", HourCycle::H23), "18:00");
    assert_eq!(hint("later", HourCycle::H12), "6:00 PM");
    assert_eq!(hint("weekend", HourCycle::H23), "Sat 09:00");
    assert_eq!(hint("weekend", HourCycle::H12), "Sat 9:00 AM");
    // Past the week the day is enough, and there is no hour to write.
    let far = jiff::civil::date(2026, 10, 12)
        .at(9, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp();
    assert_eq!(
        mail_ui_kit::menus::snooze_hint(far, now, &zone, HourCycle::H12),
        "Mon 12 Oct"
    );
}

#[test]
fn a_typed_time_is_read_as_snooze_reads_it_and_must_be_to_come() {
    let now = jiff::civil::date(2026, 9, 23)
        .at(15, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap()
        .timestamp();
    let zone = jiff::tz::TimeZone::UTC;
    assert_eq!(
        mail_ui_kit::menus::chosen_time("+2h", now, &zone, HourCycle::H23),
        Ok(jiff::civil::date(2026, 9, 23)
            .at(17, 0, 0, 0)
            .to_zoned(jiff::tz::TimeZone::UTC)
            .unwrap()
            .timestamp())
    );
    assert_eq!(
        mail_ui_kit::menus::chosen_time("  ", now, &zone, HourCycle::H23),
        Err(mail_ui_model::copy::fields::TYPE_A_TIME.to_owned())
    );
    let gone =
        mail_ui_kit::menus::chosen_time("today 09:00", now, &zone, HourCycle::H23).unwrap_err();
    assert!(gone.contains("has passed"), "{gone}");
    assert!(mail_ui_kit::menus::chosen_time("whenever", now, &zone, HourCycle::H23).is_err());
}

#[test]
fn create_appears_only_for_a_new_name_and_checks_follow_the_thread() {
    let travel = LabelId::generate();
    let home = LabelId::generate();
    let known = vec![("travel".to_owned(), travel), ("home".to_owned(), home)];
    let mut summary = mail_domain::ThreadSummary {
        subject: "hi".to_owned(),
        from: Some(Address {
            name: None,
            email: "a@b.c".parse().unwrap(),
        }),
        last_date: jiff::Timestamp::now(),
        labels: vec![travel],
        ..mail_domain::testing::summary()
    };
    let worn = mail_ui_kit::menus::label_items(&known, &summary, "");
    assert!(
        worn.iter().all(|item| !item.key.starts_with("create:")),
        "an empty filter offered to create a label: {worn:?}"
    );
    let travel_row = worn
        .iter()
        .find(|item| item.key == travel.to_string())
        .unwrap();
    let home_row = worn
        .iter()
        .find(|item| item.key == home.to_string())
        .unwrap();
    assert_eq!(travel_row.right, Right::Check(true));
    assert_eq!(home_row.right, Right::Check(false));

    let again = mail_ui_kit::menus::label_items(&known, &summary, "travel");
    assert!(
        again.iter().all(|item| !item.name.starts_with("Create")),
        "an existing name offered Create: {again:?}"
    );

    summary.labels.clear();
    let fresh = mail_ui_kit::menus::label_items(&known, &summary, "zephyr");
    let create = fresh
        .iter()
        .find(|item| item.key == "create:zephyr")
        .expect("a new name has no Create row");
    assert_eq!(create.name, "Create “zephyr”");
    assert!(
        fresh
            .iter()
            .filter(|item| item.key.starts_with("create:"))
            .count()
            == 1,
        "more than one Create row"
    );
}
