//! Lane 9: contacts, where they are in the window. ⌘K's Import Contacts… brings a vCard in
//! through the file dialog; a group made as `mailo contacts group` makes one expands in To; and
//! a sender is renamed from their name in the reader, by Edit Contact… in its right-click menu.

use mail_core::contacts::groups;
use mail_ui_kit::pick::Ask as DialogAsk;
use mail_ui_model::copy;

use super::drive::{Drive as _, Key, PRIMARY};
use super::list::STORE_READERS;
use super::look::chips;
use super::window::{Window, panel_row, panel_settled};

const CARD: &str =
    "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Lin Wei\r\nEMAIL:lin@example.test\r\nEND:VCARD\r\n";

/// ⌘K, `command` typed, and its row picked.
fn command(window: &mut Window, command: &str) {
    window.press(&[PRIMARY], Key::Char('k'), 1);
    window.until("⌘K opens the panel", |h| {
        h.count(".ds-search-card input") == 1
    });
    window.type_text(command);
    let what = format!("the panel offers {command}");
    window.until(&what, |h| {
        panel_settled(h) && panel_row(h, command).is_some()
    });
    let n = panel_row(&window.harness, command).unwrap_or_default();
    window.click(&format!(".ds-search-card-rows .ds-menu > :nth-child({n})"));
}

#[test]
fn a_vcard_imports_from_the_command_panel_and_a_group_expands_in_to() {
    crate::lane(async move {
        // The group, as `mailo contacts group` makes it: the window has no page for groups.
        let mut window = Window::open(async |store| {
            mail_core::fixtures::in_write!(store, |write| {
                let team = groups::create(&mut write, "Team").await.expect("the group");
                for address in ["ada@example.test", "grace@example.test"] {
                    groups::add(&mut write, &team.id, address)
                        .await
                        .expect("a member");
                }
            });
        })
        .await;
        let card = window.file("lin.vcf", CARD.as_bytes());
        window.answer(vec![card]);

        command(&mut window, "Import Contacts\u{2026}");
        window
            .until_stored("the card is in the book", async |client| {
                client
                    .stored()
                    .contact("lin@example.test")
                    .await
                    .is_ok_and(|found| found.is_some())
            })
            .await;
        assert_eq!(window.asked(), [DialogAsk::Cards]);
        let lin = window
            .client
            .stored()
            .contact("lin@example.test")
            .await
            .expect("the book reads")
            .expect("the card was imported");
        assert_eq!(lin.name.as_deref(), Some("Lin Wei"));

        // A new message: Team in To offers the group, and Enter puts both in.
        window.press(&[], Key::Char('c'), 1);
        window.until("c opens a composer with To ready", |h| {
            h.is_focused(".cpage .c-pin input")
        });
        window.type_text("Team");
        window.until("To offers the group", |h| {
            h.count(".ds-menu .ds-menu-item") > 0
        });
        window.press(&[], Key::Enter, 1);
        let to = ".c-props [data-row=to]";
        window.until("both are in To", |h| {
            chips(h, to) == 2
                && h.text_of(to)
                    .is_some_and(|to| to.contains("Ada Lovelace") && to.contains("Grace Hopper"))
        });
    });
}

#[test]
fn a_sender_is_renamed_from_their_name_in_the_reader() {
    crate::lane(async move {
        let mut window = Window::open(async |_| {}).await;
        window.open_subject("Flight to the conference");
        let name = ".msg-head [data-row=from] .person-name";
        window.until("the reader names the sender", |h| h.count(name) >= 1);
        let at = window.centre(name);
        window
            .harness
            .press(at, ui_components::base::press::PointerButton::Secondary);
        window.menu_item(copy::menus::EDIT_CONTACT);
        window.until("the editor asks for the name", |h| {
            h.is_focused("[data-ask=contact] input")
        });
        // The field starts with the name the mail gave: once it shows it, select it all and type
        // over it.
        // What opening the message wrote (it is read now) redraws the reader under the editor,
        // and a redraw while the field's text is selected loses the selection: let it land first.
        window
            .until_stored("what opening it wrote has landed", async |client| {
                client.source().quiet()
            })
            .await;
        window.until("the field shows the name the mail gave", |h| {
            h.attr("[data-ask=contact] input", "value").as_deref() == Some("Ada Lovelace")
        });
        // Typed with no pause after the chord: the window redraws a few more times as the editor
        // settles, and a redraw in the pause would lose the selection too.
        window.harness.chord(&[PRIMARY], Key::Char('a'));
        window.type_text("Ada King");
        window.until("the field holds the new name", |h| {
            h.attr("[data-ask=contact] input", "value").as_deref() == Some("Ada King")
        });
        window.press(&[], Key::Enter, 1);
        window
            .until_stored("the book holds the new name", async |client| {
                client
                    .stored()
                    .contact("ada@example.test")
                    .await
                    // A failed read is a book without the name, and the wait goes on.
                    .ok()
                    .flatten()
                    .and_then(|contact| contact.name)
                    .is_some_and(|name| name == "Ada King")
            })
            .await;
        window.until("the editor closes", |h| h.count("[data-ask=contact]") == 0);
    });
}

/// Return and Tab while the book is still being asked about the last letters are about what is
/// typed, not who the menu offered for the first one: an address is taken as it is, and a name
/// waits for its answer.
#[test]
fn return_or_tab_before_the_book_answers_is_about_what_is_typed() {
    for (case, first, rest, key, want) in [
        ("an address", "a", "sa@example.test", Key::Enter, "asa"),
        ("a name, Return", "a", "lan", Key::Enter, "Alan"),
        ("a name, Tab", "a", "lan", Key::Tab, "Alan"),
    ] {
        crate::lane(async move {
            let mut window = Window::open(async |_| {}).await;
            window.press(&[], Key::Char('c'), 1);
            window.until("c opens a composer with To ready", |h| {
                h.is_focused(".cpage .c-pin input")
            });
            window.type_text(first);
            window.until("To offers somebody", |h| {
                h.count(".ds-menu .ds-menu-item") > 0
            });

            // Every connection the store reads on, taken: the book cannot answer.
            let mut readers = Vec::new();
            for _ in 0..STORE_READERS {
                readers.push(window.store.read().await.expect("a reader"));
            }
            window.type_text(rest);
            window.press(&[], key, 1);
            drop(readers);

            let to = ".c-props [data-row=to]";
            window.until("one person is in To", |h| chips(h, to) == 1);
            let said = window.text(to);
            assert!(
                said.contains(want),
                "{case}: somebody else is in To: {said}"
            );
            window.until("no menu is left", |h| h.count(".ds-menu") == 0);
        });
    }
}
