//! Starting the window on a conversation, as a notification's click would.

use super::open_thread;
use crate::ui::app::App;
use crate::ui::fixtures::{dispatching, empty, realistic, rebuild_into, settle_quiet, thread_like};
use dioxus::core::VirtualDom;
use mail_core::client::testing::Store;
use mail_domain::ThreadId;
use mail_ui_kit::view::Shell;
use mail_ui_model::ask::{Archive, Draft, Mailto, Open, Thread};
use std::sync::Arc;

/// The window, started on `open`, painted until `marker` is on the page (or eight settles have
/// passed): what an ask does once shown is done after the first draw.
async fn started_on(store: &Arc<Store>, open: Open, marker: &str) -> String {
    dispatching();
    let mut dom = VirtualDom::new(App)
        .with_root_context(crate::ui::fixtures::client(store))
        .with_root_context(open);
    let _seen = rebuild_into(&mut dom);
    let mut page = String::new();
    for _ in 0..8 {
        settle_quiet(&mut dom).await;
        page = dioxus_ssr::render(&dom);
        if page.contains(marker) {
            break;
        }
    }
    page
}

#[test]
fn open_thread_selects_the_inbox_and_opens_the_conversation() {
    let thread = ThreadId::generate();
    let mut shell = Shell::default();
    shell.select(3);
    shell.read_on(|reading| reading.show_remote_images = true);
    open_thread(&mut shell, thread);
    assert_eq!(shell.selected, 0, "not the inbox");
    assert_eq!(
        shell.places[shell.selected].id,
        mail_ui_kit::view::PlaceId::INBOX
    );
    assert_eq!(shell.opened(), Some(thread));
    assert!(!shell.shows_images(), "consent carried over");
}

#[tokio::test]
async fn a_window_started_on_a_thread_opens_it_in_the_reader() {
    let (store, _dir) = realistic().await;
    let thread = thread_like(&store, "supervision meeting").await;
    let paint = async |start: Option<Open>| {
        let mut dom = VirtualDom::new(App).with_root_context(crate::ui::fixtures::client(&store));
        if let Some(start) = start {
            dom = dom.with_root_context(start);
        }
        crate::ui::fixtures::rebuild_into(&mut dom);
        settle_quiet(&mut dom).await;
        dioxus_ssr::render(&dom)
    };
    let heading =
        "data-style=\"title\">Re: Re: Re: Fwd: supervision meeting — moved to Thursday</span></h2>";

    let plain = paint(None).await;
    assert!(
        !plain.contains(heading),
        "a reader opened unasked:\n{plain}"
    );
    let inbox = paint(Some(Open::raise())).await;
    assert!(!inbox.contains(heading), "{inbox}");

    let opened = paint(Some(Open::new(Thread(thread), None))).await;
    assert!(
        opened.contains(heading),
        "the reader is not on it:\n{opened}"
    );
}

/// A window started from a click (`mailo open`, nothing running to hand it to) opens on the Space
/// that holds the conversation's account, not the one it was left in.
#[tokio::test]
async fn a_window_started_on_a_thread_opens_in_the_space_that_holds_its_account() {
    let (store, _dir) = realistic().await;
    let thread = thread_like(&store, "supervision meeting").await;
    let Ok(account) = crate::ui::fixtures::client(&store)
        .stored()
        .thread(thread)
        .await
        .map(|thread| thread.summary.account)
    else {
        panic!("the fixture's conversation");
    };
    let spaces = mail_ui_kit::space::built(
        vec![
            (
                "Elsewhere".to_owned(),
                ui_components::prelude::SpaceLook::default(),
                mail_ui_kit::space::Mail::of(Vec::new()),
            ),
            (
                "Supervision".to_owned(),
                ui_components::prelude::SpaceLook::default(),
                mail_ui_kit::space::Mail::of(vec![account]),
            ),
        ],
        0,
    );
    let paint = async |start: Open| {
        let mut dom = VirtualDom::new(App)
            .with_root_context(crate::ui::fixtures::client(&store))
            .with_root_context(spaces.clone())
            .with_root_context(start);
        crate::ui::fixtures::rebuild_into(&mut dom);
        settle_quiet(&mut dom).await;
        dioxus_ssr::render(&dom)
    };
    let head = |html: &str| {
        html.split("class=\"ds-space-head")
            .nth(1)
            .map(|rest| rest.chars().take(400).collect::<String>())
            .unwrap_or_default()
    };

    let plain = paint(Open::raise()).await;
    assert!(head(&plain).contains("Elsewhere"), "{}", head(&plain));
    let opened = paint(Open::new(Thread(thread), None)).await;
    assert!(
        head(&opened).contains("Supervision"),
        "not in the Space that holds it: {}",
        head(&opened)
    );
    assert!(
        opened.contains("supervision meeting — moved to Thursday</span></h2>"),
        "the reader is not on it"
    );
}

/// A `mailto:` link saves the draft it asks for, from the first sending account, and sends
/// nothing.
#[tokio::test]
async fn a_mailto_link_saves_the_draft_it_asks_for() {
    let (store, _dir) = realistic().await;
    let client = crate::ui::fixtures::client(&store);
    let accounts = client.compose().sending_accounts().await;
    let Some(account) = accounts.first().map(|(_, id)| id.clone()) else {
        panic!("the fixture has no sending account");
    };
    let drafts = async || {
        client
            .stored()
            .drafts(account.clone())
            .await
            // A failed read counts no drafts, and the assertion on the count then fails.
            .map(|d| d.len())
            .unwrap_or_default()
    };
    let drafts_before = drafts().await;

    let Some(link) = Mailto::parse(
        "mailto:someone@example.org?cc=other@example.org&subject=Lunch%20on%20Friday&body=Free%3F",
    ) else {
        panic!("not read as a mailto link");
    };
    let now = jiff::Timestamp::from_second(1_790_000_000).unwrap_or_default();
    let id = match link
        .draft(&client, None, now, &mail_logic::compose::Writing::PLAIN)
        .await
    {
        Ok(id) => id,
        Err(why) => panic!("no draft: {why}"),
    };

    let draft = match client.stored().draft(id).await {
        Ok(draft) => draft,
        Err(why) => panic!("the draft was not saved: {why}"),
    };
    assert_eq!(draft.account, account);
    let emails = |list: &[mail_domain::Address]| -> Vec<String> {
        list.iter().map(|a| a.email.to_string()).collect()
    };
    assert_eq!(emails(&draft.to), ["someone@example.org"]);
    assert_eq!(emails(&draft.cc), ["other@example.org"]);
    assert!(draft.bcc.is_empty());
    assert_eq!(draft.subject, "Lunch on Friday");
    assert!(draft.text.starts_with("Free?"), "{:?}", draft.text);
    assert_eq!(drafts().await, drafts_before + 1);
}

/// A window started from a `mailto:` link saves its draft and opens the composer on it.
#[tokio::test]
async fn a_window_started_from_a_mailto_link_opens_the_composer_on_its_draft() {
    let (store, _dir) = realistic().await;
    // The composer's subject field holding the link's subject, and its recipient chip.
    let subject = r#"aria-label="Subject" aria-placeholder="Subject" value="Lunch on Friday""#;
    let chip = r#"aria-label="Remove someone""#;
    let inbox = started_on(&store, Open::raise(), subject).await;
    assert!(
        !inbox.contains(subject) && !inbox.contains(chip),
        "a composer opened unasked:\n{inbox}"
    );
    let Some(link) = Mailto::parse(
        "mailto:someone@example.org?cc=other@example.org&subject=Lunch%20on%20Friday&body=Free%3F",
    ) else {
        panic!("not read as a mailto link");
    };
    let composing = started_on(&store, Open::new(link, None), subject).await;
    assert!(
        composing.contains(subject) && composing.contains(chip),
        "the composer is not on the link's draft:\n{composing}"
    );
}

/// A `mailto:` link with no account to send from gets Compose's alert, not an error.
#[tokio::test]
async fn a_mailto_link_with_no_account_offers_to_add_one() {
    let (store, _dir) = empty().await;
    let Some(link) = Mailto::parse("mailto:someone@example.org") else {
        panic!("not read as a mailto link");
    };
    let alert = "No Account to Send From";
    let page = started_on(&store, Open::new(link, None), alert).await;
    assert!(page.contains(alert), "{page}");
}

/// A window started on an archive files the conversation, says so with an Undo, and the Undo puts
/// it back: the same path as the window's Archive key.
#[tokio::test]
async fn a_window_started_on_an_archive_archives_it_and_offers_undo() {
    use crate::ui::fixtures::{
        INSIDE_THE_SHELL, PRIMARY, chord, dispatching, rebuild_into, settle_quiet, work,
    };
    use mail_domain::MailboxRole;
    dispatching();
    let built = work().await;
    let client = crate::ui::fixtures::client(&built.store);
    let in_inbox = async || {
        client
            .stored()
            .thread(built.dana)
            .await
            .unwrap()
            .summary
            .mailboxes
            .contains(MailboxRole::Inbox)
    };
    assert!(in_inbox().await);
    let mut dom = VirtualDom::new(App)
        .with_root_context(client.clone())
        .with_root_context(built.dirs.clone())
        .with_root_context(Open::new(Archive(built.dana), None));
    let _seen = rebuild_into(&mut dom);
    let mut page = String::new();
    for _ in 0..8 {
        settle_quiet(&mut dom).await;
        page = dioxus_ssr::render(&dom);
        if !in_inbox().await && page.contains("class=\"ds-toast-action") {
            break;
        }
    }
    assert!(!in_inbox().await, "the banner's Archive archived nothing");
    assert!(
        page.contains("class=\"ds-toast-action\""),
        "no toast with an Undo:\n{page}"
    );
    chord(
        &mut dom,
        "z",
        PRIMARY,
        dioxus::core::ElementId::from_raw(INSIDE_THE_SHELL as usize),
    );
    for _ in 0..8 {
        settle_quiet(&mut dom).await;
        if in_inbox().await {
            break;
        }
    }
    assert!(in_inbox().await, "Undo did not put it back");
}

/// A link's `bcc` is a recipient nobody else will see, chosen by whoever wrote the link: the
/// composer opens with that row shown and the address in it, never folded away.
#[tokio::test]
async fn a_mailto_links_hidden_recipient_is_shown_in_the_composer() {
    let (store, _dir) = realistic().await;
    let Some(link) = Mailto::parse("mailto:someone@example.org?bcc=hidden@example.org") else {
        panic!("not read as a mailto link");
    };
    let chip = r#"aria-label="Remove hidden""#;
    let composing = started_on(&store, Open::new(link, None), chip).await;
    assert!(
        composing.contains(r#"data-row="bcc""#) && composing.contains(chip),
        "the link's Bcc is not shown:\n{composing}"
    );
}

/// A draft kept by another process (an assistant's) opens in the composer as it was kept; one that
/// is gone is said.
#[tokio::test]
async fn a_window_started_on_a_draft_opens_it_in_the_composer() {
    let (store, _dir) = realistic().await;
    let link = Mailto::parse("mailto:someone@example.org?subject=Lunch").expect("a link");
    let kept = link
        .draft(
            &crate::ui::fixtures::client(&store),
            None,
            jiff::Timestamp::now(),
            &mail_core::client::compose::Writing::PLAIN,
        )
        .await
        .expect("a draft");
    let chip = r#"aria-label="Remove someone""#;
    let composing = started_on(&store, Open::new(Draft(kept), None), chip).await;
    assert!(composing.contains(chip), "not in a composer:\n{composing}");

    let gone = Draft(mail_domain::DraftId::generate());
    let said = mail_ui_model::copy::errors::draft_not_opened("");
    let said = said.split('.').next().expect("a sentence");
    let page = started_on(&store, Open::new(gone, None), said).await;
    assert!(page.contains(said), "nothing said:\n{page}");
}
