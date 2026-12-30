//! Every word the window shows, by kind: one module per kind, each with its case rule.
//!
//! A caller names the word by its kind, never through a re-export: `copy::menus::MARK_AS_READ`,
//! `copy::aria::SYNC_NOW`, `copy::status::downloading(3, 40)`. So the kind is read where the word
//! is used, and a word used as two kinds (a button and its tooltip) is two constants that may
//! differ.
//!
//! - A fixed word is a `pub const NAME: &str`.
//! - A word with values in it is a small `pub fn` that takes the values and returns a `String`.
//! - Ellipsis is written `…` and the apostrophe `’`, as characters, so a search finds them.
//!
//! The case rules (each module repeats its own): Title Case for buttons, menu items, tooltips,
//! titles and the accessible names of controls ("Mark as Read", "New Space", "Sync Now");
//! sentence case for sentences: toasts, help, errors, status lines and the body of a
//! confirmation. A header is one or two words ("Drafts", not "Drafts put aside").
//!
//! A failure opens with "Couldn’t" and what was asked for, and its reason is a sentence of its own
//! after it ([`because`]). A confirmation says what was done and has no full stop; a failure, and
//! anything of two sentences, ends with one. Verbs are short: "can’t", "isn’t", "wasn’t". `…` is
//! on the words of a button or a menu item that asks for something more before it acts.
//!
//! What is not here is held to a ratchet: `./scripts/check-copy.sh` counts the visible literals
//! still written elsewhere in the window (scripts/copy-literals.txt), and fails when one is added.
//! Tests name a word by its constant here, so rewording it does not break them.

pub mod aria;
pub mod confirm;
pub mod controls;
pub mod empty;
pub mod errors;
pub mod facts;
pub mod fields;
pub mod headers;
pub mod help;
pub mod menus;
pub mod status;
pub mod suggest;
pub mod titles;
pub mod toasts;
pub mod tooltips;
pub mod warnings;

/// `said`, then why as a sentence of its own: "Couldn’t save your draft. The disk is full."
/// `said` has no full stop. An empty `why` is left out.
pub fn because(said: &str, why: &str) -> String {
    match sentence(why) {
        why if why.is_empty() => format!("{said}."),
        why => format!("{said}. {why}"),
    }
}

/// A reason as a sentence, capital and full stop, from words in any case, with a full stop or
/// without. Nothing stays nothing.
pub fn sentence(why: &str) -> String {
    let why = why.trim().trim_end_matches('.');
    let word = why.split_whitespace().next().unwrap_or(why);
    // An address, a file's name and mailo's own keep the case they are written in.
    let kept = word.starts_with("mailo") || !word.chars().all(|c| c.is_alphabetic() || c == '’');
    let mut letters = why.chars();
    match letters.next() {
        None => String::new(),
        // What ends in a question or a quotation has its own end.
        Some(_) if why.ends_with(['?', '!', '…']) => why.to_owned(),
        Some(first) if !kept => format!("{}{}.", first.to_uppercase(), letters.as_str()),
        Some(_) => format!("{why}."),
    }
}

#[cfg(test)]
mod tests {
    use super::because;

    #[test]
    fn a_reason_is_a_sentence_of_its_own() {
        for (why, said) in [
            ("the disk is full", "Couldn’t do that. The disk is full."),
            ("The disk is full.", "Couldn’t do that. The disk is full."),
            (
                "ada@example.test is gone",
                "Couldn’t do that. ada@example.test is gone.",
            ),
            (
                "mailo’s files are busy",
                "Couldn’t do that. mailo’s files are busy.",
            ),
            ("", "Couldn’t do that."),
        ] {
            assert_eq!(because("Couldn’t do that", why), said, "{why:?}");
        }
    }
}
