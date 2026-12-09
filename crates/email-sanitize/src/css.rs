//! The sender's CSS, kept for a sealed frame with everything that could reach the network or
//! run taken out.
//!
//! The frame's own network refuses what the reader did not consent to, so this is the second
//! wall, not the first: a renderer that fetched whatever CSS named would still be handed nothing
//! to fetch. The CSS is tokenized with `cssparser` (the tokenizer the renderer's own engine
//! uses, so an escape such as `u\72l(` is decoded here exactly as it would be there) and written
//! back token by token, leaving out:
//! - every function that takes a URL or a string that is one (`url()`, `src()`, `image()`,
//!   `image-set()`, `cross-fade()`, `element()`, `paint()`, `attr()` and their vendor forms) and
//!   an unquoted `url(...)` token, each written as `none`, and `expression()`, which an old
//!   engine ran as code;
//! - `@import` rules, which load another sheet;
//! - declarations of `behavior` and `-moz-binding`, matched as a declaration's property name,
//!   never inside a selector or a longer name;
//! - declarations of `position: fixed` and `position: sticky`: a sender's element that stays
//!   where the reader's own interface would be could pose as it. `absolute` and `relative` stay:
//!   the frame is a box of its own, and they place nothing outside it;
//! - comments, bad tokens, `<!--`/`-->` and a bare `<`: CSS has no use for them, and a `<` is
//!   the only way a sheet's text could read as markup. A `<` inside a string is written escaped;
//! - what nests past [`Limits::max_css_depth`](crate::Limits::max_css_depth): the declaration or
//!   rule holding it is dropped.
//!
//! With a reserved prefix (`app-`), an identifier, an `#id` or a class that starts with it is
//! written with an `x-` before it, and an attribute selector that names its stem (`app`) anywhere
//! (as its tokens decode) is written as one no element has (`[x-app]`), so no rule of the
//! sender's reaches an element of the program's own by its name.
//!
//! Strings and identifiers are written back with `cssparser`'s serializer, so `content: "\2022"`
//! survives as the bullet it names.
//!
//! Background images a sender laid out in CSS are therefore never shown, even after the reader
//! allows remote images: only an `<img>`'s address is on the consented list.

use cssparser::{
    ParseError, Parser, ParserState, ToCss, Token, TokenSerializationType, serialize_identifier,
    serialize_string,
};
use std::borrow::Cow;

/// Functions whose arguments name something to fetch or run. Each call becomes `none`.
///
/// `attr()` is here because CSS Values 5 lets it build a `<url>` from an attribute the sender
/// wrote.
const FETCHING: &[&str] = &[
    "url",
    "src",
    "image",
    "image-set",
    "-webkit-image-set",
    "cross-fade",
    "-webkit-cross-fade",
    "element",
    "-moz-element",
    "-moz-image-rect",
    "-webkit-canvas",
    "-webkit-attr",
    "paint",
    "attr",
    "alphaimageloader",
    "expression",
];

/// Properties that are code in some engine: the whole declaration goes.
const RUNNING: &[&str] = &["behavior", "-moz-binding", "-ms-behavior"];

/// `position` values that stay where they are put whatever the page scrolls or holds.
const PINNED: &[&str] = &["fixed", "sticky", "-webkit-sticky"];

/// At-rules whose block holds rules rather than declarations.
const GROUPING: &[&str] = &[
    "media",
    "supports",
    "document",
    "-moz-document",
    "layer",
    "container",
    "scope",
    "starting-style",
    "keyframes",
    "-webkit-keyframes",
];

/// What a run of CSS is: a sheet's rules, a block's declarations (a `style` attribute is one),
/// or the inside of a function or a bracket.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Context {
    Rules,
    Declarations,
    Value,
}

/// The names a program keeps for itself: the `app-` of `app-inset`, and what `app` alone means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Prefix {
    /// ASCII lower case, ending in `-` or `_`.
    text: String,
    /// `text` without its trailing punctuation.
    stem: String,
}

impl Prefix {
    /// `raw`, when it is a prefix: ASCII letters, digits, `-` and `_`, starting with a letter or
    /// digit and ending in `-` or `_`.
    pub(crate) fn new(raw: &str) -> Option<Prefix> {
        let text = raw.to_ascii_lowercase();
        let stem = text.trim_end_matches(['-', '_']).to_owned();
        let valid = !stem.is_empty()
            && stem.len() < text.len()
            && stem.starts_with(|c: char| c.is_ascii_alphanumeric())
            && text
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
        valid.then_some(Prefix { stem, text })
    }

    /// Whether `name` is one of the program's own: it starts with the prefix, in any case.
    pub(crate) fn owns(&self, name: &str) -> bool {
        name.get(..self.text.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(&self.text))
    }

    /// Whether the decoded `text` holds the stem as the start of a name: at its end or before a
    /// character that cannot continue a word.
    fn says(&self, text: &str) -> bool {
        let lower = text.to_ascii_lowercase();
        lower.match_indices(&self.stem).any(|(at, _)| {
            lower
                .get(at + self.stem.len()..)
                .and_then(|rest| rest.chars().next())
                .is_none_or(|next| !next.is_alphanumeric())
        })
    }
}

/// What a scrub is told besides the CSS.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Settings<'a> {
    pub(crate) prefix: Option<&'a Prefix>,
    pub(crate) max_depth: usize,
}

/// Whether `css` has nothing the walk would change: no escape, no `<`, no at-rule, no comment, no
/// function or url token, and neither code-running property. Most inline styles are like this.
/// `position:` is let through only when it is not followed by a pinned value.
fn plainly_safe(css: &str, cx: &Settings<'_>) -> bool {
    !css.bytes()
        .any(|b| matches!(b, b'\\' | b'<' | b'@' | b'(' | b'/'))
        && !RUNNING.iter().any(|name| contains_ci(css, name))
        && !contains_ci(css, "position")
        && !cx
            .prefix
            .is_some_and(|prefix| contains_ci(css, &prefix.stem))
}

fn contains_ci(hay: &str, needle: &str) -> bool {
    let needle = needle.as_bytes();
    !needle.is_empty()
        && hay
            .as_bytes()
            .windows(needle.len())
            .any(|w| w.eq_ignore_ascii_case(needle))
}

/// `css`, read as `context`, with nothing in it that fetches or runs.
pub(crate) fn scrub<'a>(css: &'a str, context: Context, cx: &Settings<'_>) -> Cow<'a, str> {
    if plainly_safe(css, cx) {
        return Cow::Borrowed(css);
    }
    let mut parser = Parser::new(css);
    let mut out = Out {
        css: String::with_capacity(css.len()),
        last: TokenSerializationType::Nothing,
        depth: 0,
        overflow: false,
    };
    walk(&mut parser, context, &mut out, cx);
    if out.overflow {
        // Nested past the limit with no declaration or rule round it to drop: nothing is kept.
        return Cow::Owned(String::new());
    }
    Cow::Owned(out.css)
}

/// The scrubbed CSS, and the kind of the token written last.
///
/// The walk drops tokens (comments, `<`, `<!--`) and writes some anew (`none`, a number in its
/// shortest form), so two tokens can end up side by side that the parser would read back as one:
/// `a/**/b` would become the identifier `ab`, `a` before `.0` the identifier `a0`. Each write
/// puts the empty comment `/**/` between two such tokens, as CSS's own serializer does, so a
/// second scrub reads the tokens the first one wrote.
struct Out {
    css: String,
    last: TokenSerializationType,
    /// How many brackets and functions are open.
    depth: usize,
    /// A block nested past the limit was skipped; whoever holds the declaration or rule it was
    /// in drops that.
    overflow: bool,
}

impl Out {
    /// Write `text`, the serialization of one token of kind `kind`.
    fn token(&mut self, kind: TokenSerializationType, text: &str) {
        if self.last.needs_separator_when_before(kind) {
            self.css.push_str("/**/");
        }
        self.css.push_str(text);
        self.last = kind;
    }

    /// Take back everything written since `mark`, and the overflow that asked for it.
    fn rewind(&mut self, mark: usize) {
        self.css.truncate(mark);
        self.last = TokenSerializationType::Nothing;
        self.overflow = false;
    }
}

/// Write `parser`'s tokens, read as `context`, into `out`.
fn walk(parser: &mut Parser<'_>, context: Context, out: &mut Out, cx: &Settings<'_>) {
    // A declaration starts at the head of a block and after each `;`.
    let mut declaration_start = true;
    // The at-keyword the rule being read began with, until its block or `;`.
    let mut at_rule: Option<String> = None;
    // Where the declaration or rule being written began in `out`, to take it back whole.
    let mut mark = out.css.len();
    while let Ok(token) = parser.next_including_whitespace_and_comments().cloned() {
        if out.overflow && context == Context::Value {
            // Nested past the limit below here: whoever holds the declaration drops it all.
            break;
        }
        match &token {
            Token::WhiteSpace(space) => {
                out.token(token.serialization_type(), space);
                continue;
            }
            Token::Comment(_)
            | Token::CDO
            | Token::CDC
            | Token::BadString(_)
            | Token::Delim('<') => {
                continue;
            }
            _ => {}
        }
        match context {
            Context::Rules => match &token {
                Token::AtKeyword(name) if name.eq_ignore_ascii_case("import") => {
                    skip_declaration(parser);
                    continue;
                }
                Token::AtKeyword(name) => at_rule = Some(name.to_ascii_lowercase()),
                Token::Semicolon => at_rule = None,
                Token::CurlyBracketBlock => {
                    let inner = match at_rule.take() {
                        Some(name) if GROUPING.contains(&name.as_str()) => Context::Rules,
                        _ => Context::Declarations,
                    };
                    block(parser, '{', '}', inner, out, cx);
                    if out.overflow {
                        out.rewind(mark);
                    } else {
                        mark = out.css.len();
                    }
                    continue;
                }
                _ => {}
            },
            Context::Declarations => {
                if declaration_start
                    && let Token::Ident(name) = &token
                    && (RUNNING
                        .iter()
                        .any(|running| name.eq_ignore_ascii_case(running))
                        || (name.eq_ignore_ascii_case("position") && pinned(parser)))
                {
                    skip_declaration(parser);
                    continue;
                }
                declaration_start = matches!(token, Token::Semicolon);
                if matches!(token, Token::CurlyBracketBlock) {
                    // A nested rule's block (`&:hover { ... }`).
                    block(parser, '{', '}', Context::Declarations, out, cx);
                    if out.overflow {
                        out.rewind(mark);
                    } else {
                        mark = out.css.len();
                    }
                    declaration_start = true;
                    continue;
                }
            }
            Context::Value => {}
        }
        write(parser, &token, out, cx);
        if out.overflow && context != Context::Value {
            // A bracket in this declaration or rule's own words nested too deep: the rest of it
            // is passed over with it.
            out.rewind(mark);
            match context {
                Context::Declarations => {
                    skip_declaration(parser);
                    declaration_start = true;
                }
                _ => {
                    skip_rule(parser);
                    at_rule = None;
                }
            }
            continue;
        }
        if matches!(token, Token::Semicolon) && context != Context::Value {
            mark = out.css.len();
        }
    }
}

/// Whether the declaration just started, whose name was `position`, gives it a pinned value.
/// The parser is put back where it was.
fn pinned(parser: &mut Parser<'_>) -> bool {
    let state: ParserState = parser.state();
    let hit = matches!(parser.next(), Ok(Token::Colon))
        && matches!(
            parser.next(),
            Ok(Token::Ident(value)) if PINNED.iter().any(|pinned| value.eq_ignore_ascii_case(pinned))
        );
    parser.reset(&state);
    hit
}

/// Whether the bracket block just opened names one of the program's own, by what its tokens say
/// once decoded (`a\70p` is `app`): an identifier or string that holds the stem not followed by
/// a letter or digit, so `app-inset` and the prefix `app` match and `apple` does not. The block
/// is read through and the parser put back where it was, so it is still the caller's to read.
/// Best-effort: a name split across two selectors or built by a substring match
/// (`[class*=pp-ins]`) is not seen, which is why a program's own elements should also carry
/// their rules inline. A block nested past the limit counts as naming one.
fn names_own(parser: &mut Parser<'_>, prefix: &Prefix, max_depth: usize, depth: usize) -> bool {
    fn read(inner: &mut Parser<'_>, prefix: &Prefix, max_depth: usize, depth: usize) -> bool {
        let mut named = false;
        while let Ok(token) = inner.next_including_whitespace_and_comments().cloned() {
            match &token {
                Token::Ident(text) | Token::QuotedString(text) => named |= prefix.says(text),
                Token::ParenthesisBlock
                | Token::SquareBracketBlock
                | Token::CurlyBracketBlock
                | Token::Function(_) => {
                    if depth >= max_depth {
                        // Not entered: the parser steps over the block on the next read.
                        return true;
                    }
                    named |= inner
                        .parse_nested_block(|nested| {
                            Ok::<bool, ParseError<()>>(read(nested, prefix, max_depth, depth + 1))
                        })
                        .unwrap_or(false);
                }
                _ => {}
            }
        }
        named
    }
    let state = parser.state();
    let named = parser
        .parse_nested_block(|inner| {
            Ok::<bool, ParseError<()>>(read(inner, prefix, max_depth, depth + 1))
        })
        .unwrap_or(false);
    parser.reset(&state);
    named
}

/// Write one token that is not structure the walk itself reads.
fn write(parser: &mut Parser<'_>, token: &Token<'_>, out: &mut Out, cx: &Settings<'_>) {
    match token {
        Token::Ident(name) | Token::IDHash(name) | Token::Hash(name)
            if cx.prefix.is_some_and(|prefix| prefix.owns(name)) =>
        {
            let mut ident = String::with_capacity(name.len() + 3);
            if !matches!(token, Token::Ident(_)) {
                ident.push('#');
            }
            ident.push_str("x-");
            #[expect(
                clippy::let_underscore_must_use,
                reason = "writing to a `String` cannot fail"
            )]
            let _ = serialize_identifier(name, &mut ident);
            out.token(token.serialization_type(), &unmarked(&ident));
        }
        Token::Function(name) if FETCHING.iter().any(|f| name.eq_ignore_ascii_case(f)) => {
            out.token(TokenSerializationType::Ident, "none");
            #[expect(
                clippy::let_underscore_must_use,
                reason = "a fetching function is dropped whole: its arguments are skipped and not read"
            )]
            let _ = parser.parse_nested_block(|_| Ok::<(), ParseError<()>>(()));
        }
        Token::UnquotedUrl(_) | Token::BadUrl(_) => {
            out.token(TokenSerializationType::Ident, "none")
        }
        Token::QuotedString(text) => {
            let mut quoted = String::with_capacity(text.len() + 2);
            #[expect(
                clippy::let_underscore_must_use,
                reason = "writing to a `String` cannot fail"
            )]
            let _ = serialize_string(text, &mut quoted);
            out.token(token.serialization_type(), &quoted.replace('<', "\\3c "));
        }
        Token::Function(name) => {
            let mut ident = String::with_capacity(name.len());
            #[expect(
                clippy::let_underscore_must_use,
                reason = "writing to a `String` cannot fail"
            )]
            let _ = serialize_identifier(name, &mut ident);
            out.token(token.serialization_type(), &unmarked(&ident));
            block(parser, '(', ')', Context::Value, out, cx);
        }
        Token::ParenthesisBlock => block(parser, '(', ')', Context::Value, out, cx),
        Token::SquareBracketBlock
            if cx
                .prefix
                .is_some_and(|prefix| names_own(parser, prefix, cx.max_depth, out.depth)) =>
        {
            // An attribute selector reaching for the program's names matches nothing instead, in
            // whatever context it turns up in (`:is([class^=app-])` too).
            let stem = cx.prefix.map_or("", |prefix| prefix.stem.as_str());
            out.token(token.serialization_type(), "[");
            out.token(TokenSerializationType::Nothing, &format!("x-{stem}"));
            out.token(Token::CloseSquareBracket.serialization_type(), "]");
        }
        Token::SquareBracketBlock => block(parser, '[', ']', Context::Value, out, cx),
        Token::CurlyBracketBlock => block(parser, '{', '}', Context::Value, out, cx),
        other => out.token(
            other.serialization_type(),
            &unmarked(&other.to_css_string()),
        ),
    }
}

/// `css` with each `<` written as the escape `\3c `. An identifier spelling `<` is serialized
/// `\<`, and in a sheet's raw text that `<` still opens a tag: `\3c/style>` would come back out
/// as `\</style>`, ending the sheet and leaving what follows it as markup.
fn unmarked(css: &str) -> Cow<'_, str> {
    if !css.contains('<') {
        return Cow::Borrowed(css);
    }
    Cow::Owned(css.replace("\\<", "\\3c ").replace('<', "\\3c "))
}

/// The block just opened, between `open` and `close`, its inside read as `context`. Past the
/// depth limit it is not entered (the parser steps over it whole) and `out` says so.
fn block(
    parser: &mut Parser<'_>,
    open: char,
    close: char,
    context: Context,
    out: &mut Out,
    cx: &Settings<'_>,
) {
    if out.depth >= cx.max_depth {
        out.overflow = true;
        return;
    }
    let kind = match open {
        '(' => TokenSerializationType::OpenParen,
        _ => TokenSerializationType::Other,
    };
    out.token(kind, open.encode_utf8(&mut [0; 4]));
    out.depth += 1;
    #[expect(
        clippy::let_underscore_must_use,
        reason = "the walk only ever returns `Ok`; a block that cannot be entered has nothing to write"
    )]
    let _ = parser.parse_nested_block(|inner| {
        walk(inner, context, out, cx);
        Ok::<(), ParseError<()>>(())
    });
    out.depth -= 1;
    out.token(
        TokenSerializationType::Other,
        close.encode_utf8(&mut [0; 4]),
    );
}

/// Pass over the rest of a declaration or an at-rule's prelude, through its `;` or to the end of
/// the block it is in (the parser steps over nested blocks whole).
fn skip_declaration(parser: &mut Parser<'_>) {
    while let Ok(token) = parser.next() {
        if matches!(token, Token::Semicolon) {
            break;
        }
    }
}

/// Pass over the rest of a rule: through its `;`, or to its block, which the parser steps over
/// whole on the next read.
fn skip_rule(parser: &mut Parser<'_>) {
    while let Ok(token) = parser.next() {
        if matches!(token, Token::Semicolon | Token::CurlyBracketBlock) {
            break;
        }
    }
}

/// Every `<style>` element's text in markup the sanitizer serialized, scrubbed as a sheet. The
/// serializer writes a style element's text raw and escapes `<` in attribute values, and the
/// parser ended the element at the first `</style`, so the text between an opening tag and the
/// next `</style>` is the whole sheet.
pub(crate) fn scrub_style_elements(html: &str, cx: &Settings<'_>) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(open) = find_ci(rest, "<style") {
        let Some(tag_end) = rest
            .get(open..)
            .and_then(|tail| tail.find('>'))
            .map(|end| open + end + 1)
        else {
            break;
        };
        out.push_str(rest.get(..tag_end).unwrap_or(""));
        let body = rest.get(tag_end..).unwrap_or("");
        let close = find_ci(body, "</style").unwrap_or(body.len());
        out.push_str(&scrub(body.get(..close).unwrap_or(""), Context::Rules, cx));
        rest = body.get(close..).unwrap_or("");
    }
    out.push_str(rest);
    out
}

/// Where `needle` (ASCII) first occurs in `hay`, ignoring ASCII case. One pass over the bytes,
/// and it stops at the first match: a document of many style elements is read once in all.
fn find_ci(hay: &str, needle: &str) -> Option<usize> {
    let needle = needle.as_bytes();
    hay.as_bytes()
        .windows(needle.len())
        .position(|w| w.eq_ignore_ascii_case(needle))
}

#[cfg(test)]
#[path = "css_tests.rs"]
mod tests;
