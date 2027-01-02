use super::*;
use crate::compose::{Saying, draft_answer_in, draft_new, move_draft_to};
use mail_domain::{MessageId, ReplyScope};
use mail_logic::compose::{Answer, Quote};
use mail_logic::editor::{ImageRef, Node, Object, ParaKind};
use mail_logic::signature::{Picture, recognise, region};
use mail_store::testing::{self, at};
use tempfile::TempDir;

const ME: &str = "me@example.test";
const ELSEWHERE: &str = "me@elsewhere.test";

fn account() -> AccountId {
    testing::id("a1")
}

fn other_account() -> AccountId {
    testing::id("a2")
}

/// A signature of `identity`'s called `name`, its words `text`, written in the composer: bold.
fn rich(
    identity: IdentityId,
    name: &str,
    text: &str,
    new_mail: IsDefault,
    replies: IsDefault,
) -> Signature {
    Signature {
        id: SignatureId::generate(),
        identity,
        name: name.to_owned(),
        html: Some(format!("<p><b>{text}</b></p>")),
        text: text.to_owned(),
        new_mail,
        replies,
    }
}

/// Keeps `signature`, in a transaction of its own.
async fn put(store: &Store, signature: &Signature) {
    restore(store, signature).await.unwrap();
}

/// The signatures of `identity`.
async fn signatures_of(store: &Store, identity: IdentityId) -> Vec<Signature> {
    of_identity(store, identity).await.unwrap()
}

/// A store with one message and two accounts, each sending as one identity with signatures:
/// the first's for everything, and the second's one for new mail and one for replies. The message
/// is the first account's, from ada.
async fn two_accounts() -> (TempDir, Store, MessageId, IdentityId, IdentityId) {
    let (dir, store) = testing::open().await;
    testing::add(&store, &account(), ME).await;
    testing::add(&store, &other_account(), ELSEWHERE).await;
    let here = testing::add_identity(&store, &account(), ME, IsDefault::Default).await;
    let there =
        testing::add_identity(&store, &other_account(), ELSEWHERE, IsDefault::Default).await;
    use IsDefault::{Alternate, Default};
    for signature in [
        rich(here, "Work", "Ada at Work", Default, Default),
        rich(there, "Home", "Ada at Home", Default, Alternate),
        rich(there, "Brief", "A.", Alternate, Default),
    ] {
        put(&store, &signature).await;
    }
    let thread = testing::bare_thread(&store, &account()).await;
    let mut record = testing::record(&account(), thread, 0);
    // Downloaded, as a message that is answered has to be.
    record.body = mail_store::message::Body::Whole {
        raw: testing::put_blob(&store, b"Subject: Subject 0\r\n\r\nhello\r\n").await,
        text: Some("hello\r\n".to_owned()),
    };
    let message = record.id;
    testing::put(&store, &[record]).await;
    (dir, store, message, here, there)
}

/// The draft `id` as the store has it.
async fn stored_draft(store: &Store, id: mail_domain::DraftId) -> Draft {
    let mut read = store.read().await.unwrap();
    crate::read::draft(&mut read, id).await.unwrap().unwrap()
}

/// A new message starts with the identity's default for new mail, under the separator, in the
/// text part and with its formatting in the HTML part; moved to another account (From), it is
/// that identity's default instead, and what was written above stays.
#[tokio::test]
async fn a_new_message_is_signed_with_the_default_and_signed_again_when_from_changes() {
    let (_dir, store, _, here, there) = two_accounts().await;
    let draft = mail_store::in_write!(store, |write| draft_new(
        &mut write,
        account(),
        &[],
        "Plans",
        "See you at noon",
        at(1),
        &mail_logic::compose::Writing::PLAIN
    )
    .await
    .unwrap());
    assert_eq!(draft.identity, here);
    assert!(
        draft
            .text
            .ends_with("See you at noon\r\n\r\n-- \r\nAda at Work\r\n"),
        "{:?}",
        draft.text
    );
    let html = draft
        .html
        .as_deref()
        .expect("a signature with HTML gives the draft some");
    assert!(
        html.contains("<p>-- </p><p><strong>Ada at Work</strong></p>"),
        "{html}"
    );
    assert_eq!(draft.written(), "See you at noon");

    let moved = mail_store::in_write!(store, |write| move_draft_to(
        &mut write,
        draft.id,
        other_account(),
        at(2)
    )
    .await
    .unwrap());
    assert_eq!(
        (moved.account.clone(), moved.identity),
        (other_account(), there)
    );
    assert!(moved.text.contains("Ada at Home"), "{:?}", moved.text);
    assert!(!moved.text.contains("Ada at Work"), "{:?}", moved.text);
    assert_eq!(moved.written(), "See you at noon");
    assert_eq!(
        stored_draft(&store, draft.id).await,
        moved,
        "what was moved is what is stored"
    );

    // And back: the first identity's own again.
    let back = mail_store::in_write!(store, |write| move_draft_to(
        &mut write,
        draft.id,
        account(),
        at(3)
    )
    .await
    .unwrap());
    assert!(back.text.contains("Ada at Work"), "{:?}", back.text);
    assert!(!back.text.contains("Ada at Home"), "{:?}", back.text);
}

/// A signature the person changed in the draft is not one of the identity's, so all of it is
/// replaced; an identity with no default takes the signature off.
#[tokio::test]
async fn an_edited_signature_is_replaced_whole_and_no_default_leaves_none() {
    let (_dir, store, _, _, there) = two_accounts().await;
    for signature in signatures_of(&store, there).await {
        delete(&store, signature.id).await.unwrap();
    }
    let mut draft = mail_store::in_write!(store, |write| draft_new(
        &mut write,
        account(),
        &[],
        "",
        "Hi",
        at(1),
        &mail_logic::compose::Writing::PLAIN
    )
    .await
    .unwrap());
    draft.text = draft.text.replace("Ada at Work", "Ada, at work today");
    draft.html = None;
    let mut write = store.write().await.unwrap();
    crate::compose::save(&mut write, &draft).await.unwrap();
    write.commit().await.unwrap();

    let moved = mail_store::in_write!(store, |write| move_draft_to(
        &mut write,
        draft.id,
        other_account(),
        at(2)
    )
    .await
    .unwrap());
    assert!(!moved.text.contains("-- "), "{:?}", moved.text);
    assert!(!moved.text.contains("at work"), "{:?}", moved.text);
    assert_eq!(moved.written(), "Hi");
}

/// A reply is signed with the default for replies, under the quoted original unless the
/// signature is asked above it.
#[tokio::test]
async fn a_reply_takes_the_default_for_replies_where_it_is_placed() {
    let (_dir, store, first_message, here, _) = two_accounts().await;
    // The reply leaves from the message's account: give its identity a default for replies.
    let here_reply = rich(
        here,
        "Brief",
        "A.",
        IsDefault::Alternate,
        IsDefault::Default,
    );
    put(&store, &here_reply).await;
    // (placement, whether the signature comes before the attribution line)
    for (placement, above) in [
        (Placement::BelowQuote, false),
        (Placement::AboveQuote, true),
    ] {
        let draft = mail_store::in_write!(store, |write| draft_answer_in(
            &mut write,
            first_message,
            Saying {
                to: Answer::Scope(ReplyScope::Sender),
                quote: Quote::Whole,
                body: "Yes please",
            },
            at(1),
            &jiff::tz::TimeZone::system(),
            &mail_logic::compose::Writing {
                signature: placement,
                ..mail_logic::compose::Writing::PLAIN
            },
        )
        .await
        .unwrap());
        let text = &draft.text;
        let separator = text.find("\r\n-- \r\nA.\r\n").expect(text);
        let quote = text.find("wrote:").expect(text);
        assert!(!text.contains("Ada at Work"), "{placement:?}: {text:?}");
        assert_eq!(separator < quote, above, "{placement:?}: {text:?}");
        assert!(text.starts_with("Yes please"), "{placement:?}: {text:?}");
    }
}

fn para(text: &str) -> Node {
    Node::plain(ParaKind::Paragraph, text)
}

/// Words typed under a signature that is one of the identity's survive its being swapped; a
/// document with no signature takes one at its end, after the line it opens on.
#[tokio::test]
async fn a_swap_replaces_only_the_signature_it_recognises() {
    let (_dir, store, _, here, there) = two_accounts().await;
    let work = &signatures_of(&store, here).await[0];
    let home = &signatures_of(&store, there).await[0];
    let doc = Doc {
        nodes: vec![
            para("Hello"),
            Node::Object(mail_logic::editor::Object::Signature),
            para("Ada at Work"),
            para("PS: typed under it"),
        ],
    };
    assert_eq!(
        recognise(&doc, std::slice::from_ref(work)),
        Some((work.id, 1..3))
    );
    let (op, at) = swap(
        &doc,
        std::slice::from_ref(work),
        Some(home),
        Placement::default(),
    )
    .expect("a different signature is an edit");
    assert_eq!(at, 1);
    let mut swapped = doc.clone();
    apply(&mut swapped, op).unwrap();
    let words: Vec<String> = swapped
        .nodes
        .iter()
        .map(|n| plain_of(std::slice::from_ref(n)))
        .collect();
    assert_eq!(words, ["Hello", "", "Ada at Home", "PS: typed under it"]);
    assert_eq!(
        swap(
            &swapped,
            std::slice::from_ref(home),
            Some(home),
            Placement::default()
        ),
        None,
        "the same signature again is no edit"
    );

    // Words typed on at the end of the signature's own line are kept, on a line of theirs.
    let run_on = Doc {
        nodes: vec![
            para("Hello"),
            Node::Object(mail_logic::editor::Object::Signature),
            para("Ada at Work, my words"),
        ],
    };
    let (op, _) = swap(
        &run_on,
        std::slice::from_ref(work),
        Some(home),
        Placement::default(),
    )
    .unwrap();
    let mut swapped = run_on.clone();
    apply(&mut swapped, op).unwrap();
    assert_eq!(plain_of(&swapped.nodes), "Hello\nAda at Home\n, my words");

    // The longest signature it begins with is the one it was, though a shorter one fits too, and
    // a longer word is not one with more typed on.
    let titled = Signature {
        text: "Ada\nCTO".to_owned(),
        ..work.clone()
    };
    let short = Signature {
        text: "Ada".to_owned(),
        ..work.clone()
    };
    for (words, kept) in [
        (["Ada", "CTO"], "Hello\nAda at Home"),
        (["Adam", "CTO"], "Hello\nAda at Home"),
    ] {
        let mut signed = Doc {
            nodes: vec![
                para("Hello"),
                Node::Object(mail_logic::editor::Object::Signature),
                para(words[0]),
                para(words[1]),
            ],
        };
        let known = [short.clone(), titled.clone()];
        let (op, _) = swap(&signed, &known, Some(home), Placement::default()).unwrap();
        apply(&mut signed, op).unwrap();
        assert_eq!(plain_of(&signed.nodes), kept);
    }

    let blank = Doc {
        nodes: vec![para("")],
    };
    let (op, at) = swap(&blank, &[], Some(home), Placement::default()).unwrap();
    assert_eq!(at, 1, "the line it opens on stays above the signature");
    let mut signed = blank.clone();
    apply(&mut signed, op).unwrap();
    assert_eq!(region(&signed), Some(1..3));
}

/// A picture nothing holds the bytes of is left out of what is kept: its `cid:` names a part
/// only another draft carries, and every message signed with it would show it broken.
#[tokio::test]
async fn a_signature_keeps_its_words_and_leaves_out_a_picture() {
    let (_dir, store, _, here, _) = two_accounts().await;
    let work = &signatures_of(&store, here).await[0];
    let doc = Doc {
        nodes: vec![
            para("Ada at Work"),
            Node::Object(mail_logic::editor::Object::Image {
                src: mail_logic::editor::ImageRef::of_cid(
                    &mail_domain::ContentId::parse("logo@example.test").unwrap(),
                ),
                alt: "Logo".to_owned(),
            }),
        ],
    };
    let kept = write(&store, work.id, &doc, &[]).await.unwrap();
    let html = kept.html.as_deref().expect("words keep their HTML");
    assert!(html.contains("Ada at Work"), "{html}");
    assert!(!html.contains("logo@example.test"), "{html}");
    assert!(!html.contains("<img"), "{html}");
    assert_eq!(signatures_of(&store, here).await[0], kept);
}

/// A deleted signature is handed back whole, and putting it back gives the identity the same
/// signature again: its id, words and defaults.
#[tokio::test]
async fn a_deleted_signature_is_put_back_as_it_was() {
    let (_dir, store, _, here, _) = two_accounts().await;
    let work = signatures_of(&store, here).await.remove(0);
    let had = delete(&store, work.id).await.unwrap();
    assert_eq!(had, work);
    assert!(signatures_of(&store, here).await.is_empty());
    restore(&store, &had).await.unwrap();
    assert_eq!(
        signatures_of(&store, here).await,
        std::slice::from_ref(&work)
    );
    let mut read = store.read().await.unwrap();
    assert_eq!(
        default_for(&mut read, here, SignatureUse::Replies)
            .await
            .unwrap(),
        Some(work)
    );
}

/// A picture added to a signature, and the document that shows it under `words`.
fn pictured(words: &str, bytes: &[u8]) -> (Doc, Picture) {
    let picture = Picture::new("image/png", bytes.to_vec());
    let mut nodes: Vec<Node> = (!words.is_empty())
        .then(|| para(words))
        .into_iter()
        .collect();
    nodes.push(Node::Object(Object::Image {
        src: ImageRef::of_cid(&picture.cid),
        alt: String::new(),
    }));
    (Doc { nodes }, picture)
}

/// A signature's picture is kept in it, and stays when its words are written again without
/// the bytes being handed over a second time.
#[tokio::test]
async fn a_signature_keeps_its_picture() {
    let (_dir, store, _, here, _) = two_accounts().await;
    let work = &signatures_of(&store, here).await[0];
    let (doc, picture) = pictured("Ada at Work", b"not really a png");
    let kept = write(&store, work.id, &doc, std::slice::from_ref(&picture))
        .await
        .unwrap();
    assert_eq!(pictures_of(&kept), std::slice::from_ref(&picture));
    assert_eq!(kept.text, "Ada at Work");
    let again = write(&store, work.id, &doc, &[]).await.unwrap();
    assert_eq!(pictures_of(&again), [picture]);
}

/// Pictures past what a body may carry are refused, and the signature is left as it was.
#[tokio::test]
async fn a_signature_refuses_pictures_past_the_budget() {
    let (_dir, store, _, here, _) = two_accounts().await;
    let work = signatures_of(&store, here).await.remove(0);
    let (doc, picture) = pictured("Ada", &vec![0; mail_domain::mime::INLINE_BUDGET]);
    let refused = write(&store, work.id, &doc, &[picture]).await;
    assert!(
        matches!(
            refused,
            Err(CoreError::Draft(DraftError::InlineImagesTooBig { .. }))
        ),
        "{refused:?}"
    );
    assert_eq!(signatures_of(&store, here).await[0], work);
}

/// A new message and a reply signed with a picture carry it inline, and their text part says
/// nothing of it: not `[image]`, and with no words not even the separator.
#[tokio::test]
async fn a_draft_signed_with_a_picture_carries_it_and_its_text_says_nothing_of_it() {
    for words in ["Ada at Work", ""] {
        let (_dir, store, message, here, _) = two_accounts().await;
        let work = &signatures_of(&store, here).await[0];
        let (doc, picture) = pictured(words, b"not really a png");
        write(&store, work.id, &doc, std::slice::from_ref(&picture))
            .await
            .unwrap();
        let new = mail_store::in_write!(store, |write| draft_new(
            &mut write,
            account(),
            &[],
            "Plans",
            "See you",
            at(1),
            &mail_logic::compose::Writing::PLAIN
        )
        .await
        .unwrap());
        let reply = mail_store::in_write!(store, |write| draft_answer_in(
            &mut write,
            message,
            Saying {
                to: Answer::Scope(ReplyScope::Sender),
                quote: Quote::Whole,
                body: "Yes",
            },
            at(2),
            &jiff::tz::TimeZone::UTC,
            &mail_logic::compose::Writing::PLAIN
        )
        .await
        .unwrap());
        for draft in [new, reply] {
            let stored = stored_draft(&store, draft.id).await;
            let cids: Vec<_> = stored.attachments.iter().map(|a| a.cid.clone()).collect();
            assert_eq!(cids, [Some(picture.cid.clone())], "{words:?}");
            let html = stored.html.as_deref().expect("a picture needs HTML");
            assert!(html.contains(&format!("cid:{}", picture.cid)), "{html}");
            assert!(!stored.text.contains("[image"), "{:?}", stored.text);
            assert_eq!(
                stored.text.contains("-- "),
                !words.is_empty(),
                "{:?}",
                stored.text
            );
        }
    }
}

/// The message format decides whether a signature's picture makes a reply or a forward HTML:
/// plain stays plain, and a reply that answers in kind follows the original.
#[tokio::test]
async fn a_pictured_signature_leaves_the_format_to_the_setting() {
    use mail_logic::compose::{Replies, Writing, Written};
    let (_dir, store, plain, here, _) = two_accounts().await;
    let work = &signatures_of(&store, here).await[0];
    let (doc, picture) = pictured("Ada at Work", b"not really a png");
    write(&store, work.id, &doc, std::slice::from_ref(&picture))
        .await
        .unwrap();
    let thread = testing::bare_thread(&store, &account()).await;
    let mut record = testing::record(&account(), thread, 1);
    record.body = mail_store::message::Body::Whole {
        raw: testing::put_blob(
            &store,
            b"Subject: Rich\r\nContent-Type: text/html\r\n\r\n<p><b>hello</b></p>\r\n",
        )
        .await,
        text: Some("hello\r\n".to_owned()),
    };
    let rich = record.id;
    testing::put(&store, &[record]).await;

    // (what is answered, the format chosen, whether replies answer in kind, HTML expected)
    for (answered, format, replies, html) in [
        (plain, Written::Plain, Replies::AsChosen, false),
        (rich, Written::Plain, Replies::AsChosen, false),
        (plain, Written::Plain, Replies::AsOriginal, false),
        (rich, Written::Plain, Replies::AsOriginal, true),
        (plain, Written::Rich, Replies::AsOriginal, false),
        (rich, Written::Rich, Replies::AsOriginal, true),
        (plain, Written::Rich, Replies::AsChosen, true),
    ] {
        let writing = Writing {
            format,
            replies,
            ..Writing::PLAIN
        };
        let draft = mail_store::in_write!(store, |write| draft_answer_in(
            &mut write,
            answered,
            Saying {
                to: Answer::Scope(ReplyScope::Sender),
                quote: Quote::Whole,
                body: "",
            },
            at(1),
            &jiff::tz::TimeZone::system(),
            &writing,
        )
        .await
        .unwrap());
        // What is stored carries the pictures.
        let draft = stored_draft(&store, draft.id).await;
        let case = format!("{format:?} {replies:?} answered rich: {}", answered == rich);
        assert_eq!(draft.html.is_some(), html, "{case}");
        assert_eq!(!draft.attachments.is_empty(), html, "{case}");
    }

    // A forward answers nothing, so the setting alone says.
    for (forwarded, format) in [
        (plain, Written::Plain),
        (rich, Written::Plain),
        (plain, Written::Rich),
    ] {
        let writing = Writing {
            format,
            forwards: mail_logic::compose::Forwards::AsText,
            ..Writing::PLAIN
        };
        let draft = mail_store::in_write!(store, |write| crate::compose::draft_forward(
            &mut write,
            forwarded,
            &[],
            "",
            at(1),
            &writing,
        )
        .await
        .unwrap());
        assert_eq!(
            draft.html.is_some(),
            format == Written::Rich,
            "{format:?} forwarded rich: {}",
            forwarded == rich
        );
    }
}
