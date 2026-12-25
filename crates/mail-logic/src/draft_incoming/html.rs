//! Whether the composer keeps what a draft's HTML says.
//!
//! A draft's HTML opens as the editor's document and is written back from it. Both sides of that
//! trip are read into [`Line`]s, the words with what is done to each, by a walk that knows only
//! the elements, attributes and declarations it can account for. An HTML it cannot account for,
//! or one whose lines differ after the trip, is refused.
//!
//! Spacing between paragraphs, empty lines and runs of spaces are not compared.

use std::cell::RefCell;

use html5ever::buffer_queue::BufferQueue;
use html5ever::tendril::StrTendril;
use html5ever::tokenizer::states::{Rawtext, Rcdata};
use html5ever::tokenizer::{
    Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
};
use mail_domain::Draft;
use mail_domain::mime::ParsedPart;

use crate::compose::doc::doc_of;
use crate::editor::to_html;
use crate::reader::{Align, FontFace, SafeUrl, TextColor, TextSize};

/// What of a draft's HTML the composer would not keep.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HtmlLoss {
    #[error("the composer has no <{0}>")]
    Element(String),
    #[error("the composer does not keep the {0} attribute")]
    Attribute(String),
    #[error("the composer does not keep the style {0}")]
    Style(String),
    #[error("the composer does not keep the style sheet")]
    StyleSheet,
    #[error("the composer would write the message differently")]
    Changed,
}

/// What an accepted HTML holds.
#[derive(Debug)]
pub(super) struct Checked {
    /// The `Content-ID`s its images name.
    pub images: Vec<String>,
    /// The text of each line.
    pub lines: Vec<String>,
}

/// `html`, the body of `draft`, when the composer keeps all it says. `parts` hold its images.
pub(super) fn check(html: &str, draft: &Draft, parts: &[ParsedPart]) -> Result<Checked, HtmlLoss> {
    let before = walk(html)?;
    let written = to_html(&doc_of(draft, parts));
    // What the writer wrote and the walk cannot read is not what was there.
    let after = walk(&written).map_err(|_| HtmlLoss::Changed)?;
    if before != after {
        return Err(HtmlLoss::Changed);
    }
    let images = before
        .iter()
        .filter_map(|line| match &line.what {
            What::Image { cid, .. } => Some(cid.clone()),
            What::Text(_) | What::Rule => None,
        })
        .collect();
    let lines = before
        .iter()
        .filter_map(|line| match &line.what {
            What::Text(chars) => Some(chars.iter().map(|(ch, _)| *ch).collect()),
            What::Image { .. } | What::Rule => None,
        })
        .collect();
    Ok(Checked { images, lines })
}

/// What a line sits in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Within {
    Quote,
    Bullet,
    Numbered,
    Table,
    Row,
    Cell,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Marks {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    code: bool,
    link: Option<String>,
    size: Option<TextSize>,
    color: Option<TextColor>,
    font: Option<FontFace>,
}

/// What an element's content is read under.
#[derive(Debug, Clone, Default)]
struct Context {
    within: Vec<Within>,
    heading: Option<u8>,
    align: Align,
    indent: u8,
    pre: bool,
    marks: Marks,
}

#[derive(Debug, PartialEq, Eq)]
enum What {
    Text(Vec<(char, Marks)>),
    Rule,
    Image { cid: String, alt: String },
}

#[derive(Debug, PartialEq, Eq)]
struct Line {
    within: Vec<Within>,
    heading: Option<u8>,
    align: Align,
    indent: u8,
    pre: bool,
    what: What,
}

fn walk(html: &str) -> Result<Vec<Line>, HtmlLoss> {
    let mut tendril = StrTendril::new();
    tendril.push_slice(html);
    let queue = BufferQueue::default();
    queue.push_back(tendril);
    let tokenizer = Tokenizer::new(Sink::default(), TokenizerOpts::default());
    #[expect(
        clippy::let_underscore_must_use,
        reason = "the whole input is fed at once and `end` flushes it"
    )]
    let _ = tokenizer.feed(&queue);
    tokenizer.end();
    let mut walk = tokenizer.sink.0.into_inner();
    walk.flush();
    match walk.loss {
        Some(loss) => Err(loss),
        None => Ok(walk.lines),
    }
}

#[derive(Default)]
struct Sink(RefCell<Walk>);

impl TokenSink for Sink {
    type Handle = ();

    fn process_token(&self, token: Token, _line: u64) -> TokenSinkResult<()> {
        let mut walk = self.0.borrow_mut();
        match token {
            Token::TagToken(tag) => return walk.tag(&tag),
            Token::CharacterTokens(text) => walk.text(&text),
            Token::EOFToken
            | Token::NullCharacterToken
            | Token::CommentToken(_)
            | Token::DoctypeToken(_)
            | Token::ParseError(_) => {}
        }
        TokenSinkResult::Continue
    }
}

/// Text that is no part of the body.
#[derive(Clone, Copy)]
enum Apart {
    Title,
    Sheet,
}

#[derive(Default)]
struct Walk {
    /// The open elements, each with what was in force outside it.
    open: Vec<(String, Context)>,
    at: Context,
    text: Vec<(char, Marks)>,
    apart: Option<Apart>,
    sheet: String,
    lines: Vec<Line>,
    /// The first thing found that would be lost.
    loss: Option<HtmlLoss>,
}

impl Walk {
    fn lose(&mut self, loss: HtmlLoss) {
        self.loss.get_or_insert(loss);
    }

    fn push(&mut self, what: What) {
        self.lines.push(Line {
            within: self.at.within.clone(),
            heading: self.at.heading,
            align: self.at.align,
            indent: self.at.indent,
            pre: self.at.pre,
            what,
        });
    }

    /// End the line being read. A line of nothing but space is no line.
    fn flush(&mut self) {
        let mut text = std::mem::take(&mut self.text);
        if !self.at.pre {
            let mut spaced = Vec::with_capacity(text.len());
            for (ch, marks) in text {
                if !ch.is_whitespace() {
                    spaced.push((ch, marks));
                } else if spaced.last().is_some_and(|(last, _)| *last != ' ') {
                    spaced.push((' ', Marks::default()));
                }
            }
            if spaced.last().is_some_and(|(last, _)| *last == ' ') {
                spaced.pop();
            }
            text = spaced;
        }
        if text.iter().any(|(ch, _)| !ch.is_whitespace()) {
            self.push(What::Text(text));
        }
    }

    fn text(&mut self, text: &str) {
        match self.apart {
            Some(Apart::Sheet) => self.sheet.push_str(text),
            Some(Apart::Title) => {}
            None => {
                for ch in text.chars() {
                    if self.at.pre && ch == '\n' {
                        self.flush();
                    } else {
                        self.text.push((ch, self.at.marks.clone()));
                    }
                }
            }
        }
    }

    fn tag(&mut self, tag: &Tag) -> TokenSinkResult<()> {
        let name: &str = &tag.name;
        if tag.kind == TagKind::EndTag {
            self.end(name);
            return TokenSinkResult::Continue;
        }
        self.attributes(name, tag);
        match name {
            "br" => self.flush(),
            "meta" => {}
            "hr" => {
                self.flush();
                self.push(What::Rule);
            }
            "img" => self.image(tag),
            "title" => {
                self.apart = Some(Apart::Title);
                return TokenSinkResult::RawData(Rcdata);
            }
            "style" => {
                self.apart = Some(Apart::Sheet);
                return TokenSinkResult::RawData(Rawtext);
            }
            _ => self.start(name, tag),
        }
        TokenSinkResult::Continue
    }

    fn image(&mut self, tag: &Tag) {
        self.flush();
        match attribute(tag, "src").and_then(|src| src.strip_prefix("cid:")) {
            Some(cid) => {
                let what = What::Image {
                    cid: cid.to_owned(),
                    // No `alt` and an empty one say the same.
                    alt: attribute(tag, "alt").unwrap_or("").to_owned(),
                };
                self.push(what);
            }
            None => self.lose(HtmlLoss::Attribute("src".to_owned())),
        }
    }

    fn start(&mut self, name: &str, tag: &Tag) {
        let outside = self.at.clone();
        let block = is_block(name);
        if block {
            self.flush();
        }
        match name {
            "html" | "head" | "body" | "div" | "p" | "li" | "span" | "tbody" | "thead" | "o:p" => {}
            "blockquote" => self.at.within.push(Within::Quote),
            "ul" => self.at.within.push(Within::Bullet),
            "ol" => self.at.within.push(Within::Numbered),
            "table" => self.at.within.push(Within::Table),
            "tr" => self.at.within.push(Within::Row),
            "td" | "th" => self.at.within.push(Within::Cell),
            "h1" => self.at.heading = Some(1),
            "h2" => self.at.heading = Some(2),
            "h3" => self.at.heading = Some(3),
            "pre" => self.at.pre = true,
            "b" | "strong" => self.at.marks.bold = true,
            "i" | "em" => self.at.marks.italic = true,
            "u" => self.at.marks.underline = true,
            "s" | "strike" | "del" => self.at.marks.strike = true,
            "code" => self.at.marks.code = true,
            "a" => {
                if let Some(href) = attribute(tag, "href") {
                    match href.parse::<SafeUrl>() {
                        Ok(url) => self.at.marks.link = Some(url.as_str().to_owned()),
                        Err(_) => self.lose(HtmlLoss::Attribute("href".to_owned())),
                    }
                }
            }
            _ => self.lose(HtmlLoss::Element(name.to_owned())),
        }
        if let Some(style) = attribute(tag, "style") {
            for declaration in style.split(';') {
                self.declaration(name, declaration);
            }
        }
        if tag.self_closing && name == "o:p" {
            self.at = outside;
        } else {
            self.open.push((name.to_owned(), outside));
        }
    }

    fn end(&mut self, name: &str) {
        if matches!(name, "title" | "style") {
            if matches!(self.apart, Some(Apart::Sheet)) && !is_stock_sheet(&self.sheet) {
                self.lose(HtmlLoss::StyleSheet);
            }
            self.sheet.clear();
            self.apart = None;
            return;
        }
        let Some(at) = self.open.iter().rposition(|(open, _)| open == name) else {
            return;
        };
        if self.open[at..].iter().any(|(open, _)| is_block(open)) {
            self.flush();
        }
        if let Some((_, outside)) = self.open.drain(at..).next() {
            self.at = outside;
        }
    }

    fn attributes(&mut self, element: &str, tag: &Tag) {
        for attribute in &tag.attrs {
            let name: &str = &attribute.name.local;
            let value = attribute.value.trim().to_ascii_lowercase();
            let kept = match name {
                "id" | "class" | "lang" | "xml:lang" | "role" | "style" => true,
                "dir" => matches!(value.as_str(), "ltr" | "auto"),
                "align" => value == "left",
                _ if name.starts_with("data-") || name.starts_with("aria-") => true,
                _ => match element {
                    "meta" => true,
                    "html" => name.starts_with("xmlns"),
                    "body" => matches!(name, "link" | "vlink"),
                    "a" => matches!(name, "href" | "name" | "target" | "rel"),
                    "img" => matches!(name, "src" | "alt"),
                    "blockquote" => matches!(name, "type" | "cite"),
                    "br" => matches!(name, "clear"),
                    "style" => name == "type",
                    "ol" => matches!(name, "type" | "start") && value == "1",
                    "ul" => name == "type" && value == "disc",
                    _ => false,
                },
            };
            if !kept {
                self.lose(HtmlLoss::Attribute(name.to_owned()));
            }
        }
    }

    /// One `property: value` of `element`'s `style`: applied when the composer writes it,
    /// passed over when it is what a mail program sets on everything it writes, else a loss.
    fn declaration(&mut self, element: &str, declaration: &str) {
        let Some((property, written)) = declaration.split_once(':') else {
            return;
        };
        let property = property.trim().to_ascii_lowercase();
        let written = written.trim();
        let value = written.to_ascii_lowercase();
        let value = value.trim_end_matches("!important").trim();
        // A run's style is read on an inline element alone.
        let inline = !is_block(element);
        let kept = match property.as_str() {
            "text-align" => match Align::from_css(value) {
                Some(align) => {
                    self.at.align = align;
                    true
                }
                None => value == "start",
            },
            "margin-left" if !loose_margins(element) && !is_zero(value) => {
                match indent_steps(value) {
                    Some(steps) => {
                        self.at.indent = self.at.indent.saturating_add(steps);
                        true
                    }
                    None => false,
                }
            }
            "margin" => {
                // The fourth value, else the second, else the only one, is the left.
                let sides: Vec<&str> = value.split_whitespace().collect();
                let left = sides
                    .get(3)
                    .or_else(|| sides.get(1))
                    .or_else(|| sides.first());
                loose_margins(element) || left.is_none_or(|left| is_zero(left))
            }
            "margin-left" | "margin-top" | "margin-right" | "margin-bottom" => true,
            "font-weight" if element == "span" && matches!(value, "bold" | "700") => {
                self.at.marks.bold = true;
                true
            }
            "font-style" if element == "span" && value == "italic" => {
                self.at.marks.italic = true;
                true
            }
            "font-weight" => {
                matches!(value, "normal" | "400") && !matches!(element, "b" | "strong")
            }
            "font-style" => value == "normal" && !matches!(element, "i" | "em"),
            "font-size" => match TextSize::from_css(value) {
                Some(size) => {
                    self.at.marks.size = Some(size);
                    inline
                }
                None => matches!(
                    value,
                    "11pt" | "11.0pt" | "12pt" | "12.0pt" | "medium" | "inherit"
                ),
            },
            "color" => match TextColor::from_css(value) {
                Some(color) => {
                    self.at.marks.color = Some(color);
                    inline
                }
                None => is_default_color(value),
            },
            "font-family" => match FontFace::from_css(written) {
                Some(font) => {
                    self.at.marks.font = Some(font);
                    inline
                }
                None => is_default_font(value),
            },
            "background" | "background-color" => matches!(
                value,
                "transparent" | "white" | "#fff" | "#ffffff" | "rgb(255, 255, 255)" | "none"
            ),
            // A quote with its border taken away is an indent.
            "border" | "border-left" if element == "blockquote" => !value.starts_with("none"),
            _ if property.starts_with("border") || property.starts_with("padding") => {
                element == "blockquote"
                    || loose_margins(element)
                    || value == "none"
                    || is_zero(value)
            }
            "mso-list" => false,
            "line-height" | "line-break" | "overflow-wrap" | "word-wrap" | "word-break"
            | "orphans" | "widows" | "caret-color" => true,
            _ if property.starts_with("mso-") || property.starts_with("-webkit-") => true,
            _ if property.starts_with("page") => true,
            "letter-spacing" | "word-spacing" => value == "normal" || is_zero(value),
            "text-indent" => is_zero(value),
            "text-transform" => value == "none",
            "text-decoration" => value == "none" || (element == "a" && value == "underline"),
            "white-space" => value == "normal",
            "direction" => value == "ltr",
            "vertical-align" => value == "baseline",
            _ if property.starts_with("font-variant") => value == "normal",
            "font-stretch" | "font-kerning" => matches!(value, "normal" | "auto" | "inherit"),
            _ => false,
        };
        if !kept {
            self.lose(HtmlLoss::Style(format!("{property}:{value}")));
        }
    }
}

fn attribute<'a>(tag: &'a Tag, name: &str) -> Option<&'a str> {
    tag.attrs
        .iter()
        .find(|attribute| &*attribute.name.local == name)
        .map(|attribute| &*attribute.value)
}

fn is_block(element: &str) -> bool {
    matches!(
        element,
        "html"
            | "head"
            | "body"
            | "div"
            | "p"
            | "blockquote"
            | "ul"
            | "ol"
            | "li"
            | "h1"
            | "h2"
            | "h3"
            | "pre"
            | "table"
            | "tbody"
            | "thead"
            | "tr"
            | "td"
            | "th"
    )
}

/// Whether this element's margins are its own spacing rather than an indent someone asked for.
fn loose_margins(element: &str) -> bool {
    matches!(element, "body" | "blockquote" | "ul" | "ol" | "li")
}

fn is_zero(value: &str) -> bool {
    value.split_whitespace().all(|side| {
        side.trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '%')
            .parse::<f32>()
            .is_ok_and(|number| number == 0.0)
    })
}

/// The composer's indent: whole steps of 40px.
fn indent_steps(value: &str) -> Option<u8> {
    // Anything but whole pixels is not an indent the composer writes.
    let px: u32 = value.strip_suffix("px")?.parse().ok()?;
    let step = crate::reader::ParaStyle::INDENT_PX;
    if !px.is_multiple_of(step) {
        return None;
    }
    u8::try_from(px / step)
        // Deeper than a `u8` counts is deeper than the composer goes.
        .ok()
        .filter(|steps| *steps <= crate::reader::ParaStyle::MAX_INDENT)
}

fn is_default_color(value: &str) -> bool {
    matches!(
        value,
        "black"
            | "#000"
            | "#000000"
            | "rgb(0, 0, 0)"
            | "rgb(0,0,0)"
            | "windowtext"
            | "inherit"
            | "initial"
    )
}

/// Whether `value` is the list of faces a mail program writes in unasked.
fn is_default_font(value: &str) -> bool {
    let first = value
        .split(',')
        .next()
        .map(|face| face.trim_matches([' ', '"', '\'']));
    matches!(
        first,
        Some("aptos" | "calibri" | "-apple-system" | "blinkmacsystemfont" | "inherit")
    )
}

/// Whether every rule of `sheet` is one Outlook or Word writes into all their mail.
fn is_stock_sheet(sheet: &str) -> bool {
    let mut rest = sheet.replace("<!--", " ").replace("-->", " ");
    while let Some((before, after)) = rest.split_once("/*") {
        // An unclosed comment comments out the rest.
        let after = after.split_once("*/").map_or("", |(_, after)| after);
        rest = format!("{before} {after}");
    }
    let mut blocks = rest.split('}');
    // What follows the last `}` must be nothing.
    let tail = blocks.next_back();
    if tail.is_some_and(|tail| !tail.trim().is_empty()) {
        return false;
    }
    blocks.all(|block| {
        let Some((selectors, body)) = block.split_once('{') else {
            return false;
        };
        let selectors = selectors.trim().to_ascii_lowercase();
        if selectors == "p" {
            return body.split(';').all(|declaration| {
                let declaration = declaration.trim().to_ascii_lowercase();
                declaration.is_empty()
                    || declaration.starts_with("margin-top:")
                    || declaration.starts_with("margin-bottom:")
            });
        }
        !body.contains('{')
            && selectors.split(',').all(|selector| {
                let selector = selector.trim();
                [
                    "p.mso",
                    "li.mso",
                    "div.mso",
                    "span.mso",
                    ".mso",
                    "table.mso",
                    "span.emailstyle",
                    "a:link",
                    "a:visited",
                    "@font-face",
                    "@page",
                    "div.wordsection",
                    "@list",
                ]
                .iter()
                .any(|stock| selector.starts_with(stock))
            })
    })
}
