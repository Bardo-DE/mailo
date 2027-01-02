//! Templates from the composer: saved from Send ▾, listed, started from `/` on an empty page, deleted.

use super::*;
use crate::compose::composer::page::{Brought, Float};
use crate::compose::composer::templates::{
    EMOJI_KEY, INSERT_KEY, SAVE_KEY, START_KEY, every, forget, page_slash_items, pick, put_in,
    save_named, start_from, template_rows,
};
use crate::ui::fixtures::{acct_account, chord, seeded};
use dioxus::html::input_data::keyboard_types::Modifiers;
use mail_ui_model::copy;

/// Open `/` at the caret, as typing it does.
fn slash(page: &mut Page) {
    type_text(page, "/");
    assert!(
        matches!(page.float, Float::Slash { .. }),
        "/ opened no menu: {:?}",
        page.float
    );
}

fn keys(items: &[mail_ui_kit::menu::MenuItem]) -> Vec<&str> {
    items.iter().map(|item| item.key.as_str()).collect()
}

#[test]
fn the_slash_menu_starts_from_a_template_until_something_is_written_then_inserts_one() {
    let mut empty = page_of("");
    slash(&mut empty);
    let offered = page_slash_items(&empty);
    assert!(keys(&offered).contains(&START_KEY), "{:?}", keys(&offered));
    assert!(
        !keys(&offered).contains(&INSERT_KEY),
        "{:?}",
        keys(&offered)
    );
    assert!(keys(&offered).contains(&EMOJI_KEY));
    // Saving is the foot's Send ▾ › Save as Template…: one home for it.
    assert!(!keys(&offered).contains(&SAVE_KEY));

    let mut written = page_of("");
    type_text(&mut written, "Dear Dana, ");
    slash(&mut written);
    let offered = page_slash_items(&written);
    assert!(!keys(&offered).contains(&START_KEY), "{:?}", keys(&offered));
    assert!(keys(&offered).contains(&INSERT_KEY), "{:?}", keys(&offered));

    // A signature is not something the person wrote; words under it are.
    let mut signed = page_of("");
    let signature = [
        Node::Object(mail_logic::editor::Object::Signature),
        Node::plain(mail_logic::editor::ParaKind::Paragraph, "Ada"),
    ];
    signed.session.doc.nodes.extend(signature.clone());
    signed.signed_as = signature.to_vec();
    slash(&mut signed);
    let offered = page_slash_items(&signed);
    assert!(keys(&offered).contains(&START_KEY), "{:?}", keys(&offered));
    signed.session.doc.nodes.push(Node::plain(
        mail_logic::editor::ParaKind::Paragraph,
        "PS: call me",
    ));
    let offered = page_slash_items(&signed);
    assert!(keys(&offered).contains(&INSERT_KEY), "{:?}", keys(&offered));

    // A template being edited offers no list of templates, so its sheet is not opened over itself.
    let mut edited = page_of("");
    edited.keeps = crate::compose::composer::page::Keeps::Template;
    slash(&mut edited);
    let offered = page_slash_items(&edited);
    assert!(!keys(&offered).contains(&START_KEY), "{:?}", keys(&offered));
    assert!(
        !keys(&offered).contains(&INSERT_KEY),
        "{:?}",
        keys(&offered)
    );

    // Typing narrows them like every other row.
    type_text(&mut written, "emoj");
    assert_eq!(keys(&page_slash_items(&written)), [EMOJI_KEY]);
}

#[test]
fn slash_emoji_opens_the_picker_and_the_slash_goes() {
    let mut page = page_of("");
    type_text(&mut page, "Hi ");
    slash(&mut page);
    assert!(pick(&mut page, EMOJI_KEY));
    assert_eq!(page.float, Float::EmojiPicker);
    assert_eq!(body(&page), "Hi ", "the typed / stays behind");
}

#[tokio::test]
async fn saved_listed_started_from_and_deleted() {
    let (store, _dir) = seeded().await;
    let draft = fresh_draft(&store).await;
    let client = crate::ui::fixtures::client(&store);
    let (window, _seen) = Window::open(client.clone(), draft.clone(), None).await;
    let before = every(&client).await.len();

    // Written, then kept from Send ▾ under a name.
    let mut page = window.page();
    let mut taken = window.dom.in_runtime(|| {
        let mut write = page.write();
        write.subject = "Weekly notes".to_owned();
        type_text(&mut write, "Here is what moved this week. ");
        write.float = Float::SendMenu;
        let act = crate::compose::composer::foot::pick(&mut write, SAVE_KEY);
        assert_eq!(act, crate::compose::composer::foot::Picked::Done);
        assert_eq!(write.float, Float::SaveTemplate(String::new()));
        write.float = Float::SaveTemplate("Weekly".to_owned());
        write.clone()
    });
    let said = save_named(&client, &mut taken, jiff::Timestamp::now()).await;
    assert_eq!(said.as_deref(), Ok("Saved as template “Weekly”"));
    let all = every(&client).await;
    assert_eq!(all.len(), before + 1, "nothing was kept");
    let kept = all
        .iter()
        .map(|(_, template)| template)
        .find(|template| template.name == "Weekly")
        .unwrap_or_else(|| panic!("no template called Weekly in {all:?}"))
        .clone();
    assert_eq!(kept.subject, "Weekly notes");
    assert!(
        !kept.text.contains('/'),
        "the / went into the template: {:?}",
        kept.text
    );
    let rows = template_rows(&all, "");
    let row = rows
        .iter()
        .find(|row| row.key == kept.id.to_string())
        .unwrap_or_else(|| panic!("the template has no row"));
    assert_eq!(row.name, "Weekly");
    assert!(
        row.help
            .as_deref()
            .is_some_and(|help| help.ends_with("· Here is what moved this week.")),
        "{:?}",
        row.help
    );

    // A new, empty page addressed to Dana starts from it.
    let blank = fresh_draft(&store).await;
    let (mut window, _seen) = Window::open(client.clone(), blank.clone(), None).await;
    let mut page = window.page();
    window.dom.in_runtime(|| {
        let mut write = page.write();
        write.to = vec![dana()];
        slash(&mut write);
        assert!(pick(&mut write, START_KEY));
    });
    // The templates are read from the client when the list opens.
    let mut drawn = crate::ui::fixtures::Seen::default();
    let markup = window
        .drawn_until(&mut drawn, |markup| markup.contains(">Weekly<"))
        .await;
    assert!(markup.contains("Start from a template"), "{markup}");
    assert!(
        markup.contains(">Weekly<"),
        "the template is not listed:\n{markup}"
    );
    let drafts_before = client
        .stored()
        .drafts(acct_account())
        .await
        .unwrap_or_else(|why| panic!("the drafts: {why}"))
        .len();

    // Return in the list's field: the one template is the lit row.
    let shell = window.shell;
    let field = *drawn
        .all("aria-label", copy::menus::START_FROM_A_TEMPLATE)
        .last()
        .unwrap_or_else(|| panic!("no field"));
    chord(&mut window.dom, "Enter", Modifiers::empty(), field);
    window.settled().await;

    let opened = window
        .dom
        .in_runtime(|| shell.peek().composing)
        .unwrap_or_else(|| panic!("no page is open"));
    assert_ne!(opened, blank.id, "the empty page is still the one open");
    let started = client
        .stored()
        .draft(opened)
        .await
        .unwrap_or_else(|why| panic!("not persisted: {why}"));
    assert_eq!(started.subject, kept.subject);
    assert_eq!(started.text, kept.text);
    assert_eq!(
        started
            .to
            .iter()
            .map(|a| a.email.as_str())
            .collect::<Vec<_>>(),
        ["dana@example.test"],
        "the chosen To was not kept"
    );
    assert!(
        client.stored().draft(blank.id).await.is_err(),
        "the empty draft was left behind"
    );
    assert_eq!(
        client
            .stored()
            .drafts(acct_account())
            .await
            .unwrap_or_else(|why| panic!("the drafts: {why}"))
            .len(),
        drafts_before,
        "one draft in place of the other"
    );

    // And it goes, saying so.
    let (said, undo) = forget(&client, &kept.id.to_string())
        .await
        .unwrap_or_else(|why| panic!("not deleted: {why}"));
    assert_eq!(said, "Deleted template “Weekly”");
    assert_eq!(every(&client).await.len(), before);

    // What the toast's Undo does: the whole template, under its own id.
    undo.put_back(&client)
        .await
        .unwrap_or_else(|why| panic!("not put back: {why}"));
    let back = every(&client)
        .await
        .into_iter()
        .map(|(_, template)| template)
        .find(|template| template.id == kept.id);
    assert_eq!(back, Some(kept));
}

/// A template's file comes and goes with its words: Undo takes it off the draft, Redo puts it
/// back.
#[test]
fn undoing_an_inserted_template_takes_its_files_off_the_draft() {
    let mut page = page_of("");
    let bytes = b"%PDF-1.4";
    let blob = mail_domain::BlobHash::of(bytes);
    let part = mail_domain::PendingAttachment {
        name: "prices.pdf".to_owned(),
        mime: mail_domain::media_type::parse("application/pdf"),
        blob,
        cid: None,
    };
    let file = mail_core::client::compose::Carried {
        blob,
        name: part.name.clone(),
        size: "8 B".to_owned(),
    };
    // The draft as the client left it once it had added the file.
    let stored = Draft {
        attachments: vec![part.clone()],
        ..draft_of("")
    };
    let caret = page.session.caret;
    put_in(
        &mut page,
        Brought {
            listed: vec![file.clone()],
            parts: vec![part.clone()],
        },
        // A template of a file alone: the step has no words.
        Vec::new(),
        caret,
    );
    let carried = |page: &Page| page.apply_to(&stored, at(5)).attachments;
    assert_eq!(page.attached, std::slice::from_ref(&file));
    assert_eq!(carried(&page), std::slice::from_ref(&part));

    let mut k = page.wire.seq;
    let mut history = |page: &mut Page, what: &str| {
        k += 1;
        feed(page, &message(k, what, None, &[], None), k * 1000);
    };
    history(&mut page, "historyUndo");
    assert!(page.attached.is_empty(), "{:?}", page.attached);
    assert!(carried(&page).is_empty(), "it would have been sent");
    history(&mut page, "historyRedo");
    assert_eq!(page.attached, std::slice::from_ref(&file));
    assert_eq!(carried(&page), [part]);
}

/// Starting from a template keeps the subject the person typed.
#[tokio::test]
async fn starting_from_a_template_keeps_a_typed_subject() {
    let (store, _dir) = seeded().await;
    let client = crate::ui::fixtures::client(&store);
    let kept = fresh_draft(&store).await;
    let template = client
        .template()
        .save(kept.id, "Weekly", jiff::Timestamp::now())
        .await
        .unwrap_or_else(|why| panic!("not kept: {why}"));
    let blank = fresh_draft(&store).await;
    let mut page = Page::of(&blank, Vec::new(), Vec::new());
    page.subject = "Mine".to_owned();
    let started = start_from(&client, &page, template.id, jiff::Timestamp::now())
        .await
        .unwrap_or_else(|why| panic!("not started: {why}"));
    assert_eq!(started.subject, "Mine");
}
