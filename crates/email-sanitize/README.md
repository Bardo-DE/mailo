# email-sanitize

Untrusted email HTML made safe to show, with no I/O: an allowlist sanitizer on
[ammonia](https://crates.io/crates/ammonia), a CSS scrub that takes out everything that fetches
or runs, and limits on what it will read. Nothing here opens a file, reads a clock or draws a
window; what you do with the markup is yours.

Built for showing mail from strangers in a sealed frame. The output carries no script, no event
handler, no `javascript:` URL and, with remote images blocked, nothing that fetches from the
network.

```rust
use email_sanitize::{Css, RemoteImages, Sanitizer};

# fn main() -> Result<(), email_sanitize::Error> {
let sanitizer = Sanitizer::builder()
    .remote_images(RemoteImages::Blocked)
    .css(Css::Scrubbed)
    .reserved_prefix("app-")
    .build()?;

let safe = sanitizer.sanitize(
    r#"<p onclick="steal()" class="app-inset">See <img src="https://tracker.test/p.gif"> the notes.</p>"#,
)?;
assert!(!safe.as_str().contains("onclick"));
assert!(!safe.as_str().contains("tracker.test"));
assert!(!safe.as_str().contains("app-"));
// The one image was dropped, and counted: ask the reader before loading it.
assert_eq!(safe.blocked_remote(), 1);
# Ok(())
# }
```

Build a `Sanitizer` once and share it: it is `Send + Sync`, cheap to clone, and building one
costs more than cleaning a short reply.

## What is decided

- **Elements and attributes** are ammonia's allowlist. `script`, `style`, `iframe`, `object`,
  `embed`, `form`, `input`, `button`, `base`, `meta`, `link`, `svg` and every `on*` attribute are
  not in it. Elements a browser never draws as text (`title`, `template`, `xml`, `svg`,
  `iframe`, `audio`, `video`, `canvas`, `select`, `datalist`, `option`...) go with their content,
  so it does not come out as loose text.
- **URLs** keep `http`, `https`, `mailto` and `cid`. Relative URLs are refused. `data:` and
  `javascript:` are refused, so a sender's `data:` images do not get through. A program that
  wants a message's own inline images embeds them itself after sanitizing, from the `cid:`
  references that stay.
- **Links** open in a new window with `rel="noopener noreferrer"`; `cite` is removed.
- **Fetches.** `src`, `srcset`, `poster` and `background` are fetches. `cid:` is the message's
  own part and stays; `http` and `https` stay only under `RemoteImages::Allowed`, where they are
  listed in `Sanitized::remote_fetches` (as the URL parser writes them, which is what a renderer
  requests). Under `Blocked` they are removed and counted in `Sanitized::blocked_remote`, which
  counts only what the reader could choose to load.
- **Twice.** Removing an element can leave markup a parser reads back as another tree, so the
  markup is cleaned twice and what is returned reads back as itself.

## The CSS options

`Css::Removed` (the default) drops every sheet, `class`, `id`, `style` and presentational
attribute. A program that writes a few styles of its own keeps them with
`Builder::style_attribute(tags, hook)`: the hook rewrites each `style` value, and must not call a
sanitizer (such a call is refused with `ErrorKind::Reentrant`).

`Css::Scrubbed` keeps the sender's layout for a frame that draws the message as it was laid out:
`<style>` sheets, `class`, `id`, `style`, and `bgcolor`, `width`, `align` and the other
attributes a newsletter's tables are written in. `Sanitized::body_style` carries the `<body>`'s
own colours and style, since the fragment has no body.

### What the CSS scrub removes

The CSS is tokenized with `cssparser`, the tokenizer a browser engine uses, so an escape such as
`u\72l(` is read as the engine reads it. Written back token by token, it leaves out:

- every function that takes or builds a URL: `url()`, `src()`, `image()`, `image-set()`,
  `cross-fade()`, `element()`, `paint()`, `attr()`, `-moz-image-rect()`, `-webkit-canvas()`,
  and their vendor forms; each becomes `none`. `expression()` goes the same way;
- `@import`, and the declarations `behavior` and `-moz-binding`;
- `position: fixed` and `position: sticky`: an element that stays where the program's own
  interface would be could pose as it. `absolute` and `relative` stay, since the frame is a box
  of its own;
- comments, bad tokens, `<!--`, `-->` and a bare `<`, which is the only way a sheet could read as
  markup;
- anything nested past `Limits::max_css_depth`: the declaration or rule holding it.

`scrub_declarations` and `scrub_stylesheet` run the scrub on their own.

**Residual.** Animations and transitions are kept, so a hostile mail can spend a frame's time;
and `position: absolute` can cover the rest of its frame. Neither reaches outside the frame. A
program that cares caps them with its renderer, or draws `Css::Removed`.

### Reserved names

`Builder::reserved_prefix("app-")` keeps a sender out of the names the program uses for its own
elements. A sender's `class` or `id` starting with it loses that name; in kept CSS, a class, `#id`
or identifier starting with it is written with `x-` before it, and an attribute selector that
names `app` (as its tokens decode, `a\70p` included) is written as one no element has.
Best-effort: a name built by a substring match (`[class*=pp-in]`) is not seen, so give the
program's own elements their rules inline too.

## Limits

`Limits` bounds what a stranger's markup can cost: `max_input` (16 MiB), `max_depth` (256
elements of nesting, read with a tokenizer before any tree is built, so a hundred thousand
`<div>`s is an error and not a stack overflow) and `max_css_depth` (64). Past the first two,
`sanitize` returns `ErrorKind::LimitExceeded`, and the caller shows the message as text.

## html5ever

The sanitizer's output is meant to be read by the same HTML parser that wrote it. `ammonia` 4.2
serializes with html5ever 0.40; a program that parses this crate's output (to lower it to blocks,
say) should use that version, and not another generation: a parser differential is where mutation
XSS lives. This crate pins it to match.

## Features

None.

Part of [mailo](https://github.com/Bardo-DE/mailo). Licensed under MIT or Apache-2.0, at your
option.
