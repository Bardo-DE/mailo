//! Whether a message came through a mailing list, as its headers say: it carries a `List-Id`
//! (RFC 2919) or a `List-Unsubscribe` (RFC 2369). Presence alone, whatever the value, which is
//! what a server's header search and Sieve's `exists` ask.

/// The header a header block carries when this client wrote it from a server's description of a
/// message that did not include the message's own headers: the list headers it lacks say
/// nothing. A sender who writes it can only make their own mail of unknown origin.
pub const PARTIAL_HEADERS: &str = "X-Mailo-Partial-Headers";

/// How much of a raw message is read for its list headers: enough for any header section, and
/// not the attachments behind it.
pub const HEAD: usize = 64 * 1024;

/// What is known of how one message reached the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Via {
    /// Through a mailing list.
    List,
    /// Not through one: its headers were read and name no list.
    Direct,
    /// Its headers have not been had.
    Unknown,
}

impl Via {
    /// Of a whole message, from the start of its raw bytes.
    pub fn of_message(head: &[u8]) -> Via {
        if names(head, &["List-Id", "List-Unsubscribe"]) {
            Via::List
        } else {
            Via::Direct
        }
    }

    /// Of a header block held on its own, which may say it is not the message's whole one
    /// ([`PARTIAL_HEADERS`]).
    pub fn of_headers(block: &[u8]) -> Via {
        match Via::of_message(block) {
            Via::Direct if names(block, &[PARTIAL_HEADERS]) => Via::Unknown,
            known => known,
        }
    }
}

/// Whether the header section at the start of `head` has a field by one of `names`.
fn names(head: &[u8], names: &[&str]) -> bool {
    header_fields(&String::from_utf8_lossy(head))
        .any(|(field, _)| names.iter().any(|name| field.eq_ignore_ascii_case(name)))
}

/// Each field of the header section at the start of `text`, name and first line of its value,
/// both trimmed. The section ends at the first empty line; folded lines are not fields.
pub fn header_fields(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.split('\n')
        .map(|line| line.trim_end_matches('\r'))
        .take_while(|line| !line.is_empty())
        .filter(|line| !line.starts_with([' ', '\t']))
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim(), value.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_is_named_by_either_header_in_the_header_section() {
        // (bytes, of a whole message, of a header block alone)
        let cases = [
            ("List-Id: <l.x.test>\r\n\r\nbody", Via::List, Via::List),
            (
                "list-unsubscribe:<mailto:u@x.test>\r\n\r\n",
                Via::List,
                Via::List,
            ),
            ("Precedence: bulk\r\n\r\n", Via::Direct, Via::Direct),
            (
                "From: a@x.test\r\n\r\nList-Id: <in the body>\r\n",
                Via::Direct,
                Via::Direct,
            ),
            (
                "Subject: a\r\n List-Id: folded\r\n\r\n",
                Via::Direct,
                Via::Direct,
            ),
            (
                "X-Mailo-Partial-Headers: yes\r\n\r\n",
                Via::Direct,
                Via::Unknown,
            ),
            (
                "X-Mailo-Partial-Headers: yes\r\nList-Id: <l>\r\n\r\n",
                Via::List,
                Via::List,
            ),
        ];
        for (bytes, whole, block) in cases {
            assert_eq!(Via::of_message(bytes.as_bytes()), whole, "{bytes:?}");
            assert_eq!(Via::of_headers(bytes.as_bytes()), block, "{bytes:?}");
        }
    }
}
