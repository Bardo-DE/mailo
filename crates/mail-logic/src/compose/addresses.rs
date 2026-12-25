//! The recipient box: addresses written as a person types them, and back.
//!
//! The grammar lives with the type, in [`Address`]; these are the box's two directions.

use mail_domain::{Address, ParseAddressError};

/// Render addresses back into something a text box can hold.
pub fn join_addresses(list: &[Address]) -> String {
    Address::join(list)
}

/// Parse a recipient box into addresses. See [`Address::parse_list`] for what it accepts.
pub fn parse_addresses(input: &str) -> Result<Vec<Address>, ParseAddressError> {
    Address::parse_list(input)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addr(name: Option<&str>, email: &str) -> Address {
        Address {
            name: name.map(str::to_owned),
            email: email.parse().unwrap(),
        }
    }

    #[test]
    fn a_recipient_box_accepts_the_shapes_people_type() {
        assert_eq!(
            parse_addresses("ada@example.test").unwrap(),
            vec![addr(None, "ada@example.test")]
        );
        assert_eq!(
            parse_addresses("Ada Lovelace <ada@example.test>").unwrap(),
            vec![addr(Some("Ada Lovelace"), "ada@example.test")]
        );
        // Quoted display names are what other clients paste in.
        assert_eq!(
            parse_addresses("\"Lovelace, Ada\" <ada@example.test>").unwrap(),
            vec![addr(Some("Lovelace, Ada"), "ada@example.test")]
        );
    }

    #[test]
    fn the_box_splits_between_recipients_and_nowhere_else() {
        const CASES: &[(&str, &str, &[&str])] = &[
            // Every other client writes "Last, First" this way, so this arrives by paste
            // constantly. Splitting here turns one recipient into two, one of which is no address.
            (
                "a comma inside a display name",
                "\"Lovelace, Ada\" <ada@x.test>, bob@x.test",
                &["ada@x.test", "bob@x.test"],
            ),
            (
                "a separator inside the address",
                "<a;b@x.test>",
                &["a;b@x.test"],
            ),
            ("commas", "a@x.test, b@x.test", &["a@x.test", "b@x.test"]),
            // Outlook produces semicolons. A user pasting from it should not have to know.
            (
                "semicolons",
                "a@x.test; b@x.test",
                &["a@x.test", "b@x.test"],
            ),
            // The box is parsed on every keystroke to show errors. If "a@x.test," were an error,
            // the composer would shout at the user while they type the second recipient.
            ("a trailing comma", "a@x.test,", &["a@x.test"]),
            ("stray commas", "  ,, a@x.test , ,", &["a@x.test"]),
            ("nothing", "", &[]),
            ("only spaces", "   ", &[]),
        ];
        for (case, typed, want) in CASES {
            let parsed = parse_addresses(typed).unwrap();
            let emails: Vec<String> = parsed.iter().map(|a| a.email.to_string()).collect();
            assert_eq!(emails, *want, "{case}");
        }
        let parsed = parse_addresses("\"Lovelace, Ada\" <ada@x.test>, bob@x.test").unwrap();
        assert_eq!(parsed[0].name.as_deref(), Some("Lovelace, Ada"));
    }

    #[test]
    fn something_that_is_not_an_address_is_an_error_not_a_guess() {
        // Dropping it makes the recipient vanish; appending a default domain sends to someone
        // the user did not name. Both are silent, which is what makes them worse than an error.
        for bad in ["ada", "ada@", "@example.test", "a@b@c", "ada example.test"] {
            assert!(
                parse_addresses(bad).is_err(),
                "{bad:?} was accepted as an address"
            );
        }
    }

    #[test]
    fn a_bad_entry_fails_the_whole_box_rather_than_half_of_it() {
        // Sending to "everyone I could parse" is the failure mode this prevents.
        let err = parse_addresses("good@x.test, nonsense, other@x.test")
            .unwrap_err()
            .to_string();
        assert!(err.contains("nonsense"), "{err}");
    }

    #[test]
    fn one_mailbox_twice_is_one_recipient() {
        let parsed = parse_addresses("Ada <ada@x.test>, ADA@X.TEST").unwrap();
        assert_eq!(parsed.len(), 1, "{parsed:?}");
        // The first spelling wins, so the display name the user typed survives.
        assert_eq!(parsed[0].name.as_deref(), Some("Ada"));
    }

    #[test]
    fn what_the_box_shows_parses_back_to_what_it_held() {
        let original = vec![
            addr(Some("Ada Lovelace"), "ada@example.test"),
            addr(None, "bob@example.test"),
        ];
        assert_eq!(
            parse_addresses(&join_addresses(&original)).unwrap(),
            original
        );
    }
}
