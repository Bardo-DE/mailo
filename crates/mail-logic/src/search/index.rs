//! What a message is indexed as: the tokens the full-text index holds for it.

use mail_domain::Address;
use mail_domain::filter::search_tokens;

/// The indexed text of one message: every field [`mail_domain::Filter::Text`] searches, as
/// search tokens joined by spaces.
///
/// The subject, the sender's name and address, the name and address of each `To` and `Cc`
/// recipient, the body, and the name of each attachment, in that order. `Bcc` is never in it, so
/// nobody finds a thread by someone it was blind-copied to. The index and a query tokenize with
/// [`search_tokens`] alike, so the tokens an index holds are exactly the ones a query asks for.
pub fn message_index(
    subject: &str,
    from: Option<&Address>,
    to: &[Address],
    cc: &[Address],
    body: Option<&str>,
    attachment_names: &[&str],
) -> String {
    let mut fields: Vec<&str> = vec![subject];
    if let Some(from) = from {
        fields.extend(from.name.as_deref());
        fields.push(from.email.as_str());
    }
    for address in to.iter().chain(cc) {
        fields.extend(address.name.as_deref());
        fields.push(address.email.as_str());
    }
    fields.extend(body);
    fields.extend(attachment_names);
    fields
        .into_iter()
        .flat_map(search_tokens)
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(name: Option<&str>, email: &str) -> Address {
        Address {
            name: name.map(str::to_owned),
            email: email.parse().unwrap(),
        }
    }

    #[test]
    fn every_searched_field_is_in_the_tokens_in_order() {
        let from = person(Some("Ada Lovelace"), "ada@example.test");
        let to = [person(None, "bob@example.test")];
        let cc = [person(Some("Carol"), "carol@example.test")];
        let text = message_index(
            "Lunch Friday",
            Some(&from),
            &to,
            &cc,
            Some("Résumé attached"),
            &["invoice-2026.pdf"],
        );
        assert_eq!(
            text,
            "lunch friday ada lovelace ada example test bob example test carol carol example test \
             resume attached invoice 2026 pdf"
        );
    }

    #[test]
    fn a_message_with_nothing_to_say_has_the_tokens_of_its_subject() {
        assert_eq!(message_index("Hi", None, &[], &[], None, &[]), "hi");
        assert_eq!(message_index("", None, &[], &[], None, &[]), "");
    }
}
