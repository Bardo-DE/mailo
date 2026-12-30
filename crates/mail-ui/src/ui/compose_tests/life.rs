//! The page against a real store: the guards, autosave, Esc, and Send then Undo.

use ui_components::prelude::*;

use super::*;
use crate::compose::composer::desk::reopen;
use crate::compose::composer::page::{Guard, Lacking, Phase};
use crate::ui::fixtures::WAIT_BOUND;
use crate::ui::fixtures::{acct_account, click, press, seeded};
use mail_logic::editor::{to_flowed, to_html};
use mail_ui_kit::lines::List;

/// An autosave already under way when the draft is discarded (from Drafts, a template, an
/// action) does not write it back.
#[tokio::test]
async fn an_autosave_taken_before_a_discard_does_not_bring_the_draft_back() {
    use crate::compose::composer::life;
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let client = crate::ui::fixtures::client(&store);
    let page = life::load(
        &client,
        draft.id,
        &mail_ui_model::settings::ComposeSettings::default(),
    )
    .await
    .expect("the draft's page");
    let taken = life::stamp(&client);
    life::discard(&client, draft.id)
        .await
        .unwrap_or_else(|why| panic!("discard: {why}"));
    let saved = life::save_stamped(&client, &page, taken, jiff::Timestamp::now()).await;
    assert!(matches!(saved, Ok(None)), "{saved:?}");
    assert!(
        client.stored().draft(draft.id).await.is_err(),
        "the draft came back"
    );
}

/// What a window has written of its drafts is its client's: a second client counts its own pages
/// and is not refused by the first's discards.
#[tokio::test]
async fn two_clients_keep_their_own_record_of_the_drafts_they_wrote() {
    use crate::compose::composer::life;
    let (store, _dir) = seeded().await;
    let (one, other) = (
        crate::ui::fixtures::client(&store),
        crate::ui::fixtures::another_client(&store),
    );
    assert_eq!(life::stamp(&one), 1);
    assert_eq!(life::stamp(&one), 2);
    assert_eq!(life::stamp(&other), 1, "its own count");
}

/// An autosave on an account whose server names a Drafts folder queues the draft's copy for it, one
/// made a moment later goes with that, and closing the page has it go at once.
#[tokio::test]
async fn an_autosave_queues_the_draft_s_copy_for_the_server_s_drafts_folder() {
    use crate::compose::composer::life;
    let (store, _dir) = seeded().await;
    let plan = AccountPlan {
        address: "me@example.test".to_owned(),
        incoming: Incoming::Imap(Endpoint {
            host: "imap.example.test".to_owned(),
            port: 993,
            tls: Tls::Implicit,
        }),
        outgoing: Outgoing::Smtp(Endpoint {
            host: "smtp.example.test".to_owned(),
            port: 465,
            tls: Tls::Implicit,
        }),
        auth: AuthPlan::Password {
            username: Username::SameAsAddress,
            sasl: vec![SaslMech::Plain],
        },
        identities: Vec::new(),
    };
    let caps = AccountCaps {
        archive: mail_domain::ArchiveMeans::LocalOnly,
        folders: FolderRoles(vec![("Drafts".to_owned(), MailboxRole::Drafts)]),
        ..crate::ui::fixtures::gmail_caps()
    };
    mail_core::client::testing::seed::add_planned(&store, &acct_account(), &plan, Some(&caps))
        .await;
    let client = crate::ui::fixtures::client(&store);
    // The server's Drafts folder is a folder row with the role, which the account's caps read.
    mail_core::client::testing::seed::folders(&store, &acct_account(), &["Drafts"]).await;
    client
        .stored()
        .set_folder_role(acct_account(), MailboxRole::Drafts, Some("Drafts"))
        .await
        .unwrap_or_else(|why| panic!("the Drafts folder: {why}"));
    let draft = fresh_draft(&store).await;
    let mut page = life::load(
        &client,
        draft.id,
        &mail_ui_model::settings::ComposeSettings::default(),
    )
    .await
    .expect("the draft's page");
    page.subject = "half a thought".to_owned();
    let now = jiff::Timestamp::now();
    life::save(&client, &mut page, now).await.unwrap();

    let due = async |at: jiff::Timestamp| {
        mail_core::client::testing::seed::outbox_due(&store, &acct_account(), at)
            .await
            .into_iter()
            .filter(
                |entry| matches!(entry.op, ProtoOp::KeepDraft { draft: d, .. } if d == draft.id),
            )
            .count()
    };
    let later = |seconds| now + jiff::SignedDuration::from_secs(seconds);
    page.subject = "half a thought more".to_owned();
    life::save(&client, &mut page, later(5)).await.unwrap();
    assert_eq!(due(later(10)).await, 0, "an upload for each autosave");
    assert_eq!(due(later(40)).await, 1);
    page.subject = "a whole thought".to_owned();
    page.saved = crate::compose::composer::page::Saved::Dirty;
    let stamp = life::stamp(&client);
    life::set_aside(&client, &page, stamp, later(11))
        .await
        .unwrap();
    assert_eq!(due(later(11)).await, 1, "the page is put away");
}

/// The page's mark says nothing as it opens, a dot while what was typed is not saved, and a
/// check once autosave has written it.
#[tokio::test]
async fn the_page_marks_whether_what_is_on_it_is_saved() {
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let client = crate::ui::fixtures::client(&store);
    let (mut window, mut seen) = Window::open(client, draft, None).await;
    let mut page = window.page();
    let opened = window.render();
    assert!(opened.contains(r#"data-kept="none""#), "{opened}");

    window
        .dom
        .in_runtime(|| type_text(&mut page.write(), "hello"));
    let changed = window.render();
    assert!(changed.contains(r#"data-kept="changed""#), "{changed}");
    assert!(
        changed.contains(mail_ui_model::copy::aria::NOT_YET_SAVED),
        "{changed}"
    );

    let saved = window
        .drawn_until(&mut seen, |markup| markup.contains(r#"data-kept="saved""#))
        .await;
    assert!(
        saved.contains(mail_ui_model::copy::aria::SAVED_HERE),
        "{saved}"
    );
}

#[tokio::test]
async fn send_with_nobody_to_send_to_queues_nothing_and_marks_the_to_field_invalid() {
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let before = queued(&store).await;
    let client = crate::ui::fixtures::client(&store);
    let (mut window, seen) = Window::open(client.clone(), draft.clone(), None).await;
    let mut page = window.page();
    window
        .dom
        .in_runtime(|| type_text(&mut page.write(), "hello"));
    let untouched = window.render();
    assert!(
        !untouched.contains(r#"data-validity="invalid""#),
        "the To field was refused before Send was pressed:\n{untouched}"
    );

    let send = seen.one("aria-label", mail_ui_model::copy::controls::SEND);
    click(&mut window.dom, send);
    let markup = window.settled().await;
    assert_eq!(
        queued(&store).await,
        before,
        "a send with no recipient reached the outbox"
    );
    assert_eq!(
        client
            .stored()
            .draft(draft.id)
            .await
            .unwrap_or_else(|why| panic!("the draft: {why}"))
            .state,
        SendState::Editing,
        "the draft moved"
    );
    assert!(
        markup.contains(r#"data-validity="invalid""#)
            && markup.contains("Add at least one person to send to."),
        "the To field was not marked and did not say why:\n{markup}"
    );

    // A second press is a new refusal: the guard counts it, so the UI kit's field treats it as one.
    click(&mut window.dom, send);
    let markup = window.settled().await;
    assert_eq!(
        window.dom.in_runtime(|| page.peek().guard),
        Guard::NoRecipient(2),
        "{markup}"
    );
    assert_eq!(queued(&store).await, before);
}

/// One good address does not carry a mistyped one along unsaid: nothing is sent, and what was
/// typed stays to be put right.
#[tokio::test]
async fn send_with_a_mistyped_recipient_beside_a_good_one_queues_nothing() {
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let before = queued(&store).await;
    let client = crate::ui::fixtures::client(&store);
    let (mut window, seen) = Window::open(client, draft, None).await;
    let mut page = window.page();
    window.dom.in_runtime(|| {
        let mut page = page.write();
        type_text(&mut page, "hello");
        page.to.push(dana());
        page.typed_cc = "bea".to_owned();
    });
    window.settled().await;
    let send = seen.one("aria-label", mail_ui_model::copy::controls::SEND);
    click(&mut window.dom, send);
    let markup = window.settled().await;
    assert_eq!(queued(&store).await, before, "it was sent without bea");
    window.dom.in_runtime(|| {
        assert_eq!(page.peek().typed_cc, "bea", "the entry was dropped");
        assert!(page.peek().misread(List::Cc).is_some(), "{markup}");
    });
}

/// `(name, body, files attached, subject, what the send is warned of)`.
#[test]
fn a_send_is_warned_of_what_it_lacks() {
    let cases = [
        ("nothing", "Hello.", 0, "Plans", None),
        ("a file", "See attached.", 0, "Plans", Some(Lacking::File)),
        ("the file is there", "See attached.", 1, "Plans", None),
        ("an empty subject", "Hello.", 0, "", Some(Lacking::Subject)),
        ("only space", "Hello.", 0, " \t ", Some(Lacking::Subject)),
        ("both", "See attached.", 0, "", Some(Lacking::Both)),
    ];
    for (name, body, files, subject, want) in cases {
        let doc = mail_logic::editor::Doc::from_text(body);
        assert_eq!(Lacking::of(&doc, files, subject), want, "{name}");
    }
}

#[tokio::test]
async fn an_attachment_mentioned_and_missing_shows_one_bar_until_send_anyway() {
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let before = queued(&store).await;
    let client = crate::ui::fixtures::client(&store);
    let (mut window, seen) = Window::open(client.clone(), draft.clone(), None).await;
    let mut page = window.page();
    window.dom.in_runtime(|| {
        let mut write = page.write();
        write.to = vec![dana()];
        write.subject = "Agenda".to_owned();
        type_text(&mut write, "I attached the agenda.");
    });
    let markup = window.render();
    assert!(
        !markup.contains("ds-inline-banner"),
        "the bar showed before Send"
    );

    let after_send = click(
        &mut window.dom,
        seen.one("aria-label", mail_ui_model::copy::controls::SEND),
    );
    let markup = window.settled().await;
    assert_eq!(
        markup.matches(r#"class="ds-inline-banner""#).count(),
        1,
        "one warning bar:\n{markup}"
    );
    assert!(
        markup.contains("Attach a File") && markup.contains("Send Anyway"),
        "{markup}"
    );
    assert_eq!(queued(&store).await, before, "the guard let it through");
    assert_eq!(
        window.dom.in_runtime(|| page.peek().guard),
        Guard::Warn(Lacking::File)
    );

    click(&mut window.dom, after_send.one("aria-label", "Send Anyway"));
    window.settled().await;
    assert_eq!(queued(&store).await, before + 1, "Send anyway did not send");
}

#[tokio::test]
async fn attach_puts_the_files_the_dialog_chose_on_the_draft() {
    use mail_ui_kit::pick::{Ask, Dialogs};
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let files = tempfile::tempdir().unwrap_or_else(|why| panic!("a temp dir: {why}"));
    let agenda = files.path().join("agenda.txt");
    std::fs::write(&agenda, "Friday, ten o'clock").unwrap_or_else(|why| panic!("{why}"));
    // Over the budget without writing it: a sparse file is only its length.
    let huge = files.path().join("huge.bin");
    std::fs::File::create(&huge)
        .and_then(|file| file.set_len(mail_logic::compose::ATTACHMENT_BUDGET + 1))
        .unwrap_or_else(|why| panic!("{why}"));
    let (dialogs, asked) = Dialogs::answering(vec![agenda, huge]);

    let client = crate::ui::fixtures::client(&store);
    let (mut window, seen) = Window::open(client.clone(), draft.clone(), None).await;
    window.dom.provide_root_context(dialogs);
    click(
        &mut window.dom,
        seen.one("aria-label", mail_ui_model::copy::controls::ATTACH),
    );
    let page = window.page();
    crate::ui::fixtures::settle_until(
        &mut window.dom,
        &mut crate::ui::fixtures::Seen::default(),
        std::time::Duration::from_millis(150),
        std::time::Duration::from_secs(30),
        |dom| dom.in_runtime(|| !page.peek().attached.is_empty() && page.peek().notice.is_some()),
    )
    .await;

    assert_eq!(
        *asked
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
        [(Ask::Attachments, None)]
    );
    let (attached, notice) = window
        .dom
        .in_runtime(|| (page.peek().attached.clone(), page.peek().notice.clone()));
    let names: Vec<&str> = attached.iter().map(|file| file.name.as_str()).collect();
    assert_eq!(names, ["agenda.txt"], "{attached:?}");
    assert_eq!(
        notice,
        Some(crate::compose::composer::page::Notice::Failed(
            "huge.bin is too large to send.".to_owned()
        ))
    );
    let stored = client
        .stored()
        .draft(draft.id)
        .await
        .unwrap_or_else(|why| panic!("the draft: {why}"));
    assert_eq!(stored.attachments.len(), 1);
}

#[tokio::test]
async fn autosave_writes_the_documents_two_bodies_once_typing_stops() {
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let client = crate::ui::fixtures::client(&store);
    let (mut window, _seen) = Window::open(client.clone(), draft.clone(), None).await;
    let mut page = window.page();
    window.dom.in_runtime(|| {
        let mut write = page.write();
        type_text(&mut write, "Notes for Friday");
        write.session.caret = mail_logic::editor::Caret::at(0, 0);
        type_text(&mut write, "# ");
    });
    window.render();
    let doc = window.dom.in_runtime(|| page.peek().session.doc.clone());
    assert_ne!(
        client.stored().draft(draft.id).await.map(|d| d.text).ok(),
        Some(to_flowed(&doc)),
        "saved already"
    );

    let mut stored = None;
    for _ in 0..40 {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "a timeout is how long the window is given to settle, not a failure"
        )]
        let _ = tokio::time::timeout(
            std::time::Duration::from_millis(100),
            window.dom.wait_for_work(),
        )
        .await;
        window.dom.render_immediate(&mut NoOpMutations);
        let now = client
            .stored()
            .draft(draft.id)
            .await
            .unwrap_or_else(|why| panic!("{why}"));
        if now.text == to_flowed(&doc) {
            stored = Some(now);
            break;
        }
    }
    let stored = stored.unwrap_or_else(|| panic!("autosave never wrote the draft"));
    assert_eq!(stored.html.as_deref(), Some(to_html(&doc).as_str()));
    assert!(
        stored
            .html
            .as_deref()
            .is_some_and(|html| html.starts_with("<h1>")),
        "{:?}",
        stored.html
    );
    // Autosave is silent: the page says nothing about it (the bar holds Focus alone).
    let markup = window.render();
    assert!(!markup.contains("saved just now"), "{markup}");
}

/// A composer closed with nothing put in it leaves nothing behind: the draft is thrown away and
/// Today lists nothing to come back to.
#[tokio::test]
async fn esc_on_a_draft_with_nothing_in_it_throws_it_away() {
    let (store, _dir) = seeded().await;
    let root = tempfile::tempdir().unwrap_or_else(|why| panic!("{why}"));
    let dirs = WindowDirs {
        config: root.path().join("config"),
        state: root.path().join("state"),
    };
    let draft = fresh_draft(&store).await;
    let client = crate::ui::fixtures::client(&store);
    let (mut window, seen) = Window::open(client.clone(), draft.clone(), Some(dirs.clone())).await;
    let root_id = seen.one("class", "cpage");
    press(
        &mut window.dom,
        "Escape",
        u32::try_from(root_id.raw()).unwrap_or(0),
    );
    window.settled().await;
    let shell = window.shell;
    assert!(
        window.dom.in_runtime(|| shell.peek().composing.is_none()),
        "Esc left the page open"
    );
    assert!(
        client.stored().draft(draft.id).await.is_err(),
        "the empty draft was kept"
    );
    assert!(
        mail_ui_kit::today::load(&dirs.state)
            .parked_in(mail_ui_kit::space::SpaceId(0))
            .is_empty(),
        "Today lists the empty draft"
    );
}

#[tokio::test]
async fn esc_parks_the_draft_in_today_and_the_entry_brings_it_back_exactly() {
    let (store, _dir) = seeded().await;
    let root = tempfile::tempdir().unwrap_or_else(|why| panic!("{why}"));
    let dirs = WindowDirs {
        config: root.path().join("config"),
        state: root.path().join("state"),
    };
    let draft = fresh_draft(&store).await;
    let client = crate::ui::fixtures::client(&store);
    let (mut window, seen) = Window::open(client.clone(), draft.clone(), Some(dirs.clone())).await;
    let mut page = window.page();
    window.dom.in_runtime(|| {
        let mut write = page.write();
        write.subject = "Offsite".to_owned();
        type_text(&mut write, "Underlined ");
        write.selection = Some(mail_logic::editor::Range {
            start: Pos::new(0, 0),
            end: Pos::new(0, 10),
        });
    });
    window.dom.in_runtime(|| {
        crate::compose::composer::body::format(page, "formatUnderline");
    });
    let before = window.dom.in_runtime(|| to_html(&page.peek().session.doc));
    assert!(before.contains("<u>"), "{before}");
    assert!(mail_ui_kit::today::load(&dirs.state).parked.is_empty());

    let root_id = seen.one("class", "cpage");
    press(
        &mut window.dom,
        "Escape",
        u32::try_from(root_id.raw()).unwrap_or(0),
    );
    window.settled().await;
    let (shell, desk) = (window.shell, window.desk);
    assert!(
        window.dom.in_runtime(|| shell.peek().composing.is_none()),
        "Esc left the page open"
    );
    let today = mail_ui_kit::today::load(&dirs.state);
    let parked: Vec<(DraftId, String)> = today
        .parked_in(mail_ui_kit::space::SpaceId(0))
        .iter()
        .map(|p| (p.item, p.title.clone()))
        .collect();
    assert_eq!(
        parked,
        [(draft.id, "Offsite".to_owned())],
        "the Today file has no draft entry"
    );

    window.dom.in_scope(dioxus::core::ScopeId::APP, || {
        spawn(reopen(desk, shell, draft.id));
    });
    window.settled().await;
    let page = window.page();
    let after = window.dom.in_runtime(|| to_html(&page.peek().session.doc));
    assert_eq!(
        after, before,
        "the reopened draft is not the one that was parked"
    );
    assert!(
        mail_ui_kit::today::load(&dirs.state)
            .parked_in(mail_ui_kit::space::SpaceId(0))
            .is_empty(),
        "reopening left the entry in Today"
    );
}

/// A draft the store will not take is said so once on its page and asked about before the window
/// closes; Esc says it too, and the words are still there when it is opened again.
#[tokio::test]
async fn a_draft_that_cannot_be_saved_says_so_and_keeps_its_words() {
    use crate::compose::composer::page::Notice;
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let client = crate::ui::fixtures::client(&store);
    let (mut window, _seen) = Window::open(client, draft.clone(), None).await;
    let (shell, desk) = (window.shell, window.desk);
    mail_core::client::testing::seed::refuse_draft_writes(&store).await;
    let mut page = window.page();
    window
        .dom
        .in_runtime(|| type_text(&mut page.write(), "words to keep"));
    let said = |window: &Window| {
        let page = window.page();
        window.dom.in_runtime(|| match &page.peek().notice {
            Some(Notice::Failed(why)) => why.contains("Couldn\u{2019}t save your draft"),
            Some(Notice::Told(_)) | None => false,
        })
    };
    run_until(&mut window, std::time::Duration::from_secs(5), |page| {
        page.contains("Couldn\u{2019}t save your draft")
    })
    .await;
    assert!(said(&window), "the refused save was not said");
    assert!(window.dom.in_runtime(|| desk.would_lose()));

    // Put away, it does not come back with every try.
    window.dom.in_runtime(|| page.write().notice = None);
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    window.settled().await;
    assert!(!said(&window), "a notice put away came back");

    window.dom.in_scope(dioxus::core::ScopeId::APP, || {
        crate::compose::composer::park_current(desk, shell);
    });
    window.settled().await;
    window.dom.in_scope(dioxus::core::ScopeId::APP, || {
        spawn(reopen(desk, shell, draft.id));
    });
    window.settled().await;
    let page = window.page();
    let words = window.dom.in_runtime(|| to_html(&page.peek().session.doc));
    assert!(words.contains("words to keep"), "{words}");
    assert!(window.dom.in_runtime(|| desk.would_lose()));

    // Once the store takes it, the page stops saying it is not saved.
    mail_core::client::testing::seed::take_draft_writes(&store).await;
    for _ in 0..40 {
        if !window.dom.in_runtime(|| desk.would_lose()) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        window.settled().await;
    }
    assert!(!window.dom.in_runtime(|| desk.would_lose()), "never saved");
    assert_eq!(window.dom.in_runtime(|| page.peek().notice.clone()), None);
}

/// Draw what lands until `done` holds of the markup, for at most `bound` of the UI kit's clock. The
/// markup `done` last saw, and when it first held (or when the bound ran out).
async fn run_until(
    window: &mut Window,
    bound: std::time::Duration,
    done: impl Fn(&str) -> bool,
) -> (String, tokio::time::Instant) {
    let until = tokio::time::Instant::now() + bound;
    loop {
        let markup = window.render();
        let now = tokio::time::Instant::now();
        if done(&markup) || now >= until {
            return (markup, now);
        }
        #[expect(
            clippy::let_underscore_must_use,
            reason = "a timeout is how long the window is given to settle, not a failure"
        )]
        let _ = tokio::time::timeout(until - now, window.dom.wait_for_work()).await;
    }
}

#[tokio::test]
async fn a_sent_page_folds_away_on_quires_clock() {
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let client = crate::ui::fixtures::client(&store);
    let (mut window, seen) = Window::open(client.clone(), draft.clone(), None).await;
    let mut page = window.page();
    window.dom.in_runtime(|| {
        let mut write = page.write();
        write.to = vec![dana()];
        write.subject = "Friday".to_owned();
        type_text(&mut write, "See you then.");
    });
    window.render();

    let sent = tokio::time::Instant::now();
    click(
        &mut window.dom,
        seen.one("aria-label", mail_ui_model::copy::controls::SEND),
    );
    // The page folds once the send is queued; waited for, so the fold is not run past.
    let (markup, _) = run_until(&mut window, WAIT_BOUND, |markup| {
        markup.contains(r#"class="cpage sending""#)
    })
    .await;
    assert!(
        markup.contains(r#"class="cpage sending""#),
        "the page did not fold:\n{markup}"
    );

    // Nothing the window says takes it away: the fold's timer does, once the fade has
    // settled. Waited for, not timed: the timer's thread can wake late.
    let fold = settle(Anim::Fade, MotionLevel::Standard);
    let (markup, gone) = run_until(&mut window, fold + WAIT_BOUND, |markup| {
        !markup.contains("cpage")
    })
    .await;
    let took = gone - sent;
    assert!(
        !markup.contains("cpage"),
        "the page was still drawn {took:?} after Send, past its fold of {fold:?}:\n{markup}"
    );
    assert!(
        took >= fold,
        "the page went after {took:?}, before its fold of {fold:?} had settled"
    );
    assert!(
        markup.contains("Sending in"),
        "the pill went with the page:\n{markup}"
    );
}

/// Send waits as long as `compose.undo_send` says, read from `settings.toml` when it is pressed.
#[tokio::test]
async fn send_waits_as_long_as_the_undo_send_setting_says() {
    let (store, dir) = seeded().await;
    let dirs = WindowDirs {
        config: dir.path().join("config"),
        state: dir.path().join("state"),
    };
    mail_ui_model::settings::change(
        &mail_ui_model::settings::SettingsFile::in_dir(&dirs.config),
        |settings| {
            settings.compose.undo_send = mail_ui_model::settings::UndoSend::Seconds30;
        },
    )
    .unwrap_or_else(|why| panic!("{why}"));
    let draft = fresh_draft(&store).await;
    let client = crate::ui::fixtures::client(&store);
    let (mut window, seen) = Window::open(client.clone(), draft.clone(), Some(dirs)).await;
    let mut page = window.page();
    window.dom.in_runtime(|| {
        let mut write = page.write();
        write.to = vec![dana()];
        write.subject = "Friday".to_owned();
        type_text(&mut write, "See you then.");
    });
    window.render();
    let pressed = jiff::Timestamp::now();
    click(
        &mut window.dom,
        seen.one("aria-label", mail_ui_model::copy::controls::SEND),
    );
    let markup = window.settled().await;
    assert!(
        // A loaded machine may be a while drawing the pill, which counts on.
        (20..=30).any(|left| markup.contains(&format!("Sending in {left} s"))),
        "the countdown is not the setting's:\n{markup}"
    );
    // Still held where the five seconds the composer once had are long gone, and free to leave
    // once the thirty are.
    assert_eq!(
        due_at(&store, pressed + jiff::SignedDuration::from_secs(25)).await,
        0
    );
    assert_eq!(
        due_at(
            &store,
            jiff::Timestamp::now() + jiff::SignedDuration::from_secs(31)
        )
        .await,
        1
    );
}

#[tokio::test]
async fn send_then_undo_withdraws_the_submission_and_restores_the_draft() {
    // The fold is looked at while it is under way, which on the wall clock may be over by then.
    let clock = base_machine::time::clock::VirtualClock::new();
    let _held = clock.install();
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let before_queue = queued(&store).await;
    let client = crate::ui::fixtures::client(&store);
    let (mut window, seen) = Window::open(client.clone(), draft.clone(), None).await;
    let mut page = window.page();
    window.dom.in_runtime(|| {
        let mut write = page.write();
        write.to = vec![dana()];
        write.subject = "Friday".to_owned();
        type_text(&mut write, "See you then.");
    });
    window.render();
    let before = window.dom.in_runtime(|| page.peek().clone());

    let painted = click(
        &mut window.dom,
        seen.one("aria-label", mail_ui_model::copy::controls::SEND),
    )
    .merge(crate::ui::fixtures::settle_quiet_seen(&mut window.dom).await);
    let markup = window.render();
    assert_eq!(
        queued(&store).await,
        before_queue + 1,
        "Send queued nothing"
    );
    assert_eq!(
        client
            .stored()
            .draft(draft.id)
            .await
            .unwrap_or_else(|why| panic!("the draft: {why}"))
            .state,
        SendState::Queued
    );
    assert!(
        markup.contains("Sending in "),
        "no countdown pill:\n{markup}"
    );
    assert!(
        markup.contains(r#"class="cpage sending""#),
        "the page did not fold:\n{markup}"
    );
    // Nothing leaves before the grace period is over.
    assert_eq!(due_at(&store, jiff::Timestamp::now()).await, 0);

    // the UI kit's pill names its button by its word alone, a static class and its text.
    click(
        &mut window.dom,
        painted.all("class", "ds-send-pill-undo")[0],
    );
    let markup = window.settled().await;
    assert_eq!(
        queued(&store).await,
        before_queue,
        "Undo left the submission in the outbox"
    );
    let restored = client
        .stored()
        .draft(draft.id)
        .await
        .unwrap_or_else(|why| panic!("{why}"));
    assert_eq!(restored.state, SendState::Editing);
    assert_eq!(restored.to.len(), 1);
    let page = window.page();
    let (html, to, phase) = window.dom.in_runtime(|| {
        let read = page.peek();
        (to_html(&read.session.doc), read.to.clone(), read.phase)
    });
    assert_eq!(html, to_html(&before.session.doc));
    assert_eq!(to, before.to);
    assert_eq!(phase, Phase::Writing);
    assert!(
        !markup.contains("Sending in"),
        "the pill stayed after Undo:\n{markup}"
    );
    assert!(
        markup.contains(r#"class="cpage""#),
        "the page is not back:\n{markup}"
    );
}

/// A draft with a picture in its body reopens with the picture drawn in place, and is written
/// back naming it by its part, which stays on the draft.
#[tokio::test]
async fn a_picture_in_the_body_reopens_drawn_and_is_saved_by_its_name() {
    use crate::compose::composer::life;
    use mail_logic::editor::{Node, Object};
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let png = b"\x89PNG\r\n\x1a\nnot really a picture";
    let (mut stored, cid) = mail_core::client::testing::in_write!(store, |write| {
        mail_core::client::testing::core::compose::attach_inline(
            &mut write,
            draft.id,
            "photo.png",
            png,
            jiff::Timestamp::now(),
        )
        .await
        .unwrap_or_else(|why| panic!("the picture: {why}"))
    });
    stored.html = Some(format!("<p>Look</p><img alt=\"\" src=\"cid:{cid}\">"));
    mail_core::client::testing::in_write!(store, |write| {
        mail_core::client::testing::core::compose::save(&mut write, &stored)
            .await
            .unwrap_or_else(|why| panic!("save: {why}"))
    });

    let page = life::load(
        &crate::ui::fixtures::client(&store),
        draft.id,
        &mail_ui_model::settings::ComposeSettings::default(),
    )
    .await
    .expect("the draft's page");
    let shown = page.session.doc.nodes.iter().any(|node| {
        matches!(node, Node::Object(Object::Image { src, .. }) if src.cid().as_ref() == Some(&cid))
    });
    assert!(shown, "{:?}", page.session.doc.nodes);
    assert!(
        page.images
            .get(&cid)
            .is_some_and(|uri| uri.starts_with("data:image/png;base64,")),
        "{:?}",
        page.images
    );
    assert!(page.attached.is_empty(), "the picture is listed as a file");
    let written = page.apply_to(&stored, jiff::Timestamp::now());
    assert!(
        written
            .html
            .as_deref()
            .is_some_and(|html| html.contains(&format!("src=\"cid:{cid}\""))),
        "{:?}",
        written.html
    );
    assert_eq!(written.attachments, stored.attachments);

    let (mut window, _seen) = Window::open(crate::ui::fixtures::client(&store), stored, None).await;
    let markup = window.render();
    assert!(
        markup.contains("<img src=\"data:image/png;base64,"),
        "the picture is not drawn:\n{markup}"
    );
}

/// A save of a page taken before its draft was queued is refused: the message does not leave and
/// stay editable, and what is shown is what is sent. Putting the page aside keeps nothing.
#[tokio::test]
async fn a_page_written_late_does_not_take_a_queued_draft_back() {
    use crate::compose::composer::life;
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let client = crate::ui::fixtures::client(&store);
    let mut page = life::load(
        &client,
        draft.id,
        &mail_ui_model::settings::ComposeSettings::default(),
    )
    .await
    .expect("the draft's page");
    page.subject = "Typed late".to_owned();
    super::later::held_as(&store, draft.id, SendState::Queued).await;

    let now = jiff::Timestamp::now();
    let saved = life::save_stamped(&client, &page, life::stamp(&client), now).await;
    assert!(saved.is_err(), "{saved:?}");
    let aside = life::set_aside(&client, &page, life::stamp(&client), now).await;
    assert_eq!(aside, Ok(life::Aside::Left));
    let stored = client
        .stored()
        .draft(draft.id)
        .await
        .unwrap_or_else(|why| panic!("the draft: {why}"));
    assert_eq!(
        (stored.state, stored.subject.as_str()),
        (SendState::Queued, "")
    );
}

/// Words flushed while an earlier save of the page is still under way are later than it, and are
/// written.
#[tokio::test]
async fn words_flushed_while_a_save_is_under_way_are_written() {
    use crate::compose::composer::life;
    use crate::compose::composer::page::Saved;
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let client = crate::ui::fixtures::client(&store);
    let mut older = life::load(
        &client,
        draft.id,
        &mail_ui_model::settings::ComposeSettings::default(),
    )
    .await
    .expect("the draft's page");
    older.subject = "Fri".to_owned();
    let mut newer = older.clone();
    newer.subject = "Friday lunch".to_owned();
    newer.saved = Saved::Dirty;

    {
        let mut saving = std::pin::pin!(life::save(&client, &mut older, jiff::Timestamp::now()));
        // Polled once: the save is under way.
        tokio::select! {
            biased;
            done = &mut saving => panic!("saved at once: {done:?}"),
            () = std::future::ready(()) => {}
        }
        life::flush(&client, &newer);
        saving.await.unwrap_or_else(|why| panic!("{why}"));
    }

    // The flush is a task of the client's: waited for.
    tokio::time::timeout(WAIT_BOUND, async {
        while client
            .stored()
            .draft(draft.id)
            .await
            .unwrap_or_else(|why| panic!("the draft: {why}"))
            .subject
            != "Friday lunch"
        {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the flushed words were lost");
}

/// Opening a draft and leaving it as it is writes nothing and queues nothing.
#[tokio::test]
async fn opening_and_closing_a_draft_writes_and_queues_nothing() {
    use crate::compose::composer::life;
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let client = crate::ui::fixtures::client(&store);
    let compose = mail_ui_model::settings::ComposeSettings::default();
    let now = jiff::Timestamp::now();
    let mut page = life::load(&client, draft.id, &compose)
        .await
        .expect("the draft's page");
    page.subject = "Half a thought".to_owned();
    life::save(&client, &mut page, now)
        .await
        .unwrap_or_else(|why| panic!("save: {why}"));
    let before = client
        .stored()
        .draft(draft.id)
        .await
        .unwrap_or_else(|why| panic!("the draft: {why}"));
    let ops = queued(&store).await;

    let opened = life::load(&client, draft.id, &compose)
        .await
        .expect("the draft's page again");
    let aside = life::set_aside(&client, &opened, life::stamp(&client), now).await;
    assert_eq!(aside, Ok(life::Aside::Kept(draft.id, before.fingerprint())));
    let after = client
        .stored()
        .draft(draft.id)
        .await
        .unwrap_or_else(|why| panic!("the draft: {why}"));
    assert_eq!(after, before);
    assert_eq!(queued(&store).await, ops);
}

/// A draft removed elsewhere while it is open: a page with nothing unsaved leaves nothing
/// behind, and unsaved words become a draft of their own.
#[tokio::test]
async fn a_draft_removed_under_an_open_page_keeps_only_unsaved_words() {
    use crate::compose::composer::life;
    use crate::compose::composer::page::Saved;
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let client = crate::ui::fixtures::client(&store);
    let mut page = life::load(
        &client,
        draft.id,
        &mail_ui_model::settings::ComposeSettings::default(),
    )
    .await
    .expect("the draft's page");
    life::discard(&crate::ui::fixtures::another_client(&store), draft.id)
        .await
        .unwrap_or_else(|why| panic!("discard: {why}"));

    let now = jiff::Timestamp::now();
    let aside = life::set_aside(&client, &page, life::stamp(&client), now).await;
    assert_eq!(aside, Ok(life::Aside::Left));
    assert!(client.stored().draft(draft.id).await.is_err());

    page.subject = "Typed meanwhile".to_owned();
    page.saved = Saved::Dirty;
    let kept = life::save(&client, &mut page, now)
        .await
        .unwrap_or_else(|why| panic!("save: {why}"));
    assert_ne!(kept.id, draft.id);
    assert_eq!(kept.subject, "Typed meanwhile");
    assert!(
        client.stored().draft(draft.id).await.is_err(),
        "the removed draft came back"
    );
}

/// A fetch puts a newer draft in place of one that is open with nothing unsaved: the page goes
/// over to it.
#[tokio::test]
async fn a_clean_open_page_follows_the_draft_that_took_its_draft_s_place() {
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let client = crate::ui::fixtures::client(&store);
    let (mut window, mut seen) = Window::open(client, draft.clone(), None).await;
    let newer = Draft {
        id: DraftId::generate(),
        subject: "Finished on the train".to_owned(),
        ..draft.clone()
    };

    mail_core::client::testing::draft_replaced(&store, draft.id, &newer).await;

    window
        .drawn_until(&mut seen, |markup| markup.contains("Finished on the train"))
        .await;
    let page = window.page();
    let _runtime = window.enter();
    assert_eq!(page.peek().draft, newer.id);
}

#[test]
fn the_page_s_mark_says_where_the_words_on_it_are() {
    use crate::compose::composer::page::{Saved, keeping};
    use mail_core::client::compose::Kept;
    use mail_ui_kit::kept::Keeping;
    let [these, others] = [BlobHash::of(b"these"), BlobHash::of(b"others")];
    for (saved, kept, says) in [
        (Saved::Opened(None), Some(Kept::Here), Keeping::Nothing),
        (Saved::Opened(Some(these)), Some(Kept::Here), Keeping::Saved),
        (
            Saved::Opened(Some(these)),
            Some(Kept::OnServer(these)),
            Keeping::OnServer,
        ),
        (Saved::Dirty, Some(Kept::OnServer(these)), Keeping::Changed),
        // Just written, and where it is not asked again yet.
        (
            Saved::Clean(these),
            Some(Kept::OnServer(others)),
            Keeping::Saved,
        ),
        (
            Saved::Clean(these),
            Some(Kept::OnServer(these)),
            Keeping::OnServer,
        ),
        // An account that keeps no drafts on a server.
        (Saved::Clean(these), None, Keeping::Saved),
    ] {
        assert_eq!(keeping(saved, kept), says, "{saved:?} {kept:?}");
    }
}

/// Letters in To that are not a person yet are not in the draft that is stored.
#[test]
fn a_page_with_a_recipient_half_typed_is_not_saved() {
    use crate::compose::composer::page::Saved;
    let mut page = page_of("");
    let opened = page.standing();
    page.typed_to = "bea@exa".to_owned();
    assert_eq!(page.standing(), Saved::Dirty);
    page.typed_to = " ".to_owned();
    assert_eq!(page.standing(), opened);
}

/// A new message with only the copy to its sender that Settings asks for has nothing to save.
#[tokio::test]
async fn a_page_says_saved_only_of_a_draft_with_something_in_it() {
    use crate::compose::composer::life;
    use crate::compose::composer::page::Saved;
    let (store, _dir) = seeded().await;
    let client = crate::ui::fixtures::client(&store);
    let compose = mail_ui_model::settings::ComposeSettings::default();
    let blank = fresh_draft(&store).await;
    let opened = async |draft: &Draft| {
        let write = client
            .compose()
            .rewrite(draft.id, None, {
                let draft = draft.clone();
                move |_| draft
            })
            .await;
        write.unwrap_or_else(|why| panic!("write: {why}"));
        life::load(&client, draft.id, &compose)
            .await
            .expect("the draft's page")
            .saved
    };
    let from = client
        .stored()
        .draft(blank.id)
        .await
        .unwrap_or_else(|why| panic!("the draft: {why}"));
    let mine = Address {
        name: None,
        email: "me@example.test".parse().unwrap(),
    };
    let copied = Draft {
        to: Vec::new(),
        subject: String::new(),
        text: String::new(),
        html: None,
        bcc: vec![mine],
        ..from
    };
    assert_eq!(opened(&copied).await, Saved::Opened(None));
    let begun = Draft {
        subject: "Lunch".to_owned(),
        ..copied
    };
    assert!(matches!(opened(&begun).await, Saved::Opened(Some(_))));
}
