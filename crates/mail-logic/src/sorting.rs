//! What the list sorts a conversation's row by, from its newest message.

use mail_domain::Address;
use mail_domain::threading::sort_subject;

/// The subject and the sender a row sorts by, as the newest message gives them: the subject as
/// threading compares subjects, so "Re: Lunch" sorts beside "lunch", and the sender as a row
/// names them, lowercased, the empty string for none, which sorts before every named sender.
pub fn sort_keys(subject: &str, from: Option<&Address>) -> (String, String) {
    (
        sort_subject(subject),
        from.map_or_else(String::new, |from| from.shown().to_lowercase()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_sorts_beside_its_original_and_a_sender_by_the_name_a_row_shows() {
        let named = Address::named("Ada Lovelace", "ada@example.test".parse().unwrap());
        let bare = Address::new("Bob@Example.test".parse().unwrap());
        assert_eq!(
            sort_keys("Re: Fwd:  Lunch  today", Some(&named)),
            ("lunch today".to_owned(), "ada lovelace".to_owned())
        );
        assert_eq!(
            sort_keys("Lunch today", Some(&bare)).1,
            bare.email.as_str().to_lowercase()
        );
        assert_eq!(sort_keys("x", None).1, "");
    }
}
