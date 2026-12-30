//! The parts of motion that need no window drawn: where a drag may drop, how an Undo pressed
//! before its action is done waits for it, and where a window's motion state is found.

use super::drag::{Drag, accepts, drop_op, view_kind};
use mail_domain::*;

#[test]
fn what_each_place_accepts() {
    let places = crate::view::default_places();
    let label = LabelId::generate();
    let cases: Vec<(&str, Option<Op>)> = vec![
        ("Inbox", Some(Op::Restore)),
        ("Archive", Some(Op::Archive)),
        ("Trash", Some(Op::Trash)),
        ("Spam", Some(Op::Spam)),
        // Saved searches and places nothing is filed into refuse.
        ("Starred", None),
        ("Pinned", None),
        ("History", None),
        ("Snoozed", None),
        ("Waiting", None),
        ("Sent", None),
        ("Drafts", None),
    ];
    for (name, want) in cases {
        let place = places
            .iter()
            .find(|place| crate::view::place_name(place) == name)
            .unwrap_or_else(|| panic!("no place {name}"));
        assert_eq!(drop_op(&view_kind(place)), want, "{name}");
    }
    let labelled = crate::view::Place {
        id: crate::view::PlaceId::Label(label),
        name: "spec".to_owned(),
        source: crate::view::Source::Mail(Filter::HasLabel(label)),
        unread: None,
    };
    assert_eq!(
        drop_op(&view_kind(&labelled)),
        Some(Op::Label(label, Membership::In))
    );
}

/// A row lights only the places its own menu would take it to: one in Trash is put back, not
/// archived, and nothing is lit where it already is.
#[test]
fn a_dragged_row_lights_the_places_it_can_go_from_where_it_is() {
    use mail_domain::OpKind::{Archive, Restore, Spam, Trash};
    let places = crate::view::default_places();
    let lit = |offered: &[OpKind]| {
        let drag = Drag::Live {
            on: On::Conversation(ThreadId::generate()),
            account: None,
            offered: offered.to_vec(),
            subject: String::new(),
            sender: String::new(),
            at: (0.0, 0.0),
            target: None,
        };
        ["Inbox", "Archive", "Trash", "Spam", "Starred"]
            .into_iter()
            .filter(|name| {
                places
                    .iter()
                    .any(|place| crate::view::place_name(place) == *name && accepts(&drag, place))
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(lit(&[Archive, Spam, Trash]), ["Archive", "Trash", "Spam"]);
    assert_eq!(lit(&[Restore, Spam]), ["Inbox", "Spam"]);
}

/// A folder takes mail of its own account and no other's, so only that folder lights.
#[test]
fn a_dragged_row_lights_folders_of_its_own_account_only() {
    let (home, work) = (
        AccountId::parse("home").unwrap(),
        AccountId::parse("work").unwrap(),
    );
    let on = On::Conversation(ThreadId::generate());
    let drag = Drag::Live {
        on,
        account: Some(home.clone()),
        offered: Vec::new(),
        subject: String::new(),
        sender: String::new(),
        at: (0.0, 0.0),
        target: None,
    };
    assert_eq!(crate::move_to::of(&drag, &home), Some(on));
    assert_eq!(crate::move_to::of(&drag, &work), None);
}

/// An Undo pressed before the write it means is done waits for it, and takes that gesture back,
/// not the one before; with nothing underway it is the stack's.
#[test]
fn an_undo_pressed_before_its_action_is_done_waits_for_it() {
    let mut underway = super::Underway::default();
    assert!(
        !underway.undo_pressed(),
        "nothing underway: the stack's undo"
    );
    let star = underway.asked();
    assert!(underway.undo_pressed(), "the action is not done: wait");
    assert!(underway.done(star), "done: the waiting undo is made now");
    assert!(!underway.done(star), "and only once");
    assert!(!underway.undo_pressed(), "nothing underway again");
}

/// An Undo is owed to the newest gesture asked, and made when that one is done, whichever
/// gesture the client finishes first: with a star and then a mute underway, a Ctrl-Z owes the
/// mute, so the star finishing last does not spend it on the star.
#[test]
fn an_undo_is_owed_to_the_newest_gesture_whichever_is_done_first() {
    let mut underway = super::Underway::default();
    let star = underway.asked();
    let mute = underway.asked();
    assert!(underway.undo_pressed());
    assert!(underway.done(mute), "the mute was owed the undo");
    assert!(!underway.done(star), "the star was not");

    let star = underway.asked();
    let mute = underway.asked();
    assert!(underway.undo_pressed());
    assert!(
        !underway.done(star),
        "the star finishing first owes nothing"
    );
    assert!(
        underway.done(mute),
        "the mute finishing last makes the undo"
    );
}

/// Two Undos pressed while two gestures are underway take one each, newest first.
#[test]
fn each_undo_waits_for_its_own_gesture() {
    let mut underway = super::Underway::default();
    let first = underway.asked();
    let second = underway.asked();
    assert!(underway.undo_pressed());
    assert!(underway.undo_pressed());
    assert!(
        !underway.undo_pressed(),
        "both are owed one: the third is the stack's"
    );
    assert!(underway.done(second));
    assert!(underway.done(first));
}

/// Tickets are handed on in the order they were asked, however the answers came: a gesture asked
/// second, answered first, waits for the one asked before it, so its undo goes on the stack
/// second.
#[test]
fn answers_are_handed_on_in_the_order_the_tickets_were_asked() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let seen = Rc::new(RefCell::new(Vec::new()));
    let handing = |n: u32| {
        let seen = Rc::clone(&seen);
        Box::new(move || seen.borrow_mut().push(n)) as Box<dyn FnOnce()>
    };
    assert!(super::Turns::idle());
    let (mut star, mut mute, mut trash) = (
        super::Turns::take(),
        super::Turns::take(),
        super::Turns::take(),
    );
    assert!(!super::Turns::idle());
    mute.run(handing(2));
    trash.run(handing(3));
    assert!(seen.borrow().is_empty(), "both wait for the first");
    star.run(handing(1));
    assert_eq!(*seen.borrow(), [1, 2, 3]);
    assert!(super::Turns::idle());

    // A turn given up (its task dropped) does not hold the ones after it.
    let (gone, mut next) = (super::Turns::take(), super::Turns::take());
    next.run(handing(4));
    assert_eq!(*seen.borrow(), [1, 2, 3]);
    drop(gone);
    assert_eq!(*seen.borrow(), [1, 2, 3, 4]);
}

/// The window's motion state, in a tree of its own.
mod in_a_window {
    use dioxus::prelude::*;

    #[component]
    fn Window() -> Element {
        super::super::use_motion();
        rsx! {}
    }

    fn app() -> Element {
        rsx! {
            Window {}
        }
    }

    /// What a task on the root scope says reaches the window's toast, whose state is made below it.
    #[test]
    fn the_window_s_motion_is_found_from_the_root_scope() {
        let mut dom = dioxus::core::VirtualDom::new(app);
        dom.rebuild_in_place();
        assert!(dom.in_scope(ScopeId::ROOT, || super::super::motion().is_some()));
    }
}
