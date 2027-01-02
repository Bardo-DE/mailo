//! One message body as the sandboxed frame shows it: sanitized html in a document of the
//! reader's own, or a plain-text message's lines.
//!
//! A pure function of the parsed body, the sanitize policy and, for a message OpenPGP or S/MIME
//! opened, the body it opened to. Whoever renders often keeps the answers; this keeps none.
//!
//! What a reply quotes of the message it answers is folded behind a small toggle in the
//! document itself (`fold.rs`, over `email-quote`), so the reader keeps no state for it.

use crate::reader::block::linkify::linked;
use crate::reader::tone::{self, Drawing};
use crate::reader::{
    Dir, LINK_REL, LINK_TARGET, SanitizePolicy, Span, anchors, escape_html, fold, markup, missing,
};
use mail_domain::{Body, Message};

/// What the reader displays for one message body in its sandboxed frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameBody {
    /// Headers only so far. Normal mid-sync, and not an empty message.
    NotFetched,
    /// The body rendered as sanitized HTML.
    Present {
        html: String,
        blocked_remote: bool,
        fetches: Vec<String>,
        /// A plain-text message's lines: no ground of its own, so the reader's shows through.
        plain: bool,
        /// How this message can be drawn in a dark window. `html` holds the sender's colours
        /// whatever this says; [`tone::toned`] is what a window draws from them.
        drawing: Drawing,
        /// The message's own parts the html embeds as `data:` URIs, for [`FrameBody::inline_part`].
        inline: Vec<mail_domain::mime::EmbeddedImage>,
        /// The message has more than was read ([`mail_domain::mime::Parsed::cut_short`]), so the frame
        /// is not all of it.
        cut_short: bool,
    },
}

impl FrameBody {
    pub fn frame_html(&self) -> Option<&str> {
        match self {
            FrameBody::Present { html, .. } => Some(html),
            FrameBody::NotFetched => None,
        }
    }

    pub fn blocked_remote(&self) -> bool {
        match self {
            FrameBody::Present { blocked_remote, .. } => *blocked_remote,
            FrameBody::NotFetched => false,
        }
    }

    /// Whether the message has more than was read, so what the frame shows is not all of it.
    pub fn cut_short(&self) -> bool {
        match self {
            FrameBody::Present { cut_short, .. } => *cut_short,
            FrameBody::NotFetched => false,
        }
    }

    pub fn frame_fetches(&self) -> &[String] {
        match self {
            FrameBody::Present { fetches, .. } => fetches,
            FrameBody::NotFetched => &[],
        }
    }

    /// The message's own parts this frame embeds as `data:` URIs.
    pub fn embedded(&self) -> &[mail_domain::mime::EmbeddedImage] {
        match self {
            FrameBody::Present { inline, .. } => inline,
            FrameBody::NotFetched => &[],
        }
    }

    /// The `Content-ID` of the message's own part an image in this frame drawn from `src` shows
    /// ([`mail_domain::mime::drawn_from`]). A plain-text message's frame draws no images.
    pub fn inline_part(&self, src: &str) -> Option<mail_domain::ContentId> {
        match self {
            FrameBody::Present { plain: false, .. } => {
                mail_domain::mime::drawn_from(src, self.embedded())
            }
            _ => None,
        }
    }
}

/// Which of a message's bodies its frame shows when it carries both an HTML and a plain-text one
/// (a `multipart/alternative`). One with only either shows that one, whatever this says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Prefer {
    /// The HTML, as the sender laid it out.
    #[default]
    Html,
    /// The plain text the sender wrote beside it.
    Plain,
}

/// The words a frame's document says itself, which the document cannot reach the window's copy
/// for: the caller passes them, as a printout's [`Labels`](crate::reader::Labels) are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct FrameWords<'a> {
    /// The hover text and accessible name of the toggle a folded quote sits behind.
    pub show_quoted: &'a str,
}

impl<'a> FrameWords<'a> {
    /// Words for a frame whose quote toggle says `show_quoted`.
    pub const fn new(show_quoted: &'a str) -> Self {
        Self { show_quoted }
    }
}

/// What a rendering was made from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The stored body: the blob, or the text beside it.
    Stored,
    /// A body OpenPGP or S/MIME opened. A function of more than the blob, and of a key that may
    /// be locked again, so nothing keyed by the blob may keep it.
    Opened,
}

/// A message body as its sandboxed frame shows it, every time, saying what it was made from:
/// asked once, here, so a seal opened while it renders cannot leave a cache believing the
/// plaintext is the blob's.
///
/// `words` are what the frame's document says in its own right (the quote toggle's text).
/// `unsealed` is the body OpenPGP or S/MIME opened `message` to, when it has been opened.
/// `stored` is the parsed body of the stored bytes, asked for only when nothing was opened:
/// reading those bytes is the caller's, so this takes the answer and does no reading.
pub fn frame_of(
    message: &Message,
    policy: SanitizePolicy,
    prefer: Prefer,
    words: &FrameWords<'_>,
    unsealed: &dyn Fn(&Message) -> Option<mail_domain::mime::Parsed>,
    stored: &dyn Fn(&Message) -> Option<mail_domain::mime::Parsed>,
) -> (FrameBody, Source) {
    match &message.body {
        Body::Absent => (FrameBody::NotFetched, Source::Stored),
        Body::Present { text, .. } => {
            let (parsed, source) = match unsealed(message) {
                Some(opened) => (Some(opened), Source::Opened),
                None => (stored(message), Source::Stored),
            };
            let Some(parsed) = parsed else {
                return (plain_frame(text.as_deref().unwrap_or(""), words), source);
            };
            (
                chosen_frame(&parsed, text.as_deref(), policy, prefer, words),
                source,
            )
        }
    }
}

/// The frame for `parsed`: its HTML, unless `prefer` asks for the plain text and the message has
/// some to show; else its text, or `stored`, the text kept beside the blob. A text part of only
/// whitespace is no text to prefer: the sender put everything in the HTML.
fn chosen_frame(
    parsed: &mail_domain::mime::Parsed,
    stored: Option<&str>,
    policy: SanitizePolicy,
    prefer: Prefer,
    words: &FrameWords<'_>,
) -> FrameBody {
    let text = parsed
        .text
        .as_deref()
        .filter(|text| !text.trim().is_empty());
    let plain = || plain_frame(parsed.text.as_deref().or(stored).unwrap_or(""), words);
    let mut frame = match (parsed.html.as_deref(), prefer, text) {
        (Some(_), Prefer::Plain, Some(text)) => plain_frame(text, words),
        // HTML too large or too deep to sanitize is shown as the message's text, as a message
        // with no HTML is.
        (Some(html), ..) => {
            html_frame(html, &parsed.attachments, policy, words).unwrap_or_else(plain)
        }
        (None, ..) => plain(),
    };
    if let FrameBody::Present { cut_short, .. } = &mut frame {
        *cut_short = parsed.cut_short;
    }
    frame
}

/// The frame for `html`, whose `cid:` pictures are among `parts`, or `None` when it cannot be
/// sanitized (past the sanitizer's limits). For a message's own body, and for the HTML a draft
/// passes on.
pub fn html_frame(
    html: &str,
    parts: &[mail_domain::mime::ParsedPart],
    policy: SanitizePolicy,
    words: &FrameWords<'_>,
) -> Option<FrameBody> {
    // HTML too large or too deep to sanitize has no frame. The size is asked first, so nothing
    // here reads a text the sanitizer would refuse.
    if html.len() > email_sanitize::Limits::default().max_input() {
        return None;
    }
    // past the sanitizer's limits there is no frame, and the text is shown instead
    let safe = crate::reader::sanitize(&anchors::carried(html), policy).ok()?;
    let blocked_remote = safe.blocked_remote() > 0;
    let fetches = safe.remote_fetches().to_vec();
    let linked = anchors::restored(safe.as_str());
    let folded = fold::fold_html(&linked, words.show_quoted);
    let (embedded, inline) =
        mail_domain::mime::embed_inline_listed(&folded, parts, mail_domain::mime::INLINE_BUDGET);
    let inline = seen(&embedded, inline);
    Some(FrameBody::Present {
        html: frame_document(&html_sheet(), safe.body_style(), &missing::boxed(&embedded)),
        blocked_remote,
        fetches,
        plain: false,
        // Asked of the message as it came: the sanitizer drops the `background` attributes and
        // the URLs that decide it.
        drawing: tone::drawing_of(html),
        inline,
        cut_short: false,
    })
}

/// Of the pictures `inline` that `html` holds, those a reader can see: one drawn only by tags
/// that hide it is left out, so that it is listed with the message's files.
fn seen(
    html: &str,
    mut inline: Vec<mail_domain::mime::EmbeddedImage>,
) -> Vec<mail_domain::mime::EmbeddedImage> {
    let mut hidden = vec![false; inline.len()];
    let mut shown = vec![false; inline.len()];
    markup::each(html, |tag| {
        let Some(src) = tag.attr("src").filter(|_| tag.name() == "img") else {
            return;
        };
        let by = if hides(tag) { &mut hidden } else { &mut shown };
        for (image, drawn) in inline.iter().zip(by) {
            *drawn |= image.written_as(src);
        }
    });
    let mut marks = hidden.into_iter().zip(shown);
    inline.retain(|_| marks.next().is_none_or(|(hidden, shown)| shown || !hidden));
    inline
}

/// Whether `tag`'s own attributes keep it from being drawn.
fn hides(tag: &markup::Tag) -> bool {
    tag.attr("hidden").is_some()
        || tag.attr("style").is_some_and(|style| {
            style.split(';').any(|declaration| {
                let Some((name, value)) = declaration.split_once(':') else {
                    return false;
                };
                let value = value.split('!').next().unwrap_or_default().trim(); // split yields one
                let is = |of: &str, what: &str| {
                    name.trim().eq_ignore_ascii_case(of) && value.eq_ignore_ascii_case(what)
                };
                is("display", "none") || is("visibility", "hidden")
            })
        })
}

/// The type a frame's document is set in, a mail client's own: the system's sans rather than
/// Blitz's serif.
const FRAME_FONT: &str = "\"Inter\", system-ui, sans-serif";

/// The document inside a frame cannot read the window's tokens, so the values the window's rules
/// name are written here once, as named constants, and the stylesheets below are built from them: the
/// message text's size and line height (`--fs-reading`, 1.65), the code face and size
/// (`--font-code`, `--fs-meta`) and the quote bar (2 px, `--ink-soft`). The colours are the
/// light scheme's `--ink`, `--ink-soft` and `--surface`; a dark window's are made from them by
/// [`tone::toned`].
const FRAME_TEXT_SIZE: &str = "14px";
const FRAME_TEXT_LINE: &str = "1.65";
const FRAME_CODE_FONT: &str = "\"Space Mono\", \"Inter\", ui-monospace, monospace";
const FRAME_CODE_SIZE: &str = "12.5px";
const FRAME_QUOTE_BAR: &str = "2px";
const FRAME_INK: &str = "#202020";
const FRAME_INK_SOFT: &str = "#5c5c5c";
const FRAME_PAPER: &str = "#ffffff";
const FRAME_CODE_GROUND: &str = "#f5f5f5";
const FRAME_LINK: &str = "#0066cc";
/// ⌘F's marks: every match, and the one it is on, as a browser's find colours them.
const FRAME_FOUND: &str = "#ffe066";
const FRAME_FOUND_CURRENT: &str = "#ff9632";

/// The attribute of the `<mark>` ⌘F puts around each match in a frame's document, and takes out
/// again (`mail-app`'s `reading/find.rs`): empty on every match, `current` on the one it is on.
pub const FOUND_MARK: &str = "data-mailo-find";
/// [`FOUND_MARK`]'s value on the match ⌘F is on.
pub const FOUND_CURRENT: &str = "current";

/// How ⌘F's marks are drawn, over whatever the sender's stylesheets say of `mark`: the find colour
/// under the text's own ink, the match it is on stronger. A sheet of its own in every frame,
/// which keeps these colours in a dark window too.
fn found_sheet() -> String {
    format!(
        "mark[{FOUND_MARK}] {{ background: {FRAME_FOUND} !important; color: {FRAME_INK} !important; }} \
         mark[{FOUND_MARK}=\"{FOUND_CURRENT}\"] {{ background: {FRAME_FOUND_CURRENT} !important; }}"
    )
}

/// What an HTML message's document starts from before the sender's own stylesheets: a browser's
/// defaults, as a mail client's are, with quotes, code and headings drawn as the composer draws
/// them, so a message written here reads as it was written. A long word wraps only where a line
/// overflows (`break-word`, not `anywhere`, which lets a cell squeeze "iOS" to a letter a line),
/// and an image shrinks to the frame but no icon to nothing (`max(100%, 64px)`: a bare
/// percentage counts as nothing when a table sizes its columns). A table has no `max-width`:
/// Blitz would hold it narrower than what it holds and cut the rest off, where a browser never
/// does; one wider than the frame is measured so and drawn smaller to fit (`mail-ui`'s
/// `reading/fit.rs`). An image keeps the size its attributes give it, and one with nothing to
/// draw is a box of that size (`missing`). The sender's `<style>` comes later in the document
/// and its `<body>` colours and style sit on the body itself, so either wins, and a sender's
/// ground still fills the frame to its edges. The gutter the words are read in is not the
/// body's: it is the inset's ([`INSET_STYLE`]), which no `padding: 0` of the sender's reaches.
fn html_sheet() -> String {
    format!(
        ":root {{ color-scheme: light; }} html, body {{ margin: 0; }} \
         body {{ padding: 0; font-family: {FRAME_FONT}; font-size: {FRAME_TEXT_SIZE}; \
         line-height: {FRAME_TEXT_LINE}; color: {FRAME_INK}; background: {FRAME_PAPER}; \
         overflow-wrap: break-word; }} \
         img {{ max-width: max(100%, 64px); }} \
         blockquote {{ margin: 0 0 1em; padding-left: 12px; \
         border-left: {FRAME_QUOTE_BAR} solid {FRAME_INK_SOFT}; color: {FRAME_INK_SOFT}; }} \
         pre, code {{ font-family: {FRAME_CODE_FONT}; font-size: {FRAME_CODE_SIZE}; }} \
         pre {{ background: {FRAME_CODE_GROUND}; border-radius: 6px; padding: 10px 12px; white-space: pre-wrap; }} \
         h2 {{ font-size: 1.3em; line-height: 1.25; margin: .9em 0 .35em; }} \
         h3 {{ font-size: 1.15em; margin: .8em 0 .3em; }} h4 {{ font-size: 1em; margin: .7em 0 .3em; }} \
         a {{ color: {FRAME_LINK}; }} {} {}",
        missing::stylesheet(FRAME_INK_SOFT),
        fold::stylesheet(FRAME_INK_SOFT),
    )
}

/// The class of the element a frame's words are read in, inside its `<body>` ([`frame_document`]).
/// The sanitizer keeps a sender's markup from carrying it and a sender's stylesheet from naming it
/// (`crate::reader::sanitize`: no class, id or selector of the sender's starts `mailo-`).
const INSET_CLASS: &str = "mailo-inset";

/// The inset's style (padding 18px, the reader's `--s-18`: with the box the frame is drawn in,
/// `--s-10` in, a message's first line starts under the reader's subject), the same for an HTML
/// message and a plain-text one, so every message's words line up. On an element of the frame's
/// own, never the sender's `<body>`: Gmail and Mail
/// keep a gutter whatever a sender's body says, and a sender's `margin: 0; padding: 0` on the
/// body is for a browser window, where the window's edge is the page's. It is written inline on
/// the element with `!important` on every property that shapes the gutter, so no rule of the
/// sender's, however it is selected (`div:not(#z)`, `body > *`), outweighs it, and
/// `border-box` with `width: auto` keeps the padding inside the frame. The body around it keeps
/// the sender's ground, which still fills the frame.
const INSET_STYLE: &str = "display:block!important;box-sizing:border-box!important;\
    width:auto!important;max-width:none!important;min-width:0!important;float:none!important;\
    position:static!important;margin:0!important;border:0!important;padding:18px!important";

/// A plain-text message's stylesheet: its lines as written, on no ground of their own, so the
/// reader's shows through. The inset is on the element ([`INSET_STYLE`]).
fn plain_sheet() -> String {
    format!(
        ":root {{ color-scheme: light; }} html, body {{ background: transparent; }} \
         body {{ margin: 0; font-family: {FRAME_FONT}; font-size: {FRAME_TEXT_SIZE}; \
         line-height: {FRAME_TEXT_LINE}; color: {FRAME_INK}; white-space: pre-wrap; \
         overflow-wrap: anywhere; }} a {{ color: {FRAME_LINK}; }} {}",
        fold::stylesheet(FRAME_INK_SOFT),
    )
}

/// A frame's whole document: `stylesheet`, then `body` (markup already safe to show) in the inset
/// ([`INSET_CLASS`]), in a `<body>` carrying `body_style`, the sender's own body colours and
/// style, when there are any.
fn frame_document(stylesheet: &str, body_style: Option<&str>, body: &str) -> String {
    let styled = body_style
        .map(|style| format!(" style=\"{}\"", escape_html(style)))
        // no body style is no style attribute
        .unwrap_or_default();
    let found = found_sheet();
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\">\
         <style {page}>{stylesheet}</style><style {keep}>{found}</style></head>\
         <body{styled}><div class=\"{INSET_CLASS}\" style=\"{INSET_STYLE}\">{body}</div></body></html>",
        page = tone::PAGE_SHEET,
        keep = tone::KEPT_SHEET,
    )
}

/// Plain `text` as markup, its web and mail addresses links. Where it has right-to-left writing, each paragraph (lines with no
/// blank one between) is a block of its own, set in the direction of its first strong character,
/// as `dir=auto` would set it: Blitz has one base direction for a block, and no `dir=auto`.
fn plain_markup(text: &str) -> String {
    let rtl = |part: &str| crate::reader::block::first_strong(part) == Dir::Rtl;
    if !text.lines().any(rtl) {
        return linked_markup(text);
    }
    let mut out = String::new();
    let mut paragraph = Vec::new();
    let close = |paragraph: &mut Vec<&str>, out: &mut String| {
        if paragraph.is_empty() {
            return;
        }
        let words = paragraph.join("\n");
        let dir = if rtl(&words) { "rtl" } else { "ltr" };
        out.push_str(&format!(
            "<div dir=\"{dir}\">{}</div>",
            linked_markup(&words)
        ));
        paragraph.clear();
    };
    for line in text.lines() {
        if line.trim_start_matches(['>', ' ', '\t']).trim().is_empty() {
            close(&mut paragraph, &mut out);
            // A space, so the empty line is a line high.
            out.push_str(&format!("<div>{} </div>", escape_html(line)));
        } else {
            paragraph.push(line);
        }
    }
    close(&mut paragraph, &mut out);
    out
}

/// `text` escaped, each address in it that a person reads as a link made one.
fn linked_markup(text: &str) -> String {
    let words = |spans: &[Span]| -> String {
        spans
            .iter()
            .map(|span| match span {
                Span::Text(text) => escape_html(text),
                _ => String::new(),
            })
            .collect()
    };
    linked(text)
        .iter()
        .map(|span| match span {
            Span::Link { url, spans } => format!(
                "<a href=\"{}\" target=\"{LINK_TARGET}\" rel=\"{LINK_REL}\">{}</a>",
                escape_html(url.as_str()),
                words(spans)
            ),
            span => words(std::slice::from_ref(span)),
        })
        .collect()
}

fn plain_frame(text: &str, words: &FrameWords<'_>) -> FrameBody {
    FrameBody::Present {
        html: frame_document(
            &plain_sheet(),
            None,
            &fold::fold_plain(text, words.show_quoted, plain_markup),
        ),
        blocked_remote: false,
        fetches: Vec::new(),
        plain: true,
        drawing: Drawing::Adapted,
        inline: Vec::new(),
        cut_short: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the caller's words are in these tests.
    const WORDS: FrameWords<'static> = FrameWords::new("Show Quoted Text");

    /// The sender's `<body>` colours reach the frame's own body, after the base stylesheet, so they
    /// win over its white; and the base stylesheet leaves an image's size to its attributes.
    #[test]
    fn the_sender_s_body_style_is_the_frame_s_body() {
        let safe = crate::reader::sanitize(
            "<body bgcolor=\"#f3f1ec\" style=\"padding:0\"><p>Hi</p></body>",
            SanitizePolicy::FRAME,
        )
        .expect("sanitized");
        let page = frame_document(&html_sheet(), safe.body_style(), safe.as_str());
        assert!(
            page.contains(&format!(
                "<body style=\"background-color:#f3f1ec;padding:0\">\
                 <div class=\"mailo-inset\" style=\"{INSET_STYLE}\"><p>Hi</p></div></body>"
            )),
            "{page}"
        );
        assert!(!html_sheet().contains("height: auto"), "{}", html_sheet());
    }

    /// Every message's words sit in the frame's own inset, 18 px in in an HTML frame and a
    /// plain one alike, and a sender can neither carry the inset's class nor name it in a stylesheet:
    /// a notice's `<body style="margin:0;padding:0">` (the owner's sample's) keeps its ground on
    /// the body and loses nothing of the gutter.
    #[test]
    fn the_words_sit_in_an_inset_the_sender_cannot_reach() {
        assert!(INSET_STYLE.contains("padding:18px!important"));
        for stylesheet in [html_sheet(), plain_sheet()] {
            assert!(!stylesheet.contains("padding: 18px"), "{stylesheet}");
            assert!(!stylesheet.contains("margin: 18px"), "{stylesheet}");
        }
        let raw = include_str!("../../tests/fixtures/reader/flush-notice.eml");
        let parsed = mail_domain::mime::parse(raw.as_bytes()).expect("the notice parses");
        let html = parsed.html.as_deref().expect("its HTML part");
        let body = html_frame(html, &parsed.attachments, SanitizePolicy::FRAME, &WORDS)
            .expect("sanitized");
        let page = body.frame_html().expect("present");
        assert!(
            page.contains("<body style=\"margin:0;padding:0;background-color:#ffffff;")
                && page.contains(&format!(
                    "><div class=\"mailo-inset\" style=\"{INSET_STYLE}\">"
                )),
            "{page}"
        );
        assert!(page.ends_with("</div></body></html>"), "{page}");

        let posing = "<style>.mailo-inset{padding:0!important} #mailo-inset, \
                      [class*=inset-mailo]{margin:0} div:not(#z){padding:0!important;width:100%!important}</style>\
                      <div class=\"mailo-inset lead\" id=\"mailo-inset\">Hi</div>";
        let parsed =
            mail_domain::mime::parse(format!("Content-Type: text/html\r\n\r\n{posing}").as_bytes())
                .expect("parses");
        let body = html_frame(
            parsed.html.as_deref().expect("html"),
            &parsed.attachments,
            SanitizePolicy::FRAME,
            &WORDS,
        )
        .expect("sanitized");
        let page = body.frame_html().expect("present");
        assert_eq!(
            page.matches("class=\"mailo-inset").count(),
            1,
            "only the frame's own inset carries the class: {page}"
        );
        assert!(!page.contains("id=\"mailo-inset"), "{page}");
        assert!(page.contains("<div class=\"lead\">Hi</div>"), "{page}");
        assert!(
            page.contains(
                ".x-mailo-inset{padding:0!important} #x-mailo-inset, [x-mailo]{margin:0}"
            ),
            "{page}"
        );
    }

    /// Nothing a sender sizes small in a table is squeezed past what a browser draws: a word
    /// is broken only where its line overflows, and an icon in a cell keeps its size while a
    /// large image still shrinks to the frame (a Teams mail's "iOS" link drew its label a letter
    /// a line, with no icon).
    #[test]
    fn the_sheet_keeps_a_table_cell_as_wide_as_a_browser_would() {
        let stylesheet = html_sheet();
        assert!(
            stylesheet.contains("overflow-wrap: break-word;"),
            "{stylesheet}"
        );
        assert!(!stylesheet.contains("anywhere"), "{stylesheet}");
        assert!(
            stylesheet.contains("img { max-width: max(100%, 64px); }"),
            "{stylesheet}"
        );
        assert!(!stylesheet.contains("table {"), "{stylesheet}");
    }

    /// Each paragraph of a plain message takes the direction of its own first strong character,
    /// and a message with no right-to-left writing is its lines as they are.
    #[test]
    fn a_right_to_left_paragraph_is_set_right_to_left() {
        assert_eq!(plain_markup("Hi,\n\nyes <now>."), "Hi,\n\nyes &lt;now&gt;.");
        assert_eq!(
            plain_markup("שלום,\nHello\n\n42 Hello שלום\n"),
            "<div dir=\"rtl\">שלום,\nHello</div><div> </div><div dir=\"ltr\">42 Hello שלום</div>"
        );
    }

    /// A fragment link is followed inside the message, and a picture with nothing to draw keeps
    /// its place: both through the whole of the frame's making.
    #[test]
    fn a_fragment_link_is_kept_and_a_blocked_picture_is_a_box() {
        let parsed = mail_domain::mime::parse(
            b"Content-Type: text/html\r\n\r\n<a href=\"#part\">jump down</a>\
              <a href=\"#nowhere\">lost</a><img src=\"https://cdn.test/h.png\" alt=\"Hero\" \
              width=\"600\" height=\"200\"><img src=\"https://cdn.test/p.gif\" width=\"1\" \
              height=\"1\"><h2 id=\"part\">Part</h2>",
        )
        .unwrap();
        let body = html_frame(
            parsed.html.as_deref().unwrap(),
            &parsed.attachments,
            SanitizePolicy::FRAME,
            &WORDS,
        )
        .expect("sanitized");
        let page = body.frame_html().expect("present");
        for held in [
            "<a href=\"#part\"",
            "class=\"mailo-missing\"",
            ">Hero</span>",
        ] {
            assert!(page.contains(held), "no {held}: {page}");
        }
        assert!(!page.contains("#nowhere"), "{page}");
        assert_eq!(
            page.matches("<span class=\"mailo-missing").count(),
            1,
            "{page}"
        );
        assert!(!page.contains("cdn.test"), "{page}");
    }

    /// A reply's quoted tail reaches both frames folded, behind the toggle.
    #[test]
    fn a_quoted_tail_is_folded_in_either_frame() {
        let FrameBody::Present { html, .. } =
            plain_frame("Yes.\n\nOn Mon, Ada wrote:\n> Ten?\n", &WORDS)
        else {
            panic!("a plain frame is present");
        };
        assert!(
            html.contains("Yes.\n\n<details class=\"mailo-quote\">")
                && html.contains("On Mon, Ada wrote:\n&gt; Ten?\n</div></details>"),
            "{html}"
        );
        let parsed = mail_domain::mime::parse(
            b"Content-Type: text/html\r\n\r\n<p>Yes.</p><blockquote>Ten?</blockquote>",
        )
        .unwrap();
        let Some(FrameBody::Present { html, .. }) = html_frame(
            parsed.html.as_deref().unwrap(),
            &parsed.attachments,
            SanitizePolicy::FRAME,
            &WORDS,
        ) else {
            panic!("an html frame is present");
        };
        assert!(
            html.contains("<details class=\"mailo-quote\">")
                && html.contains("<blockquote>Ten?</blockquote></div></details>"),
            "{html}"
        );
    }

    /// HTML nested past the sanitizer's limit is shown as the message's text, not as nothing.
    #[test]
    fn html_too_deep_to_sanitize_shows_the_text() {
        let deep = "<div>".repeat(100_000);
        let raw = format!(
            "MIME-Version: 1.0\r\nContent-Type: multipart/alternative; boundary=\"b\"\r\n\r\n\
             --b\r\nContent-Type: text/plain\r\n\r\nPlain words\r\n\
             --b\r\nContent-Type: text/html\r\n\r\n{deep}Rich\r\n--b--\r\n"
        );
        let parsed = mail_domain::mime::parse(raw.as_bytes()).expect("a message");
        let FrameBody::Present { html, plain, .. } =
            chosen_frame(&parsed, None, SanitizePolicy::FRAME, Prefer::Html, &WORDS)
        else {
            panic!("a frame is present");
        };
        assert!(plain && html.contains("Plain words"), "{html}");
    }

    /// Which body a frame shows, by what the message carries and what the reader prefers: the
    /// plain text only where it is asked for and there is some.
    #[test]
    fn plain_text_is_shown_only_where_it_is_preferred_and_there_is_some() {
        let alternative = "MIME-Version: 1.0\r\n\
             Content-Type: multipart/alternative; boundary=\"b\"\r\n\r\n\
             --b\r\nContent-Type: text/plain\r\n\r\nPlain words\r\n\
             --b\r\nContent-Type: text/html\r\n\r\n<p>Rich words</p>\r\n--b--\r\n";
        let blank_text = "MIME-Version: 1.0\r\n\
             Content-Type: multipart/alternative; boundary=\"b\"\r\n\r\n\
             --b\r\nContent-Type: text/plain\r\n\r\n \r\n\
             --b\r\nContent-Type: text/html\r\n\r\n<p>Rich words</p>\r\n--b--\r\n";
        let html_only = "MIME-Version: 1.0\r\nContent-Type: text/html\r\n\r\n<p>Rich words</p>\r\n";
        let text_only = "Content-Type: text/plain\r\n\r\nPlain words\r\n";
        // (case, message, preferred, shown as plain text, the words shown)
        let cases = [
            ("both, html", alternative, Prefer::Html, false, "Rich words"),
            (
                "both, plain",
                alternative,
                Prefer::Plain,
                true,
                "Plain words",
            ),
            ("blank text", blank_text, Prefer::Plain, false, "Rich words"),
            ("html only", html_only, Prefer::Plain, false, "Rich words"),
            (
                "text only, html",
                text_only,
                Prefer::Html,
                true,
                "Plain words",
            ),
            (
                "text only, plain",
                text_only,
                Prefer::Plain,
                true,
                "Plain words",
            ),
        ];
        for (case, raw, prefer, plain_wanted, words) in cases {
            let parsed = mail_domain::mime::parse(raw.as_bytes()).expect("a message");
            let FrameBody::Present { html, plain, .. } =
                chosen_frame(&parsed, None, SanitizePolicy::FRAME, prefer, &WORDS)
            else {
                panic!("{case}: a frame is present");
            };
            assert_eq!(plain, plain_wanted, "{case}");
            assert!(html.contains(words), "{case}: {html}");
        }
    }

    #[test]
    fn text_is_escaped_into_the_plain_frame() {
        let FrameBody::Present { html, .. } = plain_frame("a <b> & \"c\"", &WORDS) else {
            panic!("a plain frame is present");
        };
        assert!(html.contains("a &lt;b&gt; &amp; &quot;c&quot;"), "{html}");
    }

    #[test]
    fn an_address_in_plain_text_is_a_link_in_either_direction() {
        for (text, wanted) in [
            (
                "See https://a.test/x?y=1&z=2.",
                "See <a href=\"https://a.test/x?y=1&amp;z=2\" target=\"_blank\"",
            ),
            (
                "Write to ada@example.test",
                "<a href=\"mailto:ada@example.test\"",
            ),
            (
                "\u{5e9}\u{5dc}\u{5d5}\u{5dd} www.a.test",
                "<a href=\"https://www.a.test/\"",
            ),
        ] {
            let FrameBody::Present { html, .. } = plain_frame(text, &WORDS) else {
                panic!("a plain frame is present");
            };
            assert!(html.contains(wanted), "{text}: {html}");
        }
    }

    /// A picture drawn only by a tag that hides it is not one the reader sees, so it is not
    /// among the frame's: the message lists it with its files.
    #[test]
    fn a_picture_only_drawn_hidden_is_not_one_of_the_frame_s() {
        // Two pictures of their own: the same bytes would be the same `data:` URI.
        let part = |name: &str, bytes: &str| {
            format!(
                "--b\r\nContent-Type: image/png\r\nContent-ID: <{name}@x>\r\n\
                 Content-Transfer-Encoding: base64\r\n\r\n{bytes}\r\n"
            )
        };
        let raw = format!(
            "From: a@example.test\r\nMIME-Version: 1.0\r\n\
             Content-Type: multipart/related; boundary=\"b\"\r\n\r\n\
             --b\r\nContent-Type: text/html\r\n\r\n\
             <img src=\"cid:A@x\" style=\"display: none\"><img src=\"cid:B@x\">\r\n\
             {}{}--b--\r\n",
            part("A", "iVBORw0KGgo="),
            part("B", "iVBORw0KGgoA")
        );
        let parsed = mail_domain::mime::parse(raw.as_bytes()).expect("a message");
        let body = html_frame(
            parsed.html.as_deref().expect("html"),
            &parsed.attachments,
            SanitizePolicy::FRAME,
            &WORDS,
        )
        .expect("sanitized");
        let FrameBody::Present { inline, .. } = body else {
            panic!("a frame");
        };
        let drawn: Vec<_> = inline.iter().map(|image| Some(image.cid.clone())).collect();
        assert_eq!(drawn, [mail_domain::ContentId::parse("B@x")]);
    }

    /// An image the frame embedded reads back as its part, by the URI the frame reports it with
    /// (parsed as a URL, as the renderer resolves it); a reference left as `cid:` reads as the
    /// part it names; a remote image, or a `data:` URI the sender wrote, reads as nothing.
    #[test]
    fn an_embedded_image_reads_back_as_its_part() {
        let raw = "From: a@example.test\r\nMIME-Version: 1.0\r\n\
             Content-Type: multipart/related; boundary=\"b\"\r\n\r\n\
             --b\r\nContent-Type: text/html\r\n\r\n\
             <img src=\"cid:logo@x\"><img src=\"cid:gone@x\">\
             <img src=\"https://cdn.example.test/a.png\">\r\n\
             --b\r\nContent-Type: image/png\r\nContent-ID: <logo@x>\r\n\
             Content-Transfer-Encoding: base64\r\n\r\niVBORw0KGgo=\r\n--b--\r\n";
        let parsed = mail_domain::mime::parse(raw.as_bytes()).expect("a message");
        let body = html_frame(
            parsed.html.as_deref().expect("html"),
            &parsed.attachments,
            SanitizePolicy::FRAME,
            &WORDS,
        )
        .expect("sanitized");
        let html = body.frame_html().expect("present");
        let at = html.find("data:image/png;base64,").expect("embedded");
        let uri = &html[at..at + html[at..].find('"').expect("closed")];
        assert_eq!(
            body.inline_part(uri),
            mail_domain::ContentId::parse("logo@x")
        );
        let resolved = url::Url::parse(uri).expect("a URL").to_string();
        assert_eq!(
            body.inline_part(&resolved),
            mail_domain::ContentId::parse("logo@x")
        );
        assert_eq!(
            body.inline_part("cid:<gone@x>"),
            mail_domain::ContentId::parse("gone@x")
        );
        assert_eq!(body.inline_part("https://cdn.example.test/a.png"), None);
        assert_eq!(body.inline_part("data:image/png;base64,R0lGODlh"), None);
        assert_eq!(
            plain_frame("cid:logo@x", &WORDS).inline_part("cid:logo@x"),
            None
        );
    }
}
