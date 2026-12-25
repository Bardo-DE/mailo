//! The characters that override the order text is drawn in, which a sender can hide in a name to
//! make it read as another.

/// `text` without the bidirectional embeddings, overrides and isolates (U+202A to U+202E,
/// U+2066 to U+2069). The marks that only nudge a neutral character (LRM, RLM, ALM) stay:
/// Hebrew and Arabic mail uses them.
pub fn strip_overrides(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::strip_overrides;
    use crate::mime::parse;

    #[test]
    fn overrides_go_and_marks_and_letters_stay() {
        let cases = [
            ("invoice\u{202E}txt.exe", "invoicetxt.exe"),
            ("\u{2067}Ada\u{2069}", "Ada"),
            ("שלום\u{200F}!", "שלום\u{200F}!"),
            ("plain", "plain"),
        ];
        for (given, want) in cases {
            assert_eq!(strip_overrides(given), want, "{given:?}");
        }
    }

    #[test]
    fn a_name_and_a_subject_cannot_reorder_what_is_read() {
        let parsed = parse(
            "From: \"\u{202E}knab\" <eve@example.test>\r\n\
             Subject: invoice\u{202E}txt.exe\r\n\r\nHi.\r\n"
                .as_bytes(),
        )
        .unwrap();
        assert_eq!(parsed.from.unwrap().name.as_deref(), Some("knab"));
        assert_eq!(parsed.subject, "invoicetxt.exe");
    }
}
