use crate::reader::reading::{Reader, initial};
use crate::ui::fixtures::{
    click, dispatching, held_and_remote, reader_markup, realistic, rebuild_into, seeded,
    settle_quiet, settle_quiet_seen, thread_like,
};
use dioxus::prelude::*;
use dioxus_core::VirtualDom;
use mail_core::client::testing::Store;
use mail_domain::*;
use mail_ui_kit::view::Shell;
use std::sync::Arc;

#[test]
fn the_avatar_is_the_first_character_not_the_first_byte() {
    // `校園` is three bytes per character. Indexing the bytes and casting would not be `校`.
    const CASES: &[(&str, char)] = &[
        ("Ada", 'A'),
        ("github", 'G'),
        ("校園資訊網路中心", '校'),
        ("émail", 'É'),
        ("", '?'),
    ];
    let mut failures = Vec::new();
    for (name, expect) in CASES {
        let got = initial(name);
        if got != *expect {
            failures.push(format!("{name:?}: got {got:?}, want {expect:?}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

fn text_of(markup: &str, class: &str) -> String {
    // The avatar is the UI kit's `span.ds-avatar`, the sender's name its first headline `Label`.
    let needles: Vec<String> = match class {
        // The UI kit's avatar, or the letter the brand logo falls back to.
        "reader-av" => vec![
            r#"class="ds-avatar""#.to_owned(),
            r#"class="reader-av""#.to_owned(),
        ],
        "reader-from" => vec![
            r#"data-style="headline""#.to_owned(),
            r#"class="reader-from""#.to_owned(),
        ],
        other => vec![format!(r#"class="{other}""#)],
    };
    let Some((_, rest)) = needles.iter().find_map(|needle| markup.split_once(needle)) else {
        panic!("no {class} in:\n{markup}");
    };
    let rest = rest.split_once('>').map_or(rest, |(_, after)| after);
    let end = rest.find('<').unwrap_or(rest.len());
    rest[..end].to_owned()
}

/// Nothing wrapped the iframe. A `<div` between the article and the frame is a new parent,
/// and a new parent reloads the document.
fn no_div_between_article_and_iframe(markup: &str) {
    let Some(start) = markup.find("<article") else {
        panic!("no article:\n{markup}");
    };
    // The head holds the Reader / Original switch, which is the UI kit's `div`: the frame's parent is
    // what must not change, so what is measured is what follows the head.
    let start = start + markup[start..].find("</header>").unwrap_or(0);
    let Some(rel) = markup[start..].find("<iframe") else {
        panic!("no iframe:\n{markup}");
    };
    let between = &markup[start..start + rel];
    assert!(
        !between.contains("<div"),
        "a div between article and its iframe reparents the frame:\n{between}"
    );
}

#[tokio::test]
async fn the_reader_does_not_offer_to_load_images_a_message_does_not_have() {
    // The offer sat above every conversation in the mailbox — plain text included — because
    // nothing asked whether anything had been blocked. A control that is always on screen is
    // furniture, and this one asks the user to make network requests on a sender's behalf.
    let (store, _dir) = realistic().await;
    let thread = thread_like(&store, "rust-lang").await;
    let markup = reader_markup(store, thread).await;

    assert!(
        markup.contains("Tracking issue"),
        "the body is there: {markup}"
    );
    assert!(
        !markup.contains("Load remote images"),
        "offered to load images for a message that has none:\n{markup}"
    );
    assert!(
        !markup.contains(mail_ui_model::copy::controls::LOAD_IMAGES),
        "offered to load images for a message that has none:\n{markup}"
    );
    assert!(
        !markup.contains(mail_ui_model::copy::status::IMAGES_HIDDEN),
        "a consent bar for a message with nothing remote:\n{markup}"
    );
    assert_eq!(text_of(&markup, "reader-av"), "G", "{markup}");
    assert_eq!(text_of(&markup, "reader-from"), "GitHub", "{markup}");
    assert!(
        markup.contains("sandbox=\"\""),
        "the frame is not sandboxed:\n{markup}"
    );
    no_div_between_article_and_iframe(&markup);
}

#[tokio::test]
async fn the_reader_offers_to_load_images_when_it_blocked_some() {
    // And the other direction, so the gate is not simply "never".
    let (store, _dir) = realistic().await;
    let thread = thread_like(&store, "receipt").await;
    let markup = reader_markup(store, thread).await;

    assert!(
        markup.contains(mail_ui_model::copy::controls::LOAD_IMAGES),
        "a tracking pixel was blocked and nothing said so:\n{markup}"
    );
    assert!(
        markup.contains(mail_ui_model::copy::status::IMAGES_HIDDEN),
        "the offer does not say what agreeing does:\n{markup}"
    );
    assert!(
        !markup.contains("track.stripe.test"),
        "the blocked URL reached the document:\n{markup}"
    );
    no_div_between_article_and_iframe(&markup);
}

#[component]
fn Open(thread: ThreadId) -> Element {
    let shell = use_signal(Shell::default);
    rsx! { ui_components::prelude::Ds { appearance: ui_components::prelude::Appearance::default(), material: ui_components::prelude::Material::Window, Reader { thread, shell } } }
}

fn consent_buttons(markup: &str) -> usize {
    let Some(at) = markup.find(r#"class="images-hidden""#) else {
        panic!("no images line:\n{markup}");
    };
    let rest = &markup[at..];
    let end = rest.find("<iframe").unwrap_or(rest.len());
    rest[..end].matches("<button").count()
}

#[tokio::test]
async fn showing_images_removes_the_consent_button() {
    // The bar asks with one button; the click takes the bar away, and the blocked URL is what
    // the click is allowed to reveal.
    dispatching();
    let (store, _dir) = realistic().await;
    let thread = thread_like(&store, "receipt").await;
    let mut dom = VirtualDom::new_with_props(Open, OpenProps { thread })
        .with_root_context(crate::ui::fixtures::client(&store));
    let seen = rebuild_into(&mut dom).merge(settle_quiet_seen(&mut dom).await);
    let before = dioxus_ssr::render(&dom);
    assert_eq!(
        consent_buttons(&before),
        1,
        "the blocked bar should have one Show images button:\n{before}"
    );
    assert!(
        !before.contains("track.stripe.test"),
        "the URL was on the page before consent:\n{before}"
    );

    let id = seen.one("aria-label", mail_ui_model::copy::controls::LOAD_IMAGES);
    click(&mut dom, id);
    settle_quiet(&mut dom).await;
    let after = dioxus_ssr::render(&dom);
    // Once shown, images say nothing more: the bar goes with the question it asked.
    assert!(
        !after.contains(r#"class="images-hidden""#) && !after.contains("Showing remote images"),
        "a banner stayed after consent:\n{after}"
    );
    assert!(
        after.contains("track.stripe.test"),
        "consent did not let the image through:\n{after}"
    );
}

/// The tiles of the attachment strip, each as rendered.
///
/// Taken from that strip alone. A `contains("Download")` over the whole page would pass for
/// any screen that mentioned the word.
fn attachment_tiles(markup: &str) -> Vec<&str> {
    let Some((_, rest)) = markup.split_once(r#"class="att-strip""#) else {
        panic!("the reader drew no attachment strip:\n{markup}");
    };
    let strip = rest.split("</article>").next().unwrap_or(rest);
    let mut tiles: Vec<&str> = strip.split(r#"<div class="att-tile""#).skip(1).collect();
    // What follows the last tile is the rest of the message, not part of it.
    if let Some(last) = tiles.last_mut() {
        *last = last.split("<iframe").next().unwrap_or(last);
    }
    tiles
}

fn tile_has(tile: &str, name: &str, size: &str, action: &str) -> Result<(), String> {
    // the UI kit's Button sets its label in a span.
    let button = format!(">{action}</span></button>");
    let mut missing = Vec::new();
    for needle in [name, size, button.as_str()] {
        if !tile.contains(needle) {
            missing.push(needle.to_owned());
        }
    }
    if tile.contains('\u{1f4ce}') {
        missing.push("emoji paperclip".to_owned());
    }
    if tile.matches("<button").count() != 1 {
        missing.push(format!("{} buttons", tile.matches("<button").count()));
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!("missing {} in {tile}", missing.join(", ")))
    }
}

#[tokio::test]
async fn a_held_part_offers_save_and_a_remote_part_offers_download() {
    let (store, _dir) = held_and_remote().await;
    let thread = thread_like(&store, "quarterly").await;
    let markup = reader_markup(store, thread).await;
    let tiles = attachment_tiles(&markup);
    assert_eq!(tiles.len(), 2, "expected two tiles:\n{markup}");
    let mut failures = Vec::new();
    for (tile, name, size, action) in [
        (tiles[0], "notes.txt", "1.5 kB", "Save"),
        (tiles[1], "report.pdf", "up to 5.0 MB", "Download"),
    ] {
        if let Err(why) = tile_has(tile, name, size, action) {
            failures.push(why);
        }
    }
    assert!(
        failures.is_empty(),
        "the tiles are not Save for the held part and Download for the remote one:\n{}",
        failures.join("\n")
    );
    assert!(
        !markup.contains("frame-note"),
        "a plain-text message claimed a sandboxed frame:\n{markup}"
    );
}

#[tokio::test]
async fn older_messages_are_one_line_and_a_press_opens_one() {
    dispatching();
    let (store, _dir) = seeded().await;
    let thread = ThreadId::generate();
    // Newest first, as `add_from` dates them. All read, so only the last is open of itself.
    add_read(
        &store,
        thread,
        "fold",
        &[
            (
                "newest words",
                html_message("newest", "<p>newest words</p>"),
            ),
            (
                "middle words",
                html_message("middle", "<p>middle words</p>"),
            ),
            (
                "oldest words",
                html_message("oldest", "<p>oldest words</p>"),
            ),
        ],
    )
    .await;
    let mut dom = VirtualDom::new_with_props(Open, OpenProps { thread })
        .with_root_context(crate::ui::fixtures::client(&store));
    let seen = rebuild_into(&mut dom).merge(settle_quiet_seen(&mut dom).await);
    let page = dioxus_ssr::render(&dom);
    assert_eq!(page.matches("class=\"fold-line\"").count(), 2, "{page}");
    assert_eq!(page.matches("<iframe").count(), 1, "{page}");
    assert!(iframe_srcdoc(&page).contains("newest words"), "{page}");
    // The line says who and a snippet of what.
    assert!(
        page.contains("oldest words") && page.contains("middle words"),
        "{page}"
    );

    let lines = seen.all(
        "aria-label",
        mail_ui_model::copy::aria::open_message("Ada").as_str(),
    );
    assert_eq!(lines.len(), 2, "{page}");
    click(&mut dom, lines[0]);
    settle_quiet(&mut dom).await;
    let after = dioxus_ssr::render(&dom);
    assert_eq!(after.matches("class=\"fold-line\"").count(), 1, "{after}");
    assert_eq!(after.matches("<iframe").count(), 2, "{after}");
}

pub(super) fn html_message(subject: &str, html: &str) -> Vec<u8> {
    format!(
        "From: Ada <ada@example.test>\r\nSubject: {subject}\r\nMIME-Version: 1.0\r\n\
         Content-Type: text/html; charset=utf-8\r\n\r\n{html}\r\n"
    )
    .into_bytes()
}

pub(super) fn text_message(subject: &str, content_type: &str, body: &str) -> Vec<u8> {
    format!(
        "From: Ada <ada@example.test>\r\nSubject: {subject}\r\nMIME-Version: 1.0\r\n\
         Content-Type: {content_type}\r\n\r\n{body}"
    )
    .into_bytes()
}

/// One thread whose messages are `parts`: `(subject, raw)`.
///
/// The directory is part of the return so the store's files outlive the call.
pub(super) async fn thread_of(
    parts: &[(&str, Vec<u8>)],
) -> (Arc<Store>, ThreadId, tempfile::TempDir) {
    let (store, dir) = seeded().await;
    let thread = add_thread(&store, "body", parts).await;
    (store, thread, dir)
}

/// A new thread of `parts` in `store`, its messages keyed `{tag}{index}@example.test`.
pub(super) async fn add_thread(store: &Store, tag: &str, parts: &[(&str, Vec<u8>)]) -> ThreadId {
    let thread = ThreadId::generate();
    add_to(store, thread, tag, parts).await;
    thread
}

/// `parts` arriving in `thread`, keyed `{tag}{index}@example.test`: a tag no other call used.
pub(super) async fn add_to(store: &Store, thread: ThreadId, tag: &str, parts: &[(&str, Vec<u8>)]) {
    let ada = Address {
        name: Some("Ada".to_owned()),
        email: "ada@example.test".parse().unwrap(),
    };
    add_from(store, thread, tag, &ada, parts).await;
}

/// [`add_to`], each message stored as from `from`.
pub(super) async fn add_from(
    store: &Store,
    thread: ThreadId,
    tag: &str,
    from: &Address,
    parts: &[(&str, Vec<u8>)],
) {
    add_as(store, thread, tag, from, parts, ReadState::Unread).await;
}

/// [`add_to`], every message read already.
async fn add_read(store: &Store, thread: ThreadId, tag: &str, parts: &[(&str, Vec<u8>)]) {
    add_as(store, thread, tag, &ada(), parts, ReadState::Read).await;
}

/// [`add_from`], each message stored as `read`.
async fn add_as(
    store: &Store,
    thread: ThreadId,
    tag: &str,
    from: &Address,
    parts: &[(&str, Vec<u8>)],
    read: ReadState,
) {
    // `body{index}`, not `m{index}`: the seeded store already holds `m1@example.test`,
    // and a second message under that key is the same message to the store.
    let mut fetched = Vec::new();
    for (index, (subject, bytes)) in parts.iter().enumerate() {
        let raw = mail_core::client::testing::seed::put_blob(store, bytes).await;
        let message = Message {
            id: MessageId::generate(),
            thread,
            account: crate::ui::fixtures::acct_account(),
            key: MessageKey::Rfc(
                mail_domain::RfcMessageId::parse(&format!("{tag}{index}@example.test")).unwrap(),
            ),
            date: jiff::Timestamp::now() - jiff::SignedDuration::from_hours(index as i64),
            from: Some(from.clone()),
            reply_to: vec![],
            to: vec![],
            cc: vec![],
            bcc: vec![],
            subject: (*subject).to_owned(),
            in_reply_to: None,
            references: vec![],
            rfc_message_id: mail_domain::RfcMessageId::parse(&format!("{tag}{index}@example.test")),
            read,
            star: Star::Unstarred,
            flag: mail_domain::Hue::Red,
            mailbox: MailboxRole::Inbox,
            labels: vec![],
            body: Body::Present {
                text: Some((*subject).to_owned()),
                raw,
            },
            attachments: vec![],
        };
        fetched.push(Fetched {
            remote: RemoteRef::Pop {
                uidl: format!("{tag}-u{index}"),
            },
            key: message.key.clone(),
            raw,
            message,
        });
    }
    mail_core::client::testing::core::write::ingest(
        store,
        &crate::ui::fixtures::acct_account(),
        Ingest {
            mailbox: MailboxRef {
                account: crate::ui::fixtures::acct_account(),
                path: "INBOX".to_owned(),
            },
            validity: UidValidity::Same,
            cursor: Some(SyncCursor::Pop),
            messages: fetched,
            flags: vec![],
            flag_colors: Vec::new(),
            labels: vec![],
            label_names: Vec::new(),
            provider_threads: Vec::new(),
            gone: vec![],
        },
        &[],
        jiff::Timestamp::now(),
    )
    .await
    .expect("the messages are written");
}

/// Render, one frame at a time, until a frame has an iframe in it, and stop on that frame: what
/// the reader sends off the thread once it has its thread (the senders' checks, a large message's
/// rendering) has not landed in it. What the renders gave ids to is added to `seen`.
pub(super) async fn until_framed(dom: &mut VirtualDom, seen: &mut crate::ui::fixtures::Seen) {
    let bound = std::time::Duration::from_secs(10);
    let framed = async {
        while !dioxus_ssr::render(dom).contains("<iframe") {
            dom.wait_for_work().await;
            dom.render_immediate(seen);
        }
    };
    let framed = tokio::time::timeout(bound, framed).await.is_ok();
    assert!(
        framed,
        "no frame within {bound:?}:\n{}",
        dioxus_ssr::render(dom)
    );
}

pub(super) fn iframe_srcdoc(page: &str) -> String {
    let Some(at) = page.find("<iframe") else {
        panic!("no iframe:\n{page}");
    };
    let tag = &page[at..];
    let Some(end) = tag.find('>') else {
        panic!("iframe tag was not closed:\n{tag}");
    };
    let open = &tag[..end];
    let key = "srcdoc=\"";
    let Some(start) = open.find(key) else {
        panic!("iframe has no srcdoc: {open}");
    };
    open[start + key.len()..]
        .split('"')
        .next()
        .unwrap_or("")
        .to_owned()
}

#[tokio::test]
async fn a_message_past_the_frames_room_is_rendered_off_the_thread_and_then_drawn() {
    // The newest message is small and is drawn on the frame that opens the conversation; the
    // older one is larger than all the room that frame has, so it is drawn as its frame's empty
    // box first and filled once its rendering lands.
    let long = format!(
        "<p>the long one</p>{}",
        "<p>quarterly widgets</p>".repeat(mail_logic::frames::INLINE_BYTES as usize / 16)
    );
    let (store, thread, _dir) = thread_of(&[
        ("short", html_message("short", "<p>the short one</p>")),
        ("long", html_message("long", &long)),
    ])
    .await;
    let mut dom = VirtualDom::new_with_props(Open, OpenProps { thread })
        .with_root_context(crate::ui::fixtures::client(&store));
    crate::ui::fixtures::rebuild_into(&mut dom);
    // The thread is read; the long message is still being rendered off the thread when the
    // first frame has the short one drawn.
    until_framed(&mut dom, &mut crate::ui::fixtures::Seen::default()).await;
    let first = dioxus_ssr::render(&dom);
    assert_eq!(first.matches("<iframe").count(), 1, "{first}");
    assert!(iframe_srcdoc(&first).contains("the short one"), "{first}");
    assert!(
        first.contains("aria-busy=\"true\""),
        "no placeholder:\n{first}"
    );

    let give_up = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let mut page = first;
    while page.contains("aria-busy=\"true\"") && std::time::Instant::now() < give_up {
        let more = tokio::time::timeout(std::time::Duration::from_millis(200), dom.wait_for_work());
        if more.await.is_ok() {
            dom.render_immediate(&mut dioxus_core::NoOpMutations);
        }
        page = dioxus_ssr::render(&dom);
    }
    assert_eq!(page.matches("<iframe").count(), 2, "{page}");
    assert!(
        page.contains("the long one"),
        "the long one never landed:\n{page}"
    );
    assert!(!page.contains("aria-busy=\"true\""), "{page}");
}

#[tokio::test]
async fn the_frame_renders_html_body_in_sandboxed_iframe() {
    let html = "<p>Hello <b>world</b></p><script>alert('xss')</script>";
    let (store, thread, _dir) = thread_of(&[("html test", html_message("html test", html))]).await;
    let markup = reader_markup(store, thread).await;
    assert!(
        markup.contains("<iframe"),
        "no iframe in reader markup:\n{markup}"
    );
    assert!(
        markup.contains("sandbox=\"\""),
        "iframe is not sandboxed:\n{markup}"
    );
    let srcdoc = iframe_srcdoc(&markup);
    assert!(
        srcdoc.contains("Hello"),
        "body missing from srcdoc: {srcdoc}"
    );
    assert!(
        !srcdoc.contains("alert"),
        "script was not sanitized: {srcdoc}"
    );
}

#[tokio::test]
async fn plain_text_body_is_rendered_in_sandboxed_iframe() {
    let text =
        "Hello Ada,\n\nThis is a plain-text email with special characters: <>&.\n\nBest,\nSam";
    let (store, thread, _dir) = thread_of(&[(
        "plain test",
        text_message("plain test", "text/plain; charset=utf-8", text),
    )])
    .await;
    let markup = reader_markup(store, thread).await;
    assert!(
        markup.contains("<iframe"),
        "no iframe in reader markup:\n{markup}"
    );
    assert!(
        markup.contains("sandbox=\"\""),
        "iframe is not sandboxed:\n{markup}"
    );
    let srcdoc = iframe_srcdoc(&markup);
    assert!(
        srcdoc.contains("Hello Ada"),
        "text missing from srcdoc: {srcdoc}"
    );
    assert!(
        srcdoc.contains("&#38;lt;&#38;gt;&#38;amp;"),
        "special characters not escaped: {srcdoc}"
    );
    assert!(
        srcdoc.contains("color-scheme: light dark"),
        "color scheme styling missing: {srcdoc}"
    );
}

/// The reader over `thread` as a window whose Privacy relay or proxy is `problem` provides it.
#[component]
fn OpenRouted(thread: ThreadId, problem: Option<mail_ui_model::settings::RouteProblem>) -> Element {
    let routed = use_memo(move || problem);
    use_context_provider(|| routed);
    let shell = use_signal(Shell::default);
    rsx! { ui_components::prelude::Ds { appearance: ui_components::prelude::Appearance::default(), material: ui_components::prelude::Material::Window, Reader { thread, shell } } }
}

/// A relay or proxy that cannot be used is said where Load Images would be, and offers neither it
/// nor Always Load from: the images are not fetched straight to make up for it.
#[tokio::test]
async fn an_unusable_route_says_so_in_place_of_load_images() {
    use mail_ui_model::settings::RouteProblem;
    let html = "<p>Look at this:</p><img src=\"https://remote.example/pixel.png\">";
    for problem in [
        RouteProblem::Relay,
        RouteProblem::RelayKey,
        RouteProblem::Proxy,
    ] {
        let (store, thread, _dir) =
            thread_of(&[("tracker test", html_message("tracker test", html))]).await;
        let mut dom = VirtualDom::new_with_props(
            OpenRouted,
            OpenRoutedProps {
                thread,
                problem: Some(problem),
            },
        )
        .with_root_context(crate::ui::fixtures::client(&store));
        crate::ui::fixtures::rebuild_into(&mut dom);
        settle_quiet(&mut dom).await;
        let markup = dioxus_ssr::render(&dom);
        assert!(
            markup.contains(mail_ui_model::copy::status::images_not_routed(problem)),
            "{problem:?}: the line is missing:\n{markup}"
        );
        assert!(
            !markup.contains(mail_ui_model::copy::controls::LOAD_IMAGES),
            "{problem:?}: Load Images is still offered:\n{markup}"
        );
    }
}

#[tokio::test]
async fn blocked_remote_images_trigger_consent_banner() {
    let html = "<p>Look at this:</p><img src=\"https://remote.example/pixel.png\">";
    let (store, thread, _dir) =
        thread_of(&[("tracker test", html_message("tracker test", html))]).await;
    let markup = reader_markup(store, thread).await;
    assert!(
        markup.contains(mail_ui_model::copy::status::IMAGES_HIDDEN),
        "banner missing:\n{markup}"
    );
    assert!(
        markup.contains(mail_ui_model::copy::controls::LOAD_IMAGES),
        "show images button missing:\n{markup}"
    );
    let srcdoc = iframe_srcdoc(&markup);
    assert!(
        !srcdoc.contains("remote.example/pixel.png"),
        "remote image was not blocked in srcdoc:\n{srcdoc}"
    );
}

/// A pixel from `remote.example`, from Ada at `example.test`, whose receiving server says DMARC
/// passed for her domain when `dmarc` holds and says nothing otherwise.
fn pixel_from_ada(dmarc: bool) -> Vec<u8> {
    let checked = if dmarc {
        "Authentication-Results: mx.example.test; spf=pass smtp.mailfrom=example.test;\r\n \
         dkim=pass header.d=example.test; dmarc=pass header.from=example.test\r\n"
    } else {
        ""
    };
    let mut raw = checked.as_bytes().to_vec();
    raw.extend(html_message(
        "pixel",
        "<p>Look at this:</p><img src=\"https://remote.example/pixel.png\">",
    ));
    raw
}

/// A config directory whose `settings.toml` says `edit`, and the window directories over it.
fn configured(
    edit: impl FnOnce(&mut mail_ui_model::settings::MailSettings),
) -> (tempfile::TempDir, mail_ui_kit::appearance::WindowDirs) {
    let dir = tempfile::tempdir().unwrap();
    let dirs = mail_ui_kit::appearance::WindowDirs {
        config: dir.path().join("config"),
        state: dir.path().join("state"),
    };
    mail_ui_model::settings::change(
        &mail_ui_model::settings::SettingsFile::in_dir(&dirs.config),
        edit,
    )
    .unwrap();
    (dir, dirs)
}

/// What `settings.toml` under `dirs` says now.
fn stored(dirs: &mail_ui_kit::appearance::WindowDirs) -> mail_ui_model::settings::MailSettings {
    mail_ui_model::settings::load(&mail_ui_model::settings::SettingsFile::in_dir(&dirs.config))
}

/// The reader over `thread`, under the settings in the `WindowDirs` it is handed, as a window
/// provides them (`prefs::use_prefs`), so "Always Load from" has somewhere to write.
#[component]
fn OpenConfigured(thread: ThreadId) -> Element {
    let dirs = try_consume_context::<mail_ui_kit::appearance::WindowDirs>();
    let _ = mail_ui_kit::prefs::use_prefs(dirs.as_ref());
    let shell = use_signal(Shell::default);
    rsx! { ui_components::prelude::Ds { appearance: ui_components::prelude::Appearance::default(), material: ui_components::prelude::Material::Window, Reader { thread, shell } } }
}

/// One message from `from` in a thread of its own, opened under `dirs`' settings.
async fn open_configured(
    dirs: &mail_ui_kit::appearance::WindowDirs,
    from: &Address,
    raw: Vec<u8>,
) -> (VirtualDom, crate::ui::fixtures::Seen, tempfile::TempDir) {
    dispatching();
    let (store, dir) = seeded().await;
    let thread = ThreadId::generate();
    add_from(&store, thread, "images", from, &[("pixel", raw)]).await;
    let mut dom = VirtualDom::new_with_props(OpenConfigured, OpenConfiguredProps { thread })
        .with_root_context(crate::ui::fixtures::client(&store))
        .with_root_context(mail_ui_kit::cache::looks())
        .with_root_context(dirs.clone());
    let mut seen = rebuild_into(&mut dom);
    // The reader has its thread once its frame is drawn; the sender's checks come after.
    until_framed(&mut dom, &mut seen).await;
    (dom, seen, dir)
}

/// Let `dom` finish what it sent off the thread (the senders' checks, `images::look_later`) and
/// draw what landed: until nothing more arrives for a while, or ten seconds. What the renders
/// gave ids to is added to `seen`.
async fn settle(dom: &mut VirtualDom, seen: &mut crate::ui::fixtures::Seen) -> String {
    let quiet = std::time::Duration::from_millis(300);
    let bound = std::time::Duration::from_secs(10);
    crate::ui::fixtures::settle_until(dom, seen, quiet, bound, |_| true).await;
    dioxus_ssr::render(dom)
}

/// Whether the sender's checks have been read in the window [`open_configured`] opened. Asked after
/// a frame is drawn, a no means that frame was drawn without them; they are read off the thread,
/// so they may have landed before even the first.
fn checks_read(dom: &VirtualDom) -> bool {
    use mail_core::client::message::{Looks, Read};
    let looks = dom.in_scope(
        dioxus::dioxus_core::ScopeId::ROOT,
        consume_context::<std::sync::Arc<Looks>>,
    );
    looks.reads(Read::Checks) > 0
}

fn ada() -> Address {
    Address {
        name: Some("Ada".to_owned()),
        email: "ada@example.test".parse().unwrap(),
    }
}

/// Whether the reader drew the pixel: in the frame, not blocked, with nothing asking about it.
fn loaded_pixel(markup: &str) -> bool {
    iframe_srcdoc(markup).contains("remote.example/pixel.png")
        && !markup.contains(mail_ui_model::copy::status::IMAGES_HIDDEN)
}

#[tokio::test]
async fn always_opens_with_images_and_no_blocked_banner() {
    // No checks at all: Always does not ask who the sender is, only where the message is filed,
    // so the first frame already has the images; nothing waits.
    let (_config, dirs) = configured(|settings| {
        settings.reading.remote_images = mail_ui_model::settings::LoadRemoteImages::Always;
    });
    let (dom, _seen, _dir) = open_configured(&dirs, &ada(), pixel_from_ada(false)).await;
    let markup = dioxus_ssr::render(&dom);
    assert!(loaded_pixel(&markup), "Always still blocked:\n{markup}");
    assert!(
        !markup.contains(r#"class="images-hidden""#),
        "a line over images that were always going to load:\n{markup}"
    );
    assert!(
        !markup.contains("Always Load from"),
        "offered to trust a sender under Always:\n{markup}"
    );
}

#[tokio::test]
async fn a_trusted_sender_opens_with_images_once_the_checks_land() {
    // Opening draws at once, without waiting for the message's checks: until they are read the
    // sender is not trusted, so a frame asks and offers nothing more. Once they land off the
    // thread, DMARC passed, and the images load without a press.
    let (_config, dirs) = configured(|settings| {
        settings.reading.remote_images = mail_ui_model::settings::LoadRemoteImages::Trusted;
        settings.reading.trusted_image_senders = vec!["ada@example.test".to_owned()];
    });
    let (mut dom, mut seen, _dir) = open_configured(&dirs, &ada(), pixel_from_ada(true)).await;
    let first = dioxus_ssr::render(&dom);
    if !checks_read(&dom) {
        assert!(
            first.contains(mail_ui_model::copy::status::IMAGES_HIDDEN)
                && !iframe_srcdoc(&first).contains("remote.example/pixel.png"),
            "the pixel loaded before the checks were known:\n{first}"
        );
    }
    assert!(
        !first.contains("Always Load from"),
        "offered to trust a sender already trusted:\n{first}"
    );
    let landed = settle(&mut dom, &mut seen).await;
    assert!(
        loaded_pixel(&landed),
        "a trusted sender's images were blocked once the checks landed:\n{landed}"
    );
}

#[tokio::test]
async fn an_untrusted_sender_still_asks_and_is_offered_trust() {
    let (_config, dirs) = configured(|settings| {
        settings.reading.remote_images = mail_ui_model::settings::LoadRemoteImages::Trusted;
        settings.reading.trusted_image_senders = vec!["someone@else.example".to_owned()];
    });
    let (mut dom, mut seen, _dir) = open_configured(&dirs, &ada(), pixel_from_ada(true)).await;
    let first = dioxus_ssr::render(&dom);
    assert!(
        checks_read(&dom) || !first.contains("Always Load from"),
        "offered trust before the checks were known:\n{first}"
    );
    let markup = settle(&mut dom, &mut seen).await;
    assert!(
        markup.contains(mail_ui_model::copy::status::IMAGES_HIDDEN),
        "a stranger's images loaded:\n{markup}"
    );
    assert!(
        !iframe_srcdoc(&markup).contains("remote.example/pixel.png"),
        "the blocked URL reached the frame:\n{markup}"
    );
    assert!(
        markup.contains("Always Load from ada@example.test"),
        "a sender DMARC vouches for was not offered trust:\n{markup}"
    );
}

#[tokio::test]
async fn a_trusted_address_that_cannot_be_believed_still_asks() {
    // On the list, but the name claims a brand the address is not, or nothing says DMARC passed:
    // either way the address could be anyone's, so neither loads nor is offered trust.
    let (_config, dirs) = configured(|settings| {
        settings.reading.remote_images = mail_ui_model::settings::LoadRemoteImages::Trusted;
        settings.reading.trusted_image_senders = vec!["ada@example.test".to_owned()];
    });
    let spoofed = Address {
        name: Some("PayPal".to_owned()),
        email: "ada@example.test".parse().unwrap(),
    };
    for (from, raw, why) in [
        (spoofed, pixel_from_ada(true), "a spoofed display name"),
        (ada(), pixel_from_ada(false), "no DMARC pass"),
    ] {
        let (mut dom, mut seen, _dir) = open_configured(&dirs, &from, raw).await;
        let markup = settle(&mut dom, &mut seen).await;
        assert!(
            markup.contains(mail_ui_model::copy::status::IMAGES_HIDDEN),
            "{why}: images loaded on the list's word:\n{markup}"
        );
        assert!(
            !iframe_srcdoc(&markup).contains("remote.example/pixel.png"),
            "{why}: the blocked URL reached the frame:\n{markup}"
        );
        assert!(
            markup.contains(mail_ui_model::copy::controls::LOAD_IMAGES),
            "{why}: the press for this thread is gone:\n{markup}"
        );
        assert!(
            !markup.contains("Always Load from"),
            "{why}: offered to trust a sender who could be anyone:\n{markup}"
        );
    }
}

#[tokio::test]
async fn always_load_from_trusts_the_sender_and_shows_the_images() {
    // Under the default, Ask: the press trusts Ada and moves the setting to Trusted, so it means
    // something for her next message too.
    let (_config, dirs) = configured(|_| {});
    let (mut dom, mut seen, _dir) = open_configured(&dirs, &ada(), pixel_from_ada(true)).await;
    let before = settle(&mut dom, &mut seen).await;
    assert!(
        before.contains(mail_ui_model::copy::status::IMAGES_HIDDEN),
        "{before}"
    );
    click(
        &mut dom,
        seen.one("aria-label", "Always Load from ada@example.test"),
    );
    settle_quiet(&mut dom).await;
    let settings = stored(&dirs);
    assert_eq!(
        settings.reading.trusted_image_senders,
        ["ada@example.test"],
        "the sender was not written to settings.toml"
    );
    assert_eq!(
        settings.reading.remote_images,
        mail_ui_model::settings::LoadRemoteImages::Trusted
    );
    let after = dioxus_ssr::render(&dom);
    assert!(
        loaded_pixel(&after),
        "the images did not load on the press:\n{after}"
    );

    // And the next message from her opens with them, without a press, once its checks land.
    let (mut dom, mut seen, _dir) = open_configured(&dirs, &ada(), pixel_from_ada(true)).await;
    let next = settle(&mut dom, &mut seen).await;
    assert!(loaded_pixel(&next), "her next message still asked:\n{next}");
}

/// How many times `needle` occurs in `markup`.
fn count(markup: &str, needle: &str) -> usize {
    markup.matches(needle).count()
}

#[tokio::test]
async fn a_message_has_one_header_its_avatar_name_date_and_whom_it_went_to() {
    let (store, _dir) = realistic().await;
    let thread = thread_like(&store, "rust-lang").await;
    let messages = crate::ui::fixtures::client(&store)
        .stored()
        .thread(thread)
        .await
        .expect("the thread is read")
        .messages
        .len();
    let markup = reader_markup(store, thread).await;
    assert_eq!(messages, 1, "the fixture's thread is one message");
    // One header, Mail's: the avatar, the name, the date at the line's end (the To line is
    // `header`'s own test: this fixture's mail names no recipient).
    assert_eq!(count(&markup, "class=\"msg-head"), 1, "{markup}");
    assert_eq!(count(&markup, "data-detail=\"full\""), 1, "{markup}");
    assert_eq!(count(&markup, "class=\"ds-avatar\""), 1, "{markup}");
    assert_eq!(count(&markup, "class=\"msg-when\""), 1, "{markup}");
    // The sender is named once: no second line above the body repeating them.
    assert_eq!(count(&markup, ">GitHub<"), 1, "{markup}");
    assert!(!markup.contains("class=\"reader-head\"><div class=\"reader-meta"));
}

#[tokio::test]
async fn a_message_too_large_to_read_whole_says_so_under_its_body() {
    // Nested past what the parser reads: what is shown stops short of the end, and the person is
    // told, where silence would let a missing attachment pass for one never sent.
    let mut deep =
        b"From: ada@example.test\r\nSubject: nested figures\r\nMIME-Version: 1.0\r\n".to_vec();
    for level in 0..200 {
        deep.extend_from_slice(
            format!("Content-Type: multipart/mixed; boundary=\"b{level}\"\r\n\r\n--b{level}\r\n")
                .as_bytes(),
        );
    }
    deep.extend_from_slice(b"Content-Type: text/plain\r\n\r\nthe bottom\r\n");
    let (store, _dir) = crate::ui::fixtures::holding(&deep, "nested").await;
    let thread = thread_like(&store, "nested").await;
    assert!(
        reader_markup(store, thread)
            .await
            .contains(mail_ui_model::copy::status::CUT_SHORT),
        "a message read only in part did not say so"
    );

    let (store, _dir) = crate::ui::fixtures::holding(
        b"From: ada@example.test\r\nSubject: whole figures\r\n\r\nall of it\r\n",
        "whole",
    )
    .await;
    let thread = thread_like(&store, "whole").await;
    assert!(
        !reader_markup(store, thread)
            .await
            .contains(mail_ui_model::copy::status::CUT_SHORT),
        "a whole message said it was cut short"
    );
}
