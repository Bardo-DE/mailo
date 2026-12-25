//! Lane 23: writing with an input method, and writing right to left.

use super::body::composing;
use super::drive::{Drive, Key};
use super::hands::ms;

/// The composer's To field.
const TO: &str = ".c-props [*|data-row=to] .c-pin input";
/// The people on the To line.
const CHIPS: &str = ".c-props [*|data-row=to] .ds-chip";
/// The composer's Subject field.
const SUBJECT: &str = ".c-title input";

#[test]
fn a_key_an_input_method_is_composing_with_neither_commits_nor_closes() {
    crate::lane(async move {
        let mut window = composing().await;
        window.click(TO);
        window.type_text("ada@example.test");
        window.harness.ime_start();
        window.harness.ime_update("ni", 2);
        window.press(&[], Key::Enter, 1);
        window.harness.advance(ms(300));
        assert_eq!(
            window.harness.count(CHIPS),
            0,
            "Return took the candidate and committed the recipient too"
        );
        window.press(&[], Key::Escape, 1);
        window.harness.advance(ms(300));
        assert_eq!(
            window.harness.count(".cpage .c-body"),
            1,
            "Escape cancelled the composition and closed the composer too"
        );
    });
}

#[test]
fn a_full_width_comma_from_an_input_method_ends_a_recipient() {
    crate::lane(async move {
        let mut window = composing().await;
        window.click(TO);
        window.type_text("ada@example.test");
        window.harness.ime_start();
        window.harness.ime_update("，", "，".len());
        window.harness.ime_commit("，");
        window.harness.ime_end();
        window.until("Ada is in To", |h| h.count(CHIPS) == 1);
    });
}

/// Expected to fail: the renderer drops the preedit when its field loses the keyboard, where a
/// browser keeps it as text.
#[test]
fn leaving_a_field_keeps_what_was_being_composed() {
    crate::lane(async move {
        let mut window = composing().await;
        window.click(SUBJECT);
        window.harness.ime_start();
        window.harness.ime_update("にほん", "にほん".len());
        window.harness.advance(ms(100));
        assert_eq!(
            // A field with nothing in it may have no `value` at all.
            window.harness.attr(SUBJECT, "value").unwrap_or_default(),
            "",
            "half-composed text reached the page, where autosave would store it"
        );
        window.click(".c-body");
        window.harness.advance(ms(300));
        assert_eq!(
            window.harness.attr(SUBJECT, "value").as_deref(),
            Some("にほん")
        );
    });
}

#[test]
fn a_hebrew_paragraph_is_set_and_walked_right_to_left() {
    crate::lane(async move {
        let mut window = composing().await;
        window.type_text("שלום");
        window.harness.advance(ms(100));
        assert_eq!(
            window.harness.attr(".c-body > p", "dir").as_deref(),
            Some("rtl")
        );
        let line = window.harness.rect(".c-body > p").expect("the paragraph");
        let caret = window.harness.rect(".c-caret").expect("no caret is drawn");
        assert!(
            caret.origin.x.0 > line.origin.x.0 + line.size.width.0 / 2.0,
            "the line is not set from the right: the caret {caret:?} in {line:?}"
        );
        // The right arrow goes back a letter.
        window.press(&[], Key::Right, 1);
        window.type_text("א");
        window.until("the letter lands before the last", |h| {
            h.text_of(".c-body > p").as_deref() == Some("שלואם")
        });
    });
}
