use crate::css::{self, Context, Prefix, Settings};
use crate::{Error, ErrorKind, Limits, Result, body, depth};
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;

/// Whether to let the message reach the network when it renders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum RemoteImages {
    /// Default. A remote image is a read receipt the sender did not ask permission for.
    #[default]
    Blocked,
    /// `http` and `https` addresses of images stay, and are listed in
    /// [`Sanitized::remote_fetches`].
    Allowed,
}

/// Whether the sender's CSS survives: its `<style>` sheets, `style`, `class` and `id`
/// attributes, and the old presentational attributes (`bgcolor`, `width`, `align`...) a
/// newsletter's tables are laid out with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum Css {
    /// Default. Every sheet, class, id and presentational attribute goes. A `style` attribute
    /// stays only where [`Builder::style_attribute`] says so, and only as that hook rewrote it.
    #[default]
    Removed,
    /// For a sealed frame that draws the message as the sender laid it out. Every way CSS can
    /// reach the network or run is scrubbed out first ([`scrub_stylesheet`](crate::scrub_stylesheet),
    /// [`scrub_declarations`](crate::scrub_declarations)); the frame's own network refuses the
    /// rest.
    Scrubbed,
}

/// Rewrites a `style` attribute's value, or says (`None`) that none of it stays.
type StyleHook = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// How a [`Sanitizer`] is made.
///
/// ```
/// use email_sanitize::{Css, Limits, RemoteImages, Sanitizer};
///
/// # fn main() -> Result<(), email_sanitize::Error> {
/// let sanitizer = Sanitizer::builder()
///     .remote_images(RemoteImages::Blocked)
///     .css(Css::Scrubbed)
///     .reserved_prefix("app-")
///     .limits(Limits::default())
///     .build()?;
/// # let _ = sanitizer;
/// # Ok(())
/// # }
/// ```
#[derive(Clone)]
pub struct Builder {
    remote_images: RemoteImages,
    css: Css,
    limits: Limits,
    prefix: Option<String>,
    styles: Vec<(&'static str, StyleHook)>,
}

impl Builder {
    /// A builder with every default: remote images blocked, CSS removed, [`Limits::default`],
    /// no reserved prefix.
    #[must_use]
    pub fn new() -> Builder {
        Builder {
            remote_images: RemoteImages::default(),
            css: Css::default(),
            limits: Limits::default(),
            prefix: None,
            styles: Vec::new(),
        }
    }

    /// Whether `http` and `https` images stay. Default [`RemoteImages::Blocked`].
    #[must_use]
    pub fn remote_images(mut self, remote_images: RemoteImages) -> Builder {
        self.remote_images = remote_images;
        self
    }

    /// Whether the sender's CSS stays. Default [`Css::Removed`].
    #[must_use]
    pub fn css(mut self, css: Css) -> Builder {
        self.css = css;
        self
    }

    /// What the sanitizer reads before it refuses. Default [`Limits::default`].
    #[must_use]
    pub fn limits(mut self, limits: Limits) -> Builder {
        self.limits = limits;
        self
    }

    /// Names the program keeps for its own elements, so that no rule of the sender's reaches
    /// them: `"app-"`. A sender's `class` or `id` that starts with it, in any case, loses that
    /// name (an attribute left with nothing is removed); under [`Css::Scrubbed`], a class,
    /// `#id` or identifier in the sender's CSS that starts with it is written with an `x-`
    /// before it, and an attribute selector that names its stem (`app`, as a whole word) is
    /// written as one no element has.
    ///
    /// ASCII letters, digits, `-` and `_`, ending in `-` or `_`; [`build`](Builder::build)
    /// refuses anything else.
    #[must_use]
    pub fn reserved_prefix(mut self, prefix: impl Into<String>) -> Builder {
        self.prefix = Some(prefix.into());
        self
    }

    /// Keep a `style` attribute on `tags` under [`Css::Removed`], as `hook` rewrites it: the
    /// value goes in, what stays (or `None` for nothing) comes out. How a program keeps the few
    /// declarations its own editor writes without keeping a sender's CSS.
    ///
    /// The hook runs on the thread that called [`Sanitizer::sanitize`] and must not call a
    /// sanitizer: such a call is refused with [`ErrorKind::Reentrant`]. Under [`Css::Scrubbed`]
    /// every `style` is scrubbed instead and [`build`](Builder::build) refuses this setting.
    #[must_use]
    pub fn style_attribute(
        mut self,
        tags: &[&'static str],
        hook: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) -> Builder {
        let hook: StyleHook = Arc::new(hook);
        self.styles
            .extend(tags.iter().map(|tag| (*tag, Arc::clone(&hook))));
        self
    }

    /// The sanitizer.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Config`] for a reserved prefix that is not one, or a style hook under
    /// [`Css::Scrubbed`].
    pub fn build(self) -> Result<Sanitizer> {
        let prefix = match &self.prefix {
            Some(raw) => Some(Prefix::new(raw).ok_or(Error::new(ErrorKind::Config(
                "a reserved prefix is ASCII letters, digits, '-' and '_', ending in '-' or '_'",
            )))?),
            None => None,
        };
        if self.css == Css::Scrubbed && !self.styles.is_empty() {
            return Err(Error::new(ErrorKind::Config(
                "a style hook only applies where CSS is removed",
            )));
        }
        Ok(compile(
            self.remote_images,
            self.css,
            self.limits,
            prefix,
            self.styles,
        ))
    }
}

impl Default for Builder {
    fn default() -> Builder {
        Builder::new()
    }
}

impl fmt::Debug for Builder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Builder")
            .field("remote_images", &self.remote_images)
            .field("css", &self.css)
            .field("limits", &self.limits)
            .field("reserved_prefix", &self.prefix)
            .field("style_hooks", &self.styles.len())
            .finish()
    }
}

/// Untrusted HTML made safe to put in a sealed frame. Built once ([`Sanitizer::builder`]) and
/// shared: building one is a few dozen sets and maps, which cost more than cleaning a short
/// reply. Cheap to clone; `Send + Sync`.
///
/// What it keeps is an allowlist (ammonia's): script, style, iframe, object, embed, form, input,
/// button, base, meta, link, svg and every `on*` attribute are absent from it, so they never
/// reach the output. URLs keep `http`, `https`, `mailto` and `cid` only, relative ones are
/// refused, links open in a new window with `rel="noopener noreferrer"`, and comments go. See
/// the README for the full list of what is decided and why.
#[derive(Clone)]
pub struct Sanitizer {
    cleaner: Arc<ammonia::Builder<'static>>,
    css: Css,
    limits: Limits,
    prefix: Option<Prefix>,
}

impl Sanitizer {
    /// A [`Builder`] with every default.
    #[must_use]
    pub fn builder() -> Builder {
        Builder::new()
    }

    /// The sanitized markup, and what had to be removed to get there.
    ///
    /// Anything that cannot be made safe is removed, because the alternative, showing the reader
    /// nothing, is worse than showing the text. The one refusal is of markup past
    /// [`Limits`]: [`ErrorKind::LimitExceeded`], when the caller shows the message as text.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::LimitExceeded`] for markup larger or deeper than [`Limits`] allows;
    /// [`ErrorKind::Reentrant`] when called from inside a [`Builder::style_attribute`] hook.
    ///
    /// ```
    /// use email_sanitize::Sanitizer;
    ///
    /// # fn main() -> Result<(), email_sanitize::Error> {
    /// let safe = Sanitizer::default().sanitize(
    ///     r#"<p>hi</p><script>alert(1)</script><img src="https://tracker.example/p.gif">"#,
    /// )?;
    /// assert!(safe.as_str().contains("hi"));
    /// assert!(!safe.as_str().contains("script"));
    /// // A remote image is not fetched unless the program asks: it is dropped and counted.
    /// assert!(!safe.as_str().contains("tracker.example"));
    /// assert_eq!(safe.blocked_remote(), 1);
    /// # Ok(())
    /// # }
    /// ```
    pub fn sanitize(&self, html: &str) -> Result<Sanitized> {
        // Before anything is counted: a call from inside a hook must not reset the outer one's.
        let _running = Running::enter()?;
        self.limits.check_input(html.len())?;
        depth::check(html, &self.limits)?;
        // What the filter saw is this call's alone: cleared before and taken after, on this
        // thread, which is the one ammonia calls the filter on.
        SEEN.with_borrow_mut(|seen| *seen = Seen::default());
        let cleaner = &*self.cleaner;
        // Twice: a removed element's children stay where it stood, which can leave markup a
        // parser reads back as another tree (a `<table>` a dropped `<object>` left inside a
        // `<p>`). The second pass cleans the tree that markup is, so what is returned reads back
        // as itself.
        let cleaned = cleaner.clean(&cleaner.clean(html).to_string()).to_string();
        let seen = SEEN.with_borrow_mut(std::mem::take);
        let cx = Settings {
            prefix: self.prefix.as_ref(),
            max_depth: self.limits.max_css_depth,
        };
        let (html, body_style) = match self.css {
            Css::Scrubbed => (
                css::scrub_style_elements(&cleaned, &cx),
                body::body_style(html, &cx),
            ),
            Css::Removed => (cleaned, None),
        };
        Ok(Sanitized {
            html,
            blocked_remote: seen.blocked,
            remote: seen.remote,
            body_style,
        })
    }
}

impl Default for Sanitizer {
    /// Remote images blocked, CSS removed, default limits, no reserved prefix.
    fn default() -> Sanitizer {
        compile(
            RemoteImages::default(),
            Css::default(),
            Limits::default(),
            None,
            Vec::new(),
        )
    }
}

impl fmt::Debug for Sanitizer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sanitizer")
            .field("css", &self.css)
            .field("limits", &self.limits)
            .field("reserved_prefix", &self.prefix)
            .finish_non_exhaustive()
    }
}

/// HTML that has been through [`Sanitizer::sanitize`], and what had to be removed to get there.
///
/// The count is not bookkeeping. "Load remote images" is an offer to make network requests on
/// the sender's behalf, and a reader that shows it on every message, including the ones with no
/// images at all and the plain-text ones, has trained its user to ignore the one place it
/// matters. Only the sanitizer knows whether anything was actually dropped, so only it can say.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Sanitized {
    html: String,
    blocked_remote: usize,
    remote: Vec<String>,
    body_style: Option<String>,
}

impl Sanitized {
    /// The sanitized markup, a fragment: it has no `<html>`, `<head>` or `<body>`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.html
    }

    /// The sanitized markup, owned.
    #[must_use]
    pub fn into_string(self) -> String {
        self.html
    }

    /// How many remote fetches were removed: `http` and `https` addresses of what the page
    /// would have loaded as it is shown.
    ///
    /// Zero under [`RemoteImages::Allowed`] by construction: nothing is blocked when nothing is
    /// being blocked.
    #[must_use]
    pub fn blocked_remote(&self) -> usize {
        self.blocked_remote
    }

    /// Every `http`/`https` URL this markup will fetch as it is shown, in document order and
    /// without repeats, as the URL parser writes it (`as_str`): the address a renderer
    /// requests, with the host in lower case, spaces escaped and tabs and newlines gone, not
    /// the sender's spelling of it.
    ///
    /// Empty under [`RemoteImages::Blocked`] by construction. Under `Allowed` it is exactly the
    /// fetch attributes the filter kept, collected as it kept them: a renderer that holds
    /// fetching to this list gets the sanitizer's own answer, not a second reading of its
    /// output by another parser. It widens nothing: the markup is the same with or without it.
    #[must_use]
    pub fn remote_fetches(&self) -> &[String] {
        &self.remote
    }

    /// The sender's `<body>` colours and style as one scrubbed declaration list, for the
    /// document the markup is shown in: the fragment itself has no `<body>`. Only under
    /// [`Css::Scrubbed`].
    ///
    /// Read with a tokenizer that does not know the text of a `<textarea>` or `<style>` is not
    /// markup, so a `<body>` written there is read as the body's; what it gives is scrubbed like
    /// any other style.
    #[must_use]
    pub fn body_style(&self) -> Option<&str> {
        self.body_style.as_deref()
    }
}

impl fmt::Display for Sanitized {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.html)
    }
}

impl AsRef<str> for Sanitized {
    fn as_ref(&self) -> &str {
        &self.html
    }
}

impl From<Sanitized> for String {
    fn from(sanitized: Sanitized) -> String {
        sanitized.html
    }
}

/// What the attribute filter saw in one call: the remote fetches it dropped, and the ones it
/// kept, for [`Sanitized::remote_fetches`].
#[derive(Debug, Default)]
struct Seen {
    blocked: usize,
    remote: Vec<String>,
}

thread_local! {
    /// The filter is shared by every call and must be `Send + Sync`, so what it counts is kept
    /// per thread: a call cleans on its own thread from start to end.
    static SEEN: RefCell<Seen> = RefCell::default();
    /// Whether a call is cleaning on this thread, so a call from inside a style hook (which
    /// would reset [`SEEN`] under the outer one) is refused.
    static RUNNING: Cell<bool> = const { Cell::new(false) };
}

/// A call that is cleaning on this thread, until it is dropped (a panic in a hook included).
struct Running;

impl Running {
    fn enter() -> Result<Running> {
        if RUNNING.replace(true) {
            return Err(Error::new(ErrorKind::Reentrant));
        }
        Ok(Running)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.set(false);
    }
}

fn compile(
    remote: RemoteImages,
    css: Css,
    limits: Limits,
    prefix: Option<Prefix>,
    styles: Vec<(&'static str, StyleHook)>,
) -> Sanitizer {
    // Ammonia's defaults are an allowlist: script, style, iframe, object, embed, form, input,
    // button, base, meta, link, svg and every `on*` attribute are absent from it, so they never
    // reach the serializer. `style` stays off the list unless the sender's CSS is kept, and then
    // every sheet and attribute is scrubbed of what fetches (`css.rs`): ammonia's own CSS filter
    // keeps `url()`.
    // `url_schemes` is global, so it cannot express "cid always, http(s) only on images and only
    // when the program opted in". The attribute filter applies that second rule to attributes
    // ammonia has already scheme-checked.
    let mut builder = ammonia::Builder::new();
    match css {
        Css::Scrubbed => {
            builder
                .rm_clean_content_tags(&["style"])
                .add_tags(&["style", "font", "center"])
                .add_generic_attributes(&PRESENTATIONAL);
        }
        Css::Removed => {
            for (tag, _) in &styles {
                builder.add_tag_attributes(*tag, &["style"]);
            }
        }
    }
    let reserved = prefix.clone();
    let max_depth = limits.max_css_depth;
    builder
        .url_schemes(HashSet::from(["http", "https", "mailto", "cid"]))
        .url_relative(ammonia::UrlRelative::Deny)
        .link_rel(Some("noopener noreferrer"))
        .set_tag_attribute_value("a", "target", "_blank")
        .strip_comments(true)
        .add_clean_content_tags(&UNRENDERED)
        .rm_tag_attributes("blockquote", &["cite"])
        .rm_tag_attributes("del", &["cite"])
        .rm_tag_attributes("ins", &["cite"])
        .rm_tag_attributes("q", &["cite"])
        .attribute_filter(move |element, attribute, value| {
            if attribute == "style" {
                return match css {
                    Css::Scrubbed => {
                        let cx = Settings {
                            prefix: reserved.as_ref(),
                            max_depth,
                        };
                        Some(css::scrub(value, Context::Declarations, &cx))
                    }
                    Css::Removed => styles
                        .iter()
                        .find(|(tag, _)| *tag == element)
                        .and_then(|(_, hook)| hook(value))
                        .map(Cow::Owned),
                };
            }
            if attribute == "class" || attribute == "id" {
                return match &reserved {
                    Some(prefix) => not_reserved(value, prefix),
                    None => Some(Cow::Borrowed(value)),
                };
            }
            if fetches_on_render(attribute) {
                let url = ammonia::Url::parse(value).ok();
                let kept = url.as_ref().is_some_and(|url| match url.scheme() {
                    "cid" => true,
                    "http" | "https" => remote == RemoteImages::Allowed,
                    _ => false,
                });
                // Only `http`/`https` are a fetch a reader could choose to allow: a
                // `javascript:` or `data:` src is not something to offer, and counting it would
                // put the button in front of a user whose answer can only make things worse.
                if let Some(url) = url.filter(|url| matches!(url.scheme(), "http" | "https")) {
                    SEEN.with_borrow_mut(|seen| {
                        if !kept {
                            seen.blocked += 1;
                        } else if !seen.remote.iter().any(|it| it == url.as_str()) {
                            seen.remote.push(url.as_str().to_owned());
                        }
                    });
                }
                kept.then_some(Cow::Borrowed(value))
            } else {
                Some(Cow::Borrowed(value))
            }
        });
    Sanitizer {
        cleaner: Arc::new(builder),
        css,
        limits,
        prefix,
    }
}

/// A sender's `class` or `id` without the program's reserved names (those starting with the
/// prefix, in any case): the frame's document puts elements of the program's own beside the
/// sender's, and its rules for them must reach only them. Nothing is left of an attribute that
/// held only such names.
fn not_reserved<'a>(value: &'a str, prefix: &Prefix) -> Option<Cow<'a, str>> {
    if !value.split_ascii_whitespace().any(|name| prefix.owns(name)) {
        return Some(Cow::Borrowed(value));
    }
    let kept: Vec<&str> = value
        .split_ascii_whitespace()
        .filter(|name| !prefix.owns(name))
        .collect();
    (!kept.is_empty()).then(|| Cow::Owned(kept.join(" ")))
}

/// Elements whose content a browser never draws as text, removed with everything in them.
///
/// Ammonia removes a tag it does not allow and keeps the text inside, which is right for a tag
/// that wraps what the reader sees (`main`, `font` without CSS kept) and wrong for one whose
/// content is never drawn: that content would come out as loose text above or inside the letter,
/// as a `<title>` with a link written into it did. The rule: what a browser leaves undrawn, the
/// sanitizer leaves out:
/// - `title`: it names a window, and is never the page's text;
/// - `template`: inert markup a page clones from script;
/// - `xml`: Outlook's and Word's settings (`<xml><o:OfficeDocumentSettings>`);
/// - `svg`: a drawing, whose `<title>`, `<desc>` and `<text>` are the picture's, not the letter's;
/// - `iframe`, `noembed`, `noframes`, `audio`, `video`, `canvas`: what each shows only where it
///   cannot play;
/// - `select`, `datalist`, `option`: a form's choices, drawn as a control, never as loose words.
///
/// `script` and `style` are already ammonia's own (and `style` is kept as a sheet under
/// [`Css::Scrubbed`]). Not here, because a mail client does draw their content: `noscript` (no
/// mail client runs script), `object` and `embed` (whose content is the fallback shown when the
/// plugin is not), and `textarea`, `button` and `math`. Nor `head`: mail is parsed as a
/// fragment, where `<head>` is no element and what was in it (a `<style>` kept under
/// [`Css::Scrubbed`] among it) stands on its own.
const UNRENDERED: [&str; 13] = [
    "title", "template", "xml", "svg", "iframe", "noembed", "noframes", "audio", "video", "canvas",
    "select", "datalist", "option",
];

/// The attributes a sender's layout is written in, kept with [`Css::Scrubbed`]. `background` is
/// not among them: it is a fetch, and `fetches_on_render` drops it.
const PRESENTATIONAL: [&str; 14] = [
    "style",
    "class",
    "id",
    "bgcolor",
    "width",
    "height",
    "align",
    "valign",
    "border",
    "cellpadding",
    "cellspacing",
    "color",
    "face",
    "size",
];

/// Attributes that cause a fetch when the document is shown.
///
/// `href` on an anchor is a click, not a fetch. `srcset`, `poster` and `background` are not on
/// the allowlist; matching them here drops them if a later edit allows the attribute without
/// also scheme-checking it. Ammonia does not treat `srcset` as a URL.
fn fetches_on_render(attribute: &str) -> bool {
    matches!(attribute, "src" | "srcset" | "poster" | "background")
}
