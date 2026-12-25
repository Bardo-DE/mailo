//! A message's colours in a dark window.
//!
//! [`drawing_of`] decides, from the message as it came, how it can be drawn; [`toned`] writes a
//! frame's document for one tone, with the other tone's colours kept beside them, so a window
//! changes tone by exchanging the two in the document it already holds. Neither is asked by
//! printing, replying, forwarding, quoting or View Source: those read the message.
//!
//! An adapted message is recoloured by what each colour is for ([`Role`]), not by which element
//! it lands on: every ink is made at least [`INK_LEAST`] bright and every ground at most
//! [`GROUND_MOST`], in relative luminance. So whatever the cascade puts on whatever, text on a
//! ground is at least 4.5:1 ([`CONTRAST`]), and no selector needs matching here. Hue is kept
//! (Oklab), and chroma as far as the lightness allows. A sender's text hidden in its ground's
//! own colour (white on white) is therefore *shown* in the dark: hiding by colour never
//! survives, and nothing visible in the light is hidden. Text a sender hid by `display`,
//! `visibility`, size or a transparent ink stays hidden.
//!
//! Pictures are never recoloured. One drawn dark on a transparent ground is given a light ground
//! of its own by the window ([`needs_plate`]).

use crate::reader::{escape_html, markup};
use color::{Oklab, OpaqueColor, Srgb, parse_color};
use cssparser::{ParseError, Parser, SourcePosition, Token};

/// Which of the two a frame is drawn in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Tone {
    /// The sender's colours.
    #[default]
    Light,
    Dark,
}

impl Tone {
    /// The value of [`TONE_MARK`] on a document showing this tone.
    pub const fn word(self) -> &'static str {
        match self {
            Tone::Light => "light",
            Tone::Dark => "dark",
        }
    }
}

/// How a message can be drawn in a dark window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Drawing {
    /// Its colours are recoloured; one that sets none takes the window's page and ink.
    Adapted,
    /// It has dark rules of its own (`prefers-color-scheme: dark`), and is drawn by them.
    Own,
    /// It cannot be recoloured safely, so it stays on its light page.
    Light,
}

/// The attribute of a toned document's root element that names the tone it shows.
pub const TONE_MARK: &str = "data-mailo-tone";
/// The attribute of a `<style>` element that holds its sheet in the tone not shown, and the start
/// of the attribute that holds another attribute's value in that tone ([`other_of`]).
pub const OTHER: &str = "data-mailo-other";
/// The attributes a tone changes.
pub const TONED: [&str; 3] = ["style", "bgcolor", "color"];
/// The mark of the frame's own page sheet, which is recoloured even under [`Drawing::Own`].
pub(crate) const PAGE_SHEET: &str = "data-mailo-page";
/// The mark of a sheet of the frame's own whose colours no tone changes.
pub(crate) const KEPT_SHEET: &str = "data-mailo-keep";

/// The attribute that holds `name`'s value in the tone not shown.
pub fn other_of(name: &str) -> String {
    format!("{OTHER}-{name}")
}

/// The dark page: the window's `--surface` in its dark scheme.
const PAGE: [u8; 3] = [0x2a, 0x2a, 0x2a];
/// The most relative luminance a ground keeps in the dark.
const GROUND_MOST: f32 = 0.072;
/// The least relative luminance an ink keeps in the dark.
const INK_LEAST: f32 = 0.52;
/// The contrast the two bounds give between them, at least (WCAG 2, AA for body text).
pub const CONTRAST: f32 = 4.5;
/// A rule or an edge this far from grey is a fill of the sender's (a button drawn with
/// borders), and is darkened as a ground is.
const CHROMATIC: f32 = 0.06;
/// What a picture drawn dark on a transparent ground stands on.
pub const PLATE: &str = "#e8e8e8";
/// How deep a sheet's blocks are followed.
const DEPTH: u32 = 64;

/// What a colour is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Text, and what is drawn as text is.
    Ink,
    /// What text sits on.
    Ground,
    /// A rule or an edge.
    Line,
}

/// `rgb`'s relative luminance.
pub fn luminance(rgb: [u8; 3]) -> f32 {
    OpaqueColor::<Srgb>::new(rgb.map(|c| f32::from(c) / 255.0)).relative_luminance()
}

fn oklab(rgb: [u8; 3]) -> [f32; 3] {
    OpaqueColor::<Srgb>::new(rgb.map(|c| f32::from(c) / 255.0))
        .convert::<Oklab>()
        .components
}

/// The sRGB colour of lightness `l` and as much of the chroma `a`, `b` as sRGB holds there.
fn in_gamut(l: f32, a: f32, b: f32) -> [u8; 3] {
    let at = |kept: u8| {
        let scale = f32::from(kept) / 10.0;
        OpaqueColor::<Oklab>::new([l, a * scale, b * scale])
            .convert::<Srgb>()
            .components
    };
    let components = (0..=10)
        .rev()
        .map(at)
        .find(|c| c.iter().all(|c| (-0.001..=1.001).contains(c)))
        .unwrap_or_else(|| at(0)); // a grey is the closest there is at this lightness
    // clamped to a byte first
    components.map(|c| (c * 255.0).round().clamp(0.0, 255.0) as u8)
}

/// The first colour from lightness `from` on, in steps of `step`, keeping `a` and `b`, that
/// `fits`.
fn towards(
    from: f32,
    step: f32,
    [a, b]: [f32; 2],
    fits: impl Fn([u8; 3]) -> bool,
) -> Option<[u8; 3]> {
    (0..=100_u8)
        .map(|k| (from + f32::from(k) * step).clamp(0.0, 1.0))
        .map(|l| in_gamut(l, a, b))
        .find(|rgb| fits(*rgb))
}

/// `rgb` as it is drawn in the dark, for what it is for.
pub fn darkened(rgb: [u8; 3], role: Role) -> [u8; 3] {
    let [l, a, b] = oklab(rgb);
    let page = oklab(PAGE)[0];
    match role {
        Role::Ink if luminance(rgb) >= INK_LEAST => rgb,
        Role::Ink => towards(0.975 - 0.22 * l, 0.01, [a, b], |it| {
            luminance(it) >= INK_LEAST
        })
        .unwrap_or([255; 3]), // white is as bright as an ink can be
        Role::Ground if luminance(rgb) <= GROUND_MOST => rgb,
        Role::Ground => towards(page + (1.0 - l) * 0.45, -0.01, [a, b], |it| {
            luminance(it) <= GROUND_MOST
        })
        .unwrap_or([0; 3]), // black is as dark as a ground can be
        Role::Line if a.hypot(b) > CHROMATIC => darkened(rgb, Role::Ground),
        Role::Line => in_gamut(page + (1.0 - l) * 0.6, a, b),
    }
}

/// `text`, a CSS colour, as red, green, blue and alpha.
fn parsed(text: &str) -> Option<([u8; 3], f32)> {
    // What is no colour has none to change.
    let [r, g, b, alpha] = parse_color(text).ok()?.to_alpha_color::<Srgb>().components;
    // clamped to a byte first
    let byte = |c: f32| (c * 255.0).round().clamp(0.0, 255.0) as u8;
    Some(([byte(r), byte(g), byte(b)], alpha.clamp(0.0, 1.0)))
}

/// The colour `rgb`, `alpha` written for the dark, or `None` when it stays as written. An ink
/// that shows at all is made opaque, or its ground would show through it; a transparent one
/// stays so.
fn recoloured(rgb: [u8; 3], alpha: f32, role: Role) -> Option<String> {
    if alpha == 0.0 {
        return None;
    }
    let dark = darkened(rgb, role);
    let kept = if role == Role::Ink { 1.0 } else { alpha };
    if dark == rgb && kept == alpha {
        return None;
    }
    let [r, g, b] = dark;
    let opacity = if kept < 1.0 {
        // within 0 to 1
        format!("{:02x}", (kept * 255.0).round() as u8)
    } else {
        String::new()
    };
    Some(format!("#{r:02x}{g:02x}{b:02x}{opacity}"))
}

/// What reading a message's CSS found out about it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Facts {
    /// Something that cannot be recoloured: a background picture or gradient, a filter or a
    /// blend, a colour that is not one that can be read.
    opaque: bool,
    /// A dark rule sets a ground.
    dark_ground: bool,
    /// A dark rule sets an ink.
    dark_ink: bool,
    /// A ground is set outside the dark rules.
    ground: bool,
}

impl Facts {
    fn and(self, other: Facts) -> Facts {
        Facts {
            opaque: self.opaque || other.opaque,
            dark_ground: self.dark_ground || other.dark_ground,
            dark_ink: self.dark_ink || other.dark_ink,
            ground: self.ground || other.ground,
        }
    }
}

/// What a walk over CSS changes.
#[derive(Debug, Clone, Copy)]
struct Edit {
    /// Whether colours are made dark ones.
    recolour: bool,
    /// The scheme `prefers-color-scheme` queries are answered as, whatever the frame's is.
    scheme: Tone,
}

/// A sheet's rules, or a block's declarations.
#[derive(Debug, Clone, Copy)]
enum Context {
    Rules,
    Declarations,
}

/// The at-rules whose block holds rules.
const GROUPING: [&str; 5] = ["media", "supports", "layer", "container", "scope"];
/// The colour functions that can be read.
const COLOUR_FUNCTIONS: [&str; 10] = [
    "rgb", "rgba", "hsl", "hsla", "hwb", "lab", "lch", "oklab", "oklch", "color",
];
/// What may stand in a colour property beside a colour: lengths reckoned.
const LENGTHS: [&str; 4] = ["calc", "min", "max", "clamp"];
/// The system's own colours, which follow the scheme of the frame and not of the message.
const SYSTEM: [&str; 10] = [
    "canvas",
    "canvastext",
    "linktext",
    "buttonface",
    "buttontext",
    "field",
    "fieldtext",
    "window",
    "windowtext",
    "graytext",
];

fn role_of(property: &str) -> Option<Role> {
    match property {
        "color"
        | "-webkit-text-fill-color"
        | "-webkit-text-stroke"
        | "-webkit-text-stroke-color"
        | "text-decoration"
        | "text-decoration-color" => Some(Role::Ink),
        "background" | "background-color" | "text-shadow" | "box-shadow" => Some(Role::Ground),
        _ if property.starts_with("border") || property.starts_with("outline") => Some(Role::Line),
        _ => None,
    }
}

fn is_picture(property: &str) -> bool {
    matches!(
        property,
        "background" | "background-image" | "border-image" | "border-image-source"
    )
}

/// One walk over one piece of CSS, writing what it changes.
struct Walk {
    edit: Edit,
    facts: Facts,
    out: String,
    /// Where `out` has been copied up to.
    copied: SourcePosition,
    /// How many dark rules the walk is inside.
    dark: u32,
    depth: u32,
}

/// `css`, read as `context`, as `edit` changes it, and what was found in it.
fn walked(css: &str, context: Context, edit: Edit) -> (String, Facts) {
    let mut parser = Parser::new(css);
    let mut walk = Walk {
        edit,
        facts: Facts::default(),
        out: String::with_capacity(css.len()),
        copied: parser.position(),
        dark: 0,
        depth: 0,
    };
    walk.read(&mut parser, context);
    let copied = walk.copied;
    walk.out.push_str(parser.slice_from(copied));
    (walk.out, walk.facts)
}

impl Walk {
    fn read(&mut self, parser: &mut Parser<'_>, context: Context) {
        match context {
            Context::Rules => self.rules(parser),
            Context::Declarations => self.declarations(parser),
        }
    }

    /// Write `new` in place of what was read from `from` to where the parser is.
    fn replace(&mut self, parser: &Parser<'_>, from: SourcePosition, new: &str) {
        self.out.push_str(parser.slice(self.copied..from));
        self.out.push_str(new);
        self.copied = parser.position();
    }

    /// Run `inside` over the block just opened. Past [`DEPTH`] it is not entered, and what it
    /// holds counts as what cannot be read.
    fn nested<'i>(
        &mut self,
        parser: &mut Parser<'i>,
        inside: impl FnOnce(&mut Self, &mut Parser<'i>),
    ) {
        if self.depth >= DEPTH {
            self.facts.opaque = true;
            return;
        }
        self.depth += 1;
        let read = parser.parse_nested_block(|inner| {
            inside(self, inner);
            while inner.next().is_ok() {}
            Ok::<(), ParseError<()>>(())
        });
        self.facts.opaque |= read.is_err();
        self.depth -= 1;
    }

    fn rules(&mut self, parser: &mut Parser<'_>) {
        while let Ok(token) = parser.next().cloned() {
            match token {
                Token::AtKeyword(name) => {
                    let media = name.eq_ignore_ascii_case("media");
                    let grouping = GROUPING.iter().any(|it| name.eq_ignore_ascii_case(it));
                    let Some(dark) = self.prelude(parser, media) else {
                        continue;
                    };
                    self.dark += u32::from(dark);
                    let inside = if grouping {
                        Context::Rules
                    } else {
                        Context::Declarations
                    };
                    self.nested(parser, |walk, inner| walk.read(inner, inside));
                    self.dark -= u32::from(dark);
                }
                Token::CurlyBracketBlock => self.nested(parser, Self::declarations),
                _ => {}
            }
        }
    }

    /// Read an at-rule's prelude: `None` when it has no block, else whether it asks for the
    /// dark scheme.
    fn prelude(&mut self, parser: &mut Parser<'_>, media: bool) -> Option<bool> {
        let mut dark = false;
        loop {
            let from = parser.position();
            // The sheet ended before the rule's block.
            let token = parser.next_including_whitespace_and_comments().ok()?;
            match token.clone() {
                Token::Semicolon => return None,
                Token::CurlyBracketBlock => return Some(dark),
                Token::ParenthesisBlock if media => dark |= self.condition(parser, from),
                _ => {}
            }
        }
    }

    /// Read the bracketed media condition just opened at `from`: whether it, or one inside it,
    /// asks for the dark scheme. A scheme asked for is answered by [`Edit::scheme`].
    fn condition(&mut self, parser: &mut Parser<'_>, from: SourcePosition) -> bool {
        let mut asked = None;
        let mut dark = false;
        self.nested(parser, |walk, inner| {
            let start = inner.state();
            asked = scheme_asked(inner);
            if asked.is_some() {
                return;
            }
            inner.reset(&start);
            loop {
                let from = inner.position();
                match inner.next_including_whitespace_and_comments().cloned() {
                    Ok(Token::ParenthesisBlock) => dark |= walk.condition(inner, from),
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
        });
        if let Some(asked) = asked {
            // A width every frame has, or none does.
            let answer = if asked == self.edit.scheme {
                "(min-width:0px)"
            } else {
                "(min-width:999999999px)"
            };
            self.replace(parser, from, answer);
            dark |= asked == Tone::Dark;
        }
        dark
    }

    fn declarations(&mut self, parser: &mut Parser<'_>) {
        while let Ok(token) = parser.next().cloned() {
            match token {
                Token::Ident(name) => {
                    let start = parser.state();
                    if matches!(parser.next(), Ok(Token::Colon)) {
                        self.value(parser, &name.to_ascii_lowercase());
                    } else {
                        parser.reset(&start);
                    }
                }
                // A nested rule's block.
                Token::CurlyBracketBlock => self.nested(parser, Self::declarations),
                _ => {}
            }
        }
    }

    /// Read `property`'s value, through its `;`.
    fn value(&mut self, parser: &mut Parser<'_>, property: &str) {
        let role = role_of(property);
        let picture = is_picture(property);
        loop {
            let from = parser.position();
            let Ok(token) = parser.next_including_whitespace_and_comments().cloned() else {
                return;
            };
            match token {
                Token::Semicolon => return,
                Token::UnquotedUrl(_) | Token::BadUrl(_) => self.facts.opaque |= picture,
                Token::Function(name) => {
                    let name = name.to_ascii_lowercase();
                    self.nested(parser, |_, _| {});
                    self.facts.opaque |= property == "filter";
                    if COLOUR_FUNCTIONS.contains(&name.as_str()) {
                        if let Some(role) = role {
                            self.colour(parser, from, role);
                        }
                    } else if picture && (name == "url" || name.ends_with("gradient")) {
                        self.facts.opaque = true;
                    } else if role.is_some() && !LENGTHS.contains(&name.as_str()) {
                        // `var()`, `color-mix()`, `light-dark()`: no telling what colour.
                        self.facts.opaque = true;
                    }
                }
                Token::Hash(_) | Token::IDHash(_) => {
                    if let Some(role) = role {
                        self.colour(parser, from, role);
                    }
                }
                Token::Ident(word) => {
                    let word = word.to_ascii_lowercase();
                    match property {
                        "color-scheme" if self.edit.recolour && word == "light" => {
                            self.replace(parser, from, "dark");
                        }
                        "mix-blend-mode" => self.facts.opaque |= word != "normal",
                        "filter" => self.facts.opaque |= word != "none",
                        "background-clip" | "-webkit-background-clip" => {
                            self.facts.opaque |= word == "text";
                        }
                        _ => {}
                    }
                    if let Some(role) = role {
                        if SYSTEM.contains(&word.as_str()) {
                            self.facts.opaque = true;
                        } else if parsed(&word).is_some() {
                            self.colour(parser, from, role);
                        }
                    }
                }
                Token::CurlyBracketBlock => {
                    // A selector's `a:hover {`, read as a declaration until here.
                    self.nested(parser, Self::declarations);
                    return;
                }
                Token::ParenthesisBlock | Token::SquareBracketBlock => {
                    self.nested(parser, |_, _| {});
                }
                _ => {}
            }
        }
    }

    /// The colour read from `from` to where the parser is.
    fn colour(&mut self, parser: &Parser<'_>, from: SourcePosition, role: Role) {
        let Some((rgb, alpha)) = parsed(parser.slice_from(from)) else {
            self.facts.opaque = true;
            return;
        };
        if alpha > 0.0 {
            match (role, self.dark > 0) {
                (Role::Ground, true) => self.facts.dark_ground = true,
                (Role::Ground, false) => self.facts.ground = true,
                (Role::Ink, true) => self.facts.dark_ink = true,
                _ => {}
            }
        }
        if self.edit.recolour
            && let Some(dark) = recoloured(rgb, alpha, role)
        {
            self.replace(parser, from, &dark);
        }
    }
}

/// The scheme a media feature `prefers-color-scheme: …` asks for, when that is what `parser`
/// holds.
fn scheme_asked(parser: &mut Parser<'_>) -> Option<Tone> {
    let named = matches!(parser.next(), Ok(Token::Ident(name)) if name.eq_ignore_ascii_case("prefers-color-scheme"));
    if !named || !matches!(parser.next(), Ok(Token::Colon)) {
        return None;
    }
    match parser.next() {
        Ok(Token::Ident(word)) if word.eq_ignore_ascii_case("dark") => Some(Tone::Dark),
        Ok(Token::Ident(word)) if word.eq_ignore_ascii_case("light") => Some(Tone::Light),
        _ => None,
    }
}

/// An attribute's value as written, its character references read: the ones a serializer
/// writes.
fn read_value(written: &str) -> String {
    written
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", "\u{a0}")
        .replace("&amp;", "&")
}

/// A `bgcolor` or `color` attribute's colour: CSS's forms, and hex digits without their `#`.
fn attribute_colour(value: &str) -> Option<([u8; 3], f32)> {
    let value = value.trim();
    parsed(value).or_else(|| {
        let bare = matches!(value.len(), 3 | 6) && value.bytes().all(|b| b.is_ascii_hexdigit());
        bare.then(|| parsed(&format!("#{value}"))).flatten()
    })
}

/// How `html`, a message as it came, can be drawn in a dark window.
///
/// [`Drawing::Own`] when its dark rules set a ground, or set an ink over a message that sets no
/// ground of its own: a lone swap of logos in a dark rule would leave a white page. A
/// `color-scheme` it only declares changes nothing, as it brings no colours.
pub fn drawing_of(html: &str) -> Drawing {
    let read = Edit {
        recolour: false,
        scheme: Tone::Light,
    };
    let mut facts = Facts::default();
    markup::rewrite_texts(html, |tag, text| {
        if let Some(sheet) = text.filter(|_| tag.name() == "style") {
            facts = facts.and(walked(sheet, Context::Rules, read).1);
        }
        if let Some(style) = tag.attr("style") {
            facts = facts.and(walked(&read_value(style), Context::Declarations, read).1);
        }
        for name in ["bgcolor", "color", "text"] {
            let Some(value) = tag.attr(name).filter(|value| !value.trim().is_empty()) else {
                continue;
            };
            let colour = attribute_colour(&read_value(value));
            facts.opaque |= colour.is_none();
            facts.ground |= name == "bgcolor" && colour.is_some();
        }
        facts.opaque |= tag
            .attr("background")
            .is_some_and(|picture| !picture.trim().is_empty());
        None
    });
    if facts.dark_ground || (facts.dark_ink && !facts.ground) {
        Drawing::Own
    } else if facts.opaque {
        Drawing::Light
    } else {
        Drawing::Adapted
    }
}

/// `document`, a frame's ([`frame_of`](crate::reader::frame_of)), showing `tone`, with what the
/// other tone would show kept beside it ([`OTHER`]).
///
/// The sender's dark rules are answered here and not by the frame's scheme, so a light frame in
/// a dark window is light.
pub fn toned(document: &str, drawing: Drawing, tone: Tone) -> String {
    // What the two tones show of one piece of CSS or one colour: light, then dark.
    let pair = |css: &str, context: Context, ours: bool| {
        let light = Edit {
            recolour: false,
            scheme: Tone::Light,
        };
        let dark = match drawing {
            Drawing::Light => light,
            Drawing::Own => Edit {
                recolour: ours,
                scheme: if ours { Tone::Light } else { Tone::Dark },
            },
            Drawing::Adapted => Edit {
                recolour: true,
                scheme: Tone::Light,
            },
        };
        (walked(css, context, light).0, walked(css, context, dark).0)
    };
    let shown_of = |(light, dark): (String, String)| match tone {
        Tone::Light => (light, dark),
        Tone::Dark => (dark, light),
    };
    markup::rewrite_texts(document, |tag, text| {
        let mut new = tag.clone();
        let mut changed = false;
        let mut sheet = None;
        if tag.name() == "html" {
            new.set(TONE_MARK, tone.word());
            changed = true;
        }
        if let Some(css) = text.filter(|_| tag.name() == "style" && tag.attr(KEPT_SHEET).is_none())
        {
            let ours = tag.attr(PAGE_SHEET).is_some();
            let (shown, other) = shown_of(pair(css, Context::Rules, ours));
            if shown != other {
                new.set(OTHER, &escape_html(&other));
                changed = true;
            }
            if shown != css {
                sheet = Some(shown);
                changed = true;
            }
        }
        for name in TONED {
            let Some(written) = tag.attr(name) else {
                continue;
            };
            let value = read_value(written);
            let (light, dark) = if name == "style" {
                pair(&value, Context::Declarations, false)
            } else {
                let dark = attribute_colour(&value)
                    .filter(|_| drawing == Drawing::Adapted)
                    .and_then(|(rgb, alpha)| {
                        let role = if name == "bgcolor" {
                            Role::Ground
                        } else {
                            Role::Ink
                        };
                        recoloured(rgb, alpha, role)
                    });
                (value.clone(), dark.unwrap_or_else(|| value.clone())) // unchanged in the dark
            };
            let (shown, other) = shown_of((light, dark));
            if shown != other {
                new.set(&other_of(name), &escape_html(&other));
                changed = true;
            }
            if shown != value {
                new.set(name, &escape_html(&shown));
                changed = true;
            }
        }
        changed.then(|| (new.written(), sheet))
    })
}

/// Whether a picture of `rgba` pixels would be lost on the dark page: some of it transparent,
/// and what is drawn dark. A light logo, an opaque photograph and an empty spacer are not.
pub fn needs_plate(rgba: &[u8]) -> bool {
    /// How many pixels are looked at, at most.
    const SAMPLES: usize = 40_000;
    let pixels = rgba.len() / 4;
    let (mut clear, mut drawn, mut light) = (0_u32, 0_u32, 0.0_f32);
    for &[r, g, b, a] in rgba
        .as_chunks::<4>()
        .0
        .iter()
        .step_by(pixels.div_ceil(SAMPLES).max(1))
    {
        if a < 128 {
            clear += 1;
        } else {
            drawn += 1;
            light += luminance([r, g, b]);
        }
    }
    // under 3:1 against the page, and at least a twentieth of the picture clear
    drawn > 0 && clear * 20 > clear + drawn && light / (drawn as f32) < 0.17
}

#[cfg(test)]
#[path = "tone_tests.rs"]
mod tests;
