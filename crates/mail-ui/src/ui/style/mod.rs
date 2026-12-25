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
    /// how tall its page is).
    const PER_ELEMENT: &[&str] = &[
        "--side-w",
        "--space-dx",
        "--page-height",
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

    /// Every declaration in the sheet as (selector, property, value). The sheet has no at-rules
    /// and no nesting, so a rule is the text up to its `}`.
    fn declarations() -> Vec<(String, String, String)> {
        let css = uncommented();
        let mut found = Vec::new();
        for rule in css.split('}') {
            let Some((selector, body)) = rule.split_once('{') else {
                continue;
            };
            for declaration in body.split(';') {
                if let Some((property, value)) = declaration.split_once(':') {
                    // A selector list is one declaration per selector, so a rule shared by
                    // several is found under each of them.
                    for each in selector.split(',') {
                        found.push((
                            each.trim().to_owned(),
                            property.trim().to_owned(),
                            value.trim().to_owned(),
                        ));
                    }
                }
            }
        }
        found
    }

    /// The values `property` takes in the rule for exactly `selector`.
    fn values_of(selector: &str, property: &str) -> Vec<String> {
        declarations()
            .into_iter()
            .filter(|(s, p, _)| s == selector && p == property)
            .map(|(.., value)| value)
            .collect()
    }

    /// The words of a value, calls kept whole: `var(--s-6) calc(a * b)` is two.
    fn words(value: &str) -> Vec<String> {
        let (mut words, mut word, mut depth) = (Vec::new(), String::new(), 0usize);
        for c in value.chars() {
            match c {
                '(' => depth += 1,
                ')' => depth = depth.saturating_sub(1),
                _ => {}
            }
            if c.is_whitespace() && depth == 0 {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            } else {
                word.push(c);
            }
        }
        if !word.is_empty() {
            words.push(word);
        }
        words
    }

    /// Whether `word` is a length written as a number of pixels or rems, `0` excepted.
    fn is_literal_length(word: &str) -> bool {
        let number = word.trim_start_matches('-');
        number.starts_with(|c: char| c.is_ascii_digit() || c == '.')
            && (number.ends_with("px") || number.ends_with("rem"))
    }

    /// Spacing rule: margin, padding, gap and offset are the spacing tokens (`--s-*`), `0`, or a
    /// proportion (`em`, `%`); never a pixel count. Typed in a number it is a size nobody chose.
    #[test]
    fn spacing_is_a_token_never_a_number() {
        const SPACING: &[&str] = &[
            "margin",
            "margin-top",
            "margin-right",
            "margin-bottom",
            "margin-left",
            "padding",
            "padding-top",
            "padding-right",
            "padding-bottom",
            "padding-left",
            "padding-inline",
            "gap",
            "row-gap",
            "column-gap",
            "top",
            "right",
            "bottom",
            "left",
            "inset",
        ];
        let off: Vec<_> = declarations()
            .into_iter()
            .filter(|(_, property, value)| {
                SPACING.contains(&property.as_str())
                    && words(value).iter().any(|word| is_literal_length(word))
            })
            .collect();
        assert!(off.is_empty(), "spacing written as a number: {off:#?}");
    }

    /// Spacing rule: a line is `--hair`, and any other border width is a spacing token. A bare
    /// `1px` blurs across two device pixels at a fractional scale.
    #[test]
    fn borders_are_hairs_or_steps() {
        let off: Vec<_> = declarations()
            .into_iter()
            .filter(|(_, property, _)| {
                property.starts_with("border") && !property.contains("radius")
            })
            .filter(|(.., value)| words(value).iter().any(|word| is_literal_length(word)))
            .collect();
        assert!(off.is_empty(), "border widths written as numbers: {off:#?}");
    }

    /// Shape rule: a box in the content is `--r-media`, a raised panel `--r-panel`; the only
    /// others are a pill, and the small marks inside text and controls.
    #[test]
    fn radii_are_media_panel_or_a_mark() {
        const SHAPES: &[&str] = &[
            "var(--r-media)",
            "var(--r-panel)",
            "var(--r-pill)",
            "var(--r-tiny)",
            "var(--r-micro)",
        ];
        let off: Vec<_> = declarations()
            .into_iter()
            .filter(|(_, property, value)| {
                property == "border-radius" && !SHAPES.contains(&value.as_str())
            })
            .collect();
        assert!(off.is_empty(), "radii off the rule sheet: {off:#?}");
    }

    /// Shape rule: an in-content card has `--shadow-1`, a sheet `--shadow-sheet`, a popover
    /// `--shadow-pop`; the window and its card have none (it is flush). The one other shadow is
    /// an inset ring, a drop target's outline, drawn in spacing steps.
    #[test]
    fn shadows_are_the_three_and_the_window_has_none() {
        let off: Vec<_> = declarations()
            .into_iter()
            .filter(|(_, property, value)| {
                property == "box-shadow"
                    && ![
                        "var(--shadow-1)",
                        "var(--shadow-sheet)",
                        "var(--shadow-pop)",
                    ]
                    .contains(&value.as_str())
                    && !value.starts_with("inset 0 0 0 var(--s-2) var(--")
            })
            .collect();
        assert!(off.is_empty(), "shadows off the rule sheet: {off:#?}");
        for selector in [".app", ".card"] {
            for property in ["box-shadow", "border-radius", "padding"] {
                assert_eq!(
                    values_of(selector, property),
                    Vec::<String>::new(),
                    "the window is flush: {selector} sets {property}"
                );
            }
        }
    }

    /// Colour rule: the stylesheet names no colour. A hex, a colour function or a named colour in
    /// a property that paints is a value nobody can retheme; the UI kit's tokens are the palette.
    #[test]
    fn the_stylesheet_names_no_colour() {
        const PAINTS: &[&str] = &[
            "color",
            "background",
            "background-color",
            "border",
            "border-top",
            "border-right",
            "border-bottom",
            "border-left",
            "border-color",
            "outline",
            "caret-color",
            "box-shadow",
            "text-decoration-color",
            "fill",
            "stroke",
        ];
        const NAMED: &[&str] = &[
            "white", "black", "red", "green", "blue", "gray", "grey", "orange", "yellow",
        ];
        let off: Vec<_> = declarations()
            .into_iter()
            .filter(|(_, property, value)| {
                PAINTS.contains(&property.as_str())
                    && (value.contains('#')
                        || ["rgb", "hsl", "oklch", "color-mix"]
                            .iter()
                            .any(|function| value.contains(function))
                        || words(value)
                            .iter()
                            .any(|word| NAMED.contains(&word.as_str())))
            })
            .collect();
        assert!(off.is_empty(), "colours written as literals: {off:#?}");
    }

    /// Colour rule: the ink ladder. Text is `--ink` (content), `--ink-soft` (labels) or
    /// `--ink-faint` (metadata); a status says a fact in `--danger` or `--warn`; the frame's own
    /// ink is the sidebar's. And state is the UI kit's: nothing here dims by opacity but to fade a part
    /// in or out (0 and 1), so hover, pressed, disabled and selected are drawn by the UI kit alone.
    #[test]
    fn ink_is_a_ladder_and_state_is_not_an_opacity() {
        const INKS: &[&str] = &[
            "var(--ink)",
            "var(--ink-soft)",
            "var(--ink-faint)",
            "var(--danger)",
            "var(--warn)",
            "var(--f-ink)",
            "var(--accent-text)",
        ];
        let off: Vec<_> = declarations()
            .into_iter()
            .filter(|(_, property, value)| property == "color" && !INKS.contains(&value.as_str()))
            .collect();
        assert!(off.is_empty(), "text in an ink off the ladder: {off:#?}");
        let dimmed: Vec<_> = declarations()
            .into_iter()
            .filter(|(_, property, value)| {
                property == "opacity" && !["0", "1"].contains(&value.as_str())
            })
            .collect();
        assert!(dimmed.is_empty(), "state drawn by opacity: {dimmed:#?}");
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

    /// Type rule: sizes are the scale's tokens, and the scale in use is a closed set. A new size
    /// is a step added here on purpose, not a token reached for because it was near. The sizes
    /// mailo's rules once took from beside the scale (`--fs-small`, `--fs-note`, `--fs-eyebrow`,
    /// `--fs-body`, `--fs-caption`) are metadata, and metadata is `--fs-help`.
    #[test]
    fn every_font_size_is_a_step_of_the_scale() {
        const SCALE: &[&str] = &[
            "var(--fs-display)",   // a display title, 26
            "var(--fs-subject)",   // a reader's and a composer's subject, 20
            "var(--fs-heading)",   // a heading written in a message
            "var(--fs-heading-3)", // a sub-heading written in a message
            "var(--fs-title)",     // a pane's title, 16
            "var(--fs-base)",      // a small heading written in a message
            "var(--fs-reading)",   // message text, 14
            "var(--fs-control)",   // a control's text, 13
            "var(--fs-meta)",      // code, 12.5
            "var(--fs-help)",      // metadata (Footnote)
        ];
        let off: Vec<_> = declarations()
            .into_iter()
            .filter(|(_, property, value)| {
                property == "font-size" && !SCALE.contains(&value.as_str())
            })
            .collect();
        assert!(off.is_empty(), "font sizes off the scale: {off:#?}");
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
    }
}
