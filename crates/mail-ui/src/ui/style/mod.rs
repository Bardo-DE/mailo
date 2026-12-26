//! The shell's stylesheet: layout only.
//!
//! Real `.css` files, stitched at compile time and drawn by `ui_components::prelude::AppStyle`, which puts
//! them in the UI kit's `app` cascade layer (after `ds`, before the person's own `style.css`). What
//! these files hold is where mailo puts things (the window's grid, the reader's column, the
//! composer's page); how anything looks is the UI kit's: every colour, size, radius, weight, shadow
//! and duration is a token, every control a the UI kit component, every animation the UI kit's. The tests
//! below and `scripts/check-source.sh` hold the line; a rule that needs a value the UI kit has no token for is a request to the UI kit,
//! never a literal here.
//!
//! The order below is the cascade and is load-bearing. Each part keeps its sheet beside its code and
//! names its classes through the constants `stylance` makes of it (`css::..`), so a class with no
//! rule does not compile and a rule nothing draws is an unused constant.

stylance::import_style!(pub(in crate::ui) css, "shell.css");

/// Classes a rule here names for what is drawn elsewhere, so they are not constants of the
/// drawing code: the kit's Downloads button, in the sidebar's head, and
/// its split view's divider.
const _: &[&str] = &[css::downloads_hold, css::ds_split_divider];

/// The sheet, in the cascade's order: what the parts share, then the window's own rules, then each
/// part's. Joined once, on first use, and kept for the run.
pub(super) static STYLE: std::sync::LazyLock<&'static str> = std::sync::LazyLock::new(|| {
    Box::leak(
        [
            mail_ui_kit::style::PARTS,
            include_str!("shell.css"),
            crate::list::STYLE,
            crate::reader::STYLE,
            crate::compose::STYLE,
            crate::settings::STYLE,
        ]
        .concat()
        .into_boxed_str(),
    )
});

#[cfg(test)]
pub(in crate::ui) mod tests {
    use super::STYLE;

    /// Everything the window's markup is styled by: the UI kit's stylesheet, then mailo's.
    pub(in crate::ui) fn full_css() -> String {
        format!("{}\n{}", mail_ui_kit::kit::stylesheet(), *STYLE)
    }

    /// The custom properties mailo's own rules use that the stylesheet does not declare: the
    /// element that needs one carries it as an inline `style`, set from Rust beside the number it
    /// comes from (the window's root its sidebar width, the swiped sidebar its offset, and the UI
    /// kit's root the Space's ink and tint, a swatch its Space's colours, the last message's frame
    /// how tall its page is, the composer's format bar where the selection starts).
    const PER_ELEMENT: &[&str] = &[
        "--side-w",
        "--space-dx",
        "--page-height",
        "--selected-at",
        "--f-ink",
        "--f-solid",
        "--dot-c1",
        "--dot-c2",
        "--dot-c3",
    ];

    /// A `var()` nothing declares draws as though the declaration were not there, so a misspelt
    /// token is named here.
    #[test]
    fn every_variable_a_rule_reads_is_declared() {
        let css = full_css();
        let undeclared: std::collections::BTreeSet<&str> = STYLE
            .split("var(")
            .skip(1)
            .filter_map(|rest| rest.split([')', ',']).next())
            .map(str::trim)
            .filter(|name| !PER_ELEMENT.contains(name))
            .filter(|name| !css.contains(&format!("{name}:")))
            .collect();
        assert!(undeclared.is_empty(), "declared nowhere: {undeclared:?}");
    }

    /// mailo's stylesheet with its comments removed.
    fn uncommented() -> String {
        let mut css = String::new();
        let mut rest: &str = *STYLE;
        while let Some(start) = rest.find("/*") {
            css.push_str(&rest[..start]);
            rest = rest[start + 2..]
                .split_once("*/")
                .map_or("", |(_, after)| after);
        }
        css.push_str(rest);
        css
    }

    /// The declarations of the rule whose selector is exactly `selector`, comments removed.
    fn rule_body(selector: &str) -> String {
        uncommented()
            .split('}')
            .filter_map(|rule| rule.split_once('{'))
            .find(|(prelude, _)| prelude.trim() == selector)
            .map(|(_, body)| body.to_owned())
            .unwrap_or_default()
    }

    /// The `.rs` files under `src`, as (path, text) pairs, tests and fixtures left out: a file
    /// whose path says test or fixtures, and a file's text from its `#[cfg(test)]` on.
    fn shipped_sources() -> Vec<(std::path::PathBuf, String)> {
        fn walk(dir: &std::path::Path, found: &mut Vec<(std::path::PathBuf, String)>) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let name = path.to_string_lossy().to_lowercase();
                if path.is_dir() {
                    if !name.contains("fixtures") {
                        walk(&path, found);
                    }
                } else if name.ends_with(".rs")
                    && !name.contains("test")
                    && let Ok(text) = std::fs::read_to_string(&path)
                {
                    let shipped = text.split("#[cfg(test)]").next().unwrap_or("").to_owned();
                    found.push((path, shipped));
                }
            }
        }
        let mut found = Vec::new();
        walk(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut found,
        );
        found
    }

    /// Whether `line` writes a colour: `#rgb`, `#rgba`, `#rrggbb` or `#rrggbbaa`, or a colour
    /// function, inside a string.
    fn writes_a_colour(line: &str) -> bool {
        if ["rgb(", "rgba(", "hsl(", "hsla("]
            .iter()
            .any(|f| line.contains(f))
        {
            return true;
        }
        let bytes = line.as_bytes();
        let mut at = 0;
        while let Some(found) = line[at..].find('#') {
            let start = at + found + 1;
            let digits = bytes[start..]
                .iter()
                .take_while(|byte| byte.is_ascii_hexdigit())
                .count();
            let after = bytes.get(start + digits).copied();
            if [3, 4, 6, 8].contains(&digits)
                && !after.is_some_and(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            {
                return true;
            }
            at = start;
        }
        false
    }

    /// Colour rule: a colour literal is allowed in a frame sheet, in print and in a test, and
    /// there it is a named `const`. Nowhere in the window's code is a colour written in a string
    /// beside the code that uses it.
    #[test]
    fn colour_literals_are_named_consts_in_frame_and_print_sheets() {
        let mut off = Vec::new();
        for (path, text) in shipped_sources() {
            for (number, line) in text.lines().enumerate() {
                let code = line.trim_start();
                if code.starts_with("//") || code.contains("const ") {
                    continue;
                }
                if writes_a_colour(line) {
                    off.push(format!(
                        "{}:{}: {}",
                        path.display(),
                        number + 1,
                        line.trim()
                    ));
                }
            }
        }
        assert!(
            off.is_empty(),
            "colour literals not in a const:\n{}",
            off.join("\n")
        );
    }

    /// The scan finds what it is named for, and passes what it is not.
    #[test]
    fn the_colour_scan_reads_a_hex_and_not_a_fragment() {
        assert!(writes_a_colour(r##"let c = "#1d1d1f";"##));
        assert!(writes_a_colour(r##"let c = "#fff";"##));
        assert!(writes_a_colour(r#"let c = "rgba(0, 0, 0, .5)";"#));
        assert!(!writes_a_colour(r##"let h = "#top";"##));
        assert!(!writes_a_colour(r##"let n = "#53667";"##));
        assert!(!writes_a_colour("#[derive(Debug)]"));
    }

    /// The `.card` rule's declarations that matter. The window is the UI kit's `SplitView`, whose last
    /// pane takes what the others leave; without `min-width: 0` on the card a long subject widens
    /// the window past the screen. The card is paper, not frame: it resets the text colour to the
    /// paper's ink, or anything on it would inherit the frame's ink, which reads in one scheme and
    /// vanishes in the other.
    #[test]
    fn the_card_rule_shrinks_and_sets_its_ink() {
        // (what the rule must do, the declaration that does it)
        const CASES: &[(&str, &str)] = &[
            ("shrink", "min-width: 0"),
            (
                "reset the text colour to the paper's ink",
                "color: var(--ink)",
            ),
        ];
        let card = rule_body(".card");
        for (does, declaration) in CASES {
            assert!(
                card.contains(declaration),
                ".card must {does} ({declaration}): {card}"
            );
        }
        for property in ["box-shadow", "border-radius", "padding"] {
            assert!(
                !card.contains(&format!("{property}:")),
                "the window is flush, and .card sets {property}: {card}"
            );
        }
    }
}
