use super::*;
use crate::view::{Grouping, Source, places_with};
use mail_domain::*;
use mail_logic::mailbox_filter::without_bins;
use mail_logic::search::Order;
use mail_ui_model::settings::GroupByDate;

fn labels() -> Vec<(String, LabelId)> {
    vec![(
        "Travel".to_owned(),
        LabelId::from_uuid(uuid::Uuid::from_u128(7)),
    )]
}

fn known(labels: &[(String, LabelId)]) -> mail_logic::query::Known<'_> {
    mail_logic::query::Known {
        labels,
        accounts: &[],
    }
}

fn saved(name: &str, query: &str) -> View {
    let mut draft = ViewDraft::from_search(query);
    draft.name = name.to_owned();
    draft
        .build(&known(&labels()), &jiff::tz::TimeZone::UTC)
        .unwrap()
}

#[test]
fn a_saved_view_is_a_place_after_the_folders_and_badged_by_its_filter() {
    let view = saved("Trips", "label:travel");
    let places = places_with(
        &labels(),
        &[],
        std::slice::from_ref(&view),
        &mail_logic::vip::Vips::default(),
    );
    let last = places.last().unwrap();
    assert_eq!(last.name, "Trips");
    assert_eq!(saved_of(last), Some(&view));
    assert_eq!(
        crate::view::unread_filter(&last.source),
        Some(Filter::And(vec![
            without_bins(view.filter.clone()),
            Filter::Read(ReadState::Unread)
        ]))
    );
}

#[test]
fn showing_a_view_lists_by_its_filter_and_order_and_groups_by_its_key() {
    let mut view = saved("Trips", "label:travel");
    view.sort.dir = SortDir::Asc;
    view.group_by = Some(GroupKey::Star);
    let mut shell = Shell::default();
    show_kept(&mut shell, &view);
    let query = shell.query(50);
    assert_eq!(query.filter, without_bins(view.filter.clone()));
    assert_eq!(query.sort.dir, SortDir::Asc);
    assert_eq!(shell.grouping(), Grouping::Saved(GroupKey::Star));
    // The page's own menu, once chosen, wins.
    shell.group = GroupByDate::On;
    assert_eq!(shell.grouping(), Grouping::Page(GroupByDate::On));
    shell.group = GroupByDate::Off;
    // A search replaces the place, and with it the view's grouping and strip.
    shell.search = "lunch".to_owned();
    assert_eq!(shell.saved_view(), None);
    assert_eq!(shell.grouping(), Grouping::Page(GroupByDate::Off));
}

/// Bands of dates are bands of the date order: sorted by anything else, the list is not banded,
/// and the menu does not claim it is.
#[test]
fn a_list_sorted_by_something_else_is_not_grouped_by_date() {
    let mut shell = Shell {
        group: GroupByDate::On,
        ..Shell::default()
    };
    assert_eq!(shell.grouping(), Grouping::Page(GroupByDate::On));
    shell.sort_by(Order::By(Sort {
        property: Property::Sender,
        dir: SortDir::Asc,
    }));
    assert_eq!(shell.page_group(), GroupByDate::Off);
    assert_eq!(shell.grouping(), Grouping::Page(GroupByDate::Off));
    shell.sort_by(Order::By(crate::view::NEWEST_FIRST));
    assert_eq!(shell.grouping(), Grouping::Page(GroupByDate::On));
}

#[test]
fn keeping_a_view_shows_it_and_keeping_it_again_changes_it_in_place() {
    let mut shell = Shell {
        search: "label:travel".to_owned(),
        ..Shell::default()
    };
    let before = shell.places.len();
    let mut view = saved("Trips", "label:travel");
    show_kept(&mut shell, &view);
    assert_eq!(shell.places.len(), before + 1);
    assert_eq!(shell.selected, before, "the new view is shown");
    assert_eq!(shell.search, "", "the search it was made from is done with");
    view.name = "Journeys".to_owned();
    show_kept(&mut shell, &view);
    assert_eq!(
        shell.places.len(),
        before + 1,
        "an edit is not a second place"
    );
    assert_eq!(shell.places[before].name, "Journeys");
}

#[test]
fn forgetting_the_view_shown_goes_back_to_the_inbox_and_keeps_other_places_where_they_were() {
    let mut shell = Shell::default();
    let first = saved("One", "is:starred");
    let second = saved("Two", "is:unread");
    show_kept(&mut shell, &first);
    show_kept(&mut shell, &second);
    let two_at = shell.selected;
    // Showing the second, forget the first: the second is still what is shown.
    show_forgotten(&mut shell, first.id);
    assert_eq!(shell.places[shell.selected].name, "Two");
    assert_eq!(shell.selected, two_at - 1);
    // Forget the one shown: the inbox.
    show_forgotten(&mut shell, second.id);
    assert_eq!(shell.selected, 0);
    assert!(
        shell
            .places
            .iter()
            .all(|p| !matches!(p.source, Source::Saved(_)))
    );
}

#[test]
fn every_grouping_has_a_key_that_finds_it_again() {
    let choices = group_choices(&labels());
    for (key, _, group) in &choices {
        let found: Vec<_> = choices.iter().filter(|(k, _, _)| k == key).collect();
        assert_eq!(found.len(), 1, "{key} is not unique");
        assert_eq!(group_word(group.as_ref()), *key);
    }
    assert!(
        choices
            .iter()
            .any(|(_, name, _)| name == "Labelled Travel, and not")
    );
}

/// Sorting the list is kept where the place keeps itself: a mailbox's order under its key for
/// `settings.toml`, a view's on the view. A search, or Drafts, offers no sort and keeps none.
#[test]
fn a_sort_is_kept_by_the_place_it_sorts() {
    use crate::view::{NEWEST_FIRST, SortKept};
    let view = saved("Trips", "label:travel");
    let mut shell = Shell::default();
    assert_eq!(shell.query(50).sort, NEWEST_FIRST);
    let by_size = Sort {
        property: Property::Size,
        dir: SortDir::Desc,
    };
    let inbox = shell.places[0].id.clone();
    assert_eq!(
        shell.sort_by(Order::By(by_size)),
        Some(SortKept::Place(inbox.clone(), by_size))
    );
    assert_eq!(shell.sorts.get(&inbox), Some(&by_size));
    assert_eq!(shell.query(50).sort, by_size);
    // Another place keeps its own.
    shell.select(3);
    assert_eq!(shell.query(50).sort, NEWEST_FIRST);
    shell.select(0);
    assert_eq!(shell.query(50).sort, by_size);

    // A view is sorted on the view, and what keeps it is the view changed.
    show_kept(&mut shell, &view);
    let by_subject = Sort {
        property: Property::Subject,
        dir: SortDir::Asc,
    };
    let Some(SortKept::View(changed)) = shell.sort_by(Order::By(by_subject)) else {
        panic!("a view keeps its own order");
    };
    assert_eq!(changed.sort, by_subject);
    assert_eq!(changed.id, view.id);
    assert_eq!(shell.query(50).sort, by_subject);
    assert_eq!(shell.sorts.len(), 1, "no key for a view");

    // A search has its own order, newest first, which nothing keeps and the next search is rid
    // of.
    shell.search = "lunch".to_owned();
    assert_eq!(shell.query(50).sort, NEWEST_FIRST);
    assert_eq!(shell.sort_by(Order::By(by_size)), None);
    assert_eq!(shell.query(50).sort, by_size);
    assert_eq!(shell.sort_by(Order::Best), None);
    assert_eq!(shell.order(), Order::Best);
    shell.search.clear();
    assert_eq!(shell.query(50).sort, by_subject);
    shell.open_bar();
    shell.search = "dinner".to_owned();
    assert_eq!(shell.order(), Order::default());
}

/// A sort that could not be kept is put back: a place's order to what it was before, a view's
/// to the view's own.
#[test]
fn a_sort_that_was_not_kept_is_put_back() {
    use crate::view::NEWEST_FIRST;
    let by_size = Sort {
        property: Property::Size,
        dir: SortDir::Desc,
    };
    let by_subject = Sort {
        property: Property::Subject,
        dir: SortDir::Asc,
    };
    let mut shell = Shell::default();
    let before = shell.sort();
    let kept = shell.sort_by(Order::By(by_size)).expect("the inbox sorts");
    assert_eq!(shell.sort(), by_size);
    shell.unsort(&kept, before);
    assert_eq!(shell.sort(), NEWEST_FIRST);
    assert!(shell.sorts.is_empty(), "no key left for the default order");

    // A place that was sorted before goes back to that order, not to the default.
    shell.sort_by(Order::By(by_size));
    let kept = shell
        .sort_by(Order::By(by_subject))
        .expect("the inbox sorts");
    shell.unsort(&kept, by_size);
    assert_eq!(shell.sort(), by_size);

    let view = saved("Trips", "label:travel");
    show_kept(&mut shell, &view);
    let was = shell.sort();
    let kept = shell.sort_by(Order::By(by_subject)).expect("a view sorts");
    assert_eq!(shell.sort(), by_subject);
    shell.unsort(&kept, was);
    assert_eq!(shell.sort(), was);
}
