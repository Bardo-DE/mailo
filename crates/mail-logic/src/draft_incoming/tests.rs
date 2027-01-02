use super::*;
use mail_domain::mime::draft_copy;
use mail_domain::{
    BlobHash, DeliveryReport, Mode, PendingAttachment, Priority, SendState, testing,
};

fn now() -> Timestamp {
    testing::now()
}

fn address(name: &str, email: &str) -> Address {
    Address::named(name, email.parse().expect("an address"))
}

fn me() -> Identity {
    let mut identity = testing::identity();
    identity.from = address("Me", "me@example.test");
    identity
}

/// A message from [`me`] with `headers` (each ending in CRLF) and `body`.
fn message(headers: &str, body: &str) -> Vec<u8> {
    format!(
        "From: Me <me@example.test>\r\nTo: Ada <ada@example.test>\r\nSubject: Lunch\r\n\
         Message-ID: <d1@example.test>\r\n{headers}\r\n{body}"
    )
    .into_bytes()
}

fn html(body: &str) -> Vec<u8> {
    message("Content-Type: text/html; charset=utf-8\r\n", body)
}

const APPLE: &str = "<html><head><meta http-equiv=\"content-type\" content=\"text/html; \
charset=utf-8\"></head><body style=\"overflow-wrap: break-word; -webkit-nbsp-mode: space; \
line-break: after-white-space;\">Hi Ada,<div><br></div><div>Some <b>bold</b> and \
<i>italic</i> words,<br>and <a href=\"https://example.test/menu\">the menu</a>.</div><div>\
<ul class=\"MailOutline\"><li>soup</li><li>bread</li></ul><div><br class=\"\"></div></div>\
<blockquote type=\"cite\"><div>Shall we eat?</div></blockquote></body></html>";

const GMAIL: &str = "<div dir=\"ltr\">Hi <b>Ada</b>,<div><br></div><div>Some <u>underlined</u> and \
<a href=\"https://example.test/menu\">a link</a>.</div><ol><li style=\"margin-left:15px\">one\
</li><li style=\"margin-left:15px\">two</li></ol><div>On Mon, 21 Dec 2026 at 10:00, Ada &lt;ada@example.test&gt; \
wrote:<br></div><blockquote class=\"gmail_quote\" \
style=\"margin:0px 0px 0px 0.8ex;border-left:1px solid rgb(204,204,204);padding-left:1ex\">\
<div>Shall we eat?</div></blockquote></div>";

const OUTLOOK: &str = "<html><head><meta http-equiv=\"Content-Type\" content=\"text/html; \
charset=utf-8\"><style type=\"text/css\" style=\"display:none;\"> P {margin-top:0;\
margin-bottom:0;} </style></head><body dir=\"ltr\"><div class=\"elementToProof\" \
style=\"font-family: Aptos, Calibri, Helvetica, sans-serif; font-size: 12pt; color: \
rgb(0, 0, 0);\">Hi <b>Ada</b>,</div><ul><li><div class=\"elementToProof\" \
style=\"font-family: Aptos, sans-serif; font-size: 12pt;\">soup</div></li></ul></body></html>";

const WORD: &str = "<html xmlns:o=\"urn:schemas-microsoft-com:office:office\"><head><style><!--\n\
/* Style Definitions */\np.MsoNormal, li.MsoNormal, div.MsoNormal\n\t{margin:0in;\
font-size:11.0pt;font-family:\"Calibri\",sans-serif;}\na:link, span.MsoHyperlink\n\t\
{color:#0563C1;text-decoration:underline;}\n@page WordSection1\n\t{size:8.5in 11.0in;}\n\
--></style></head><body lang=\"EN-US\" link=\"#0563C1\" vlink=\"#954F72\">\
<div class=\"WordSection1\"><p class=\"MsoNormal\">Hi Ada,<o:p></o:p></p>\
<p class=\"MsoNormal\"><o:p>&nbsp;</o:p></p><p class=\"MsoNormal\"><i>Noon?</i><o:p></o:p></p>\
</div></body></html>";

#[test]
fn an_ordinary_draft_of_another_program_is_taken() {
    let cases = [
        ("Apple Mail", APPLE),
        ("Gmail", GMAIL),
        ("Outlook", OUTLOOK),
        ("Word", WORD),
    ];
    for (name, body) in cases {
        let got = read(&html(body), &[me()], None, now(), BlobHash::of);
        let incoming = got.unwrap_or_else(|refusal| panic!("{name}: {refusal:?}"));
        assert_eq!(incoming.draft.state, SendState::Editing, "{name}");
        assert!(incoming.draft.text.contains("Ada"), "{name}");
    }
}

#[test]
fn what_editing_here_would_lose_is_refused() {
    fn multipart(subtype: &str, parts: &[(&str, &str)]) -> Vec<u8> {
        let body: String = parts
            .iter()
            .map(|(kind, body)| format!("--b\r\nContent-Type: {kind}\r\n\r\n{body}\r\n"))
            .collect();
        message(
            &format!("Content-Type: multipart/{subtype}; boundary=b\r\n"),
            &format!("{body}--b--\r\n"),
        )
    }
    let unheld = Refusal::Unheld;
    let styled = |style: &str| html(&format!("<p style=\"{style}\">a</p>"));
    let cases: Vec<(&str, Vec<u8>, Refusal)> = vec![
        (
            "PGP/MIME",
            multipart("encrypted", &[("application/pgp-encrypted", "Version: 1")]),
            unheld(Unheld::Encrypted),
        ),
        (
            "S/MIME signed",
            multipart("signed", &[("text/plain", "a")]),
            unheld(Unheld::Signed),
        ),
        (
            "inline PGP",
            message("", "-----BEGIN PGP MESSAGE-----\r\nx\r\n"),
            unheld(Unheld::Encrypted),
        ),
        (
            "invitation",
            multipart(
                "alternative",
                &[("text/plain", "a"), ("text/calendar", "BEGIN:VCALENDAR")],
            ),
            unheld(Unheld::Invitation),
        ),
        (
            "inline message",
            multipart("mixed", &[("message/rfc822", "Subject: x\r\n\r\ny")]),
            unheld(Unheld::EnclosedMessage),
        ),
        (
            "two bodies",
            multipart("mixed", &[("text/plain", "a"), ("text/plain", "b")]),
            unheld(Unheld::SeveralBodies),
        ),
        (
            "half an address",
            message("Cc: bob\r\n", "a"),
            unheld(Unheld::Recipient),
        ),
        (
            "Reply-To",
            message("Reply-To: list@example.test\r\n", "a"),
            Refusal::ReplyTo,
        ),
        (
            "receipt",
            message("Disposition-Notification-To: x@example.test\r\n", "a"),
            Refusal::ReceiptElsewhere,
        ),
        (
            "references alone",
            message("References: <a@example.test>\r\n", "a"),
            Refusal::Thread,
        ),
        (
            "table of layout",
            html("<table><tr><td><p>a</p><p>b</p></td></tr></table>"),
            Refusal::Html(HtmlLoss::Changed),
        ),
        (
            "remote image",
            html("<img src=\"https://example.test/a.png\">"),
            Refusal::Html(HtmlLoss::Attribute("src".to_owned())),
        ),
        (
            "font element",
            html("<font>a</font>"),
            Refusal::Html(HtmlLoss::Element("font".to_owned())),
        ),
        (
            "a face of one's own",
            styled("font-family: cursive"),
            Refusal::Html(HtmlLoss::Style("font-family:cursive".to_owned())),
        ),
        (
            "justified",
            styled("text-align: justify"),
            Refusal::Html(HtmlLoss::Style("text-align:justify".to_owned())),
        ),
        (
            "style sheet",
            html("<style>p { color: red }</style><p>a</p>"),
            Refusal::Html(HtmlLoss::StyleSheet),
        ),
    ];
    for (name, raw, want) in cases {
        assert_eq!(
            read(&raw, &[me()], None, now(), BlobHash::of),
            Err(want),
            "{name}"
        );
    }
    let mut other = me();
    other.from = address("Me", "other@example.test");
    assert_eq!(
        read(&message("", "a"), &[other], None, now(), BlobHash::of),
        Err(Refusal::NoIdentity)
    );
}

#[test]
fn a_draft_that_says_no_sender_is_from_the_account_s_default_address() {
    let mut other = me();
    other.from = address("Me", "other@example.test");
    other.default = IsDefault::Alternate;
    other.id = IdentityId::generate();
    let mine = me();
    for from in ["", "From: \r\n"] {
        let raw = format!("{from}To: ada@example.test\r\nSubject: Lunch\r\n\r\nHi\r\n");
        let got = read(
            raw.as_bytes(),
            &[other.clone(), mine.clone()],
            None,
            now(),
            BlobHash::of,
        )
        .expect("taken");
        assert_eq!(got.draft.identity, mine.id, "with {from:?}");

        // A newer writing of a draft from the other address stays from there.
        let got = read(
            raw.as_bytes(),
            &[other.clone(), mine.clone()],
            Some(other.id),
            now(),
            BlobHash::of,
        );
        assert_eq!(got.expect("taken").draft.identity, other.id);
    }
    // One that is written and cannot be read as an address of the account is still somebody's.
    for from in ["Somebody", "Team:;", "x@other.test:;"] {
        let raw = format!("From: {from}\r\nTo: ada@example.test\r\n\r\nHi\r\n");
        let got = read(
            raw.as_bytes(),
            std::slice::from_ref(&mine),
            None,
            now(),
            BlobHash::of,
        );
        assert_eq!(got, Err(Refusal::NoIdentity), "with {from:?}");
    }
}

#[test]
fn text_that_is_not_flowed_keeps_its_lines() {
    let got = read(
        &message("", "one \r\ntwo\r\n"),
        &[me()],
        None,
        now(),
        BlobHash::of,
    )
    .expect("taken");
    assert_eq!(got.draft.text, "one\ntwo\n");
}

/// What our own copy of a draft brings back, field by field.
#[test]
fn a_copy_of_our_own_comes_back_as_the_draft_it_was() {
    let mut identity = me();
    identity.reply_to = Some(address("Me", "replies@example.test"));
    let mut parent = testing::message(1, "ada@example.test", "Lunch", "?");
    parent.rfc_message_id = RfcMessageId::parse("parent@example.test");

    let image = b"not really a png".to_vec();
    let file = b"%PDF-1.7 \x00\x01".to_vec();
    let cid = ContentId::parse("pic@example.test").expect("a content id");
    let attachment = |name: &str, mime: &str, bytes: &[u8], cid| PendingAttachment {
        name: name.to_owned(),
        mime: mail_domain::media_type::parse(mime),
        blob: BlobHash::of(bytes),
        cid,
    };

    let mut original = Draft::blank(&identity, now());
    original.to = vec![address("Ada", "ada@example.test")];
    original.cc = vec![address("Bob", "bob@example.test")];
    original.bcc = vec![address("Eve", "eve@example.test")];
    original.subject = "Re: Déjeuner".to_owned();
    original.in_reply_to = Some(parent.id);
    let mut forwarded = testing::message(2, "bob@example.test", "Menu", ".");
    forwarded.rfc_message_id = RfcMessageId::parse("forwarded@example.test");
    original.forward_of = Some(forwarded.id);
    original.text = "Hello bold it link\n\none\n".to_owned();
    original.html = Some(
        "<p>Hello <strong>bold</strong> <em>it</em> <a href=\"https://example.test/\">link</a>\
         </p><ul><li><p>one</p></li></ul><img alt=\"chart\" src=\"cid:pic@example.test\">"
            .to_owned(),
    );
    original.attachments = vec![
        attachment("résumé.pdf", "application/pdf", &file, None),
        attachment("chart.png", "image/png", &image, Some(cid)),
    ];
    original.receipt = ReceiptRequest::Requested;
    original.openpgp = Some(Mode::Sign);
    original.smime = Some(Mode::Encrypt);
    original.priority = Priority::High;
    original.delivery = DeliveryReport::Requested;
    original.automatic = true;

    let parts = vec![(BlobHash::of(&file), file), (BlobHash::of(&image), image)];
    let id = mail_domain::mime::draft_message_id(&original, &identity);
    let raw = draft_copy(
        &original,
        &identity,
        &id,
        Some(&parent),
        Some(&forwarded),
        &parts,
    )
    .expect("built");
    let mut incoming = read(
        &raw,
        std::slice::from_ref(&identity),
        None,
        now(),
        BlobHash::of,
    )
    .and_then(|incoming| incoming.answering(Some(&parent)))
    .expect("our own copy is taken")
    .forwarding(Some(&forwarded));
    incoming.reorder(BlobHash::of);

    assert!(incoming.draft.automatic);
    let mut back = incoming.draft;
    back.attachments = incoming
        .files
        .into_iter()
        .map(|file| PendingAttachment {
            blob: BlobHash::of(&file.bytes),
            name: file.name,
            mime: file.mime,
            cid: file.cid,
        })
        .collect();

    type Take = fn(&mut Draft, &Draft);
    let fields: [(&str, Take); 15] = [
        ("identity", |d, from| d.identity = from.identity),
        ("to", |d, from| d.to = from.to.clone()),
        ("cc", |d, from| d.cc = from.cc.clone()),
        ("bcc", |d, from| d.bcc = from.bcc.clone()),
        ("subject", |d, from| d.subject = from.subject.clone()),
        ("in_reply_to", |d, from| d.in_reply_to = from.in_reply_to),
        ("forward_of", |d, from| d.forward_of = from.forward_of),
        ("text", |d, from| d.text = from.text.clone()),
        ("html", |d, from| d.html = from.html.clone()),
        ("attachments", |d, from| {
            d.attachments = from.attachments.clone();
        }),
        ("receipt", |d, from| d.receipt = from.receipt),
        ("openpgp", |d, from| d.openpgp = from.openpgp),
        ("smime", |d, from| d.smime = from.smime),
        ("priority", |d, from| d.priority = from.priority),
        ("delivery", |d, from| d.delivery = from.delivery),
    ];
    let lost: Vec<&str> = fields
        .iter()
        .filter(|(_, take)| {
            let mut mixed = original.clone();
            take(&mut mixed, &back);
            mixed.fingerprint() != original.fingerprint()
        })
        .map(|(name, _)| *name)
        .collect();
    // A copy's bytes do not say these, and no draft that asks for either is put up.
    assert_eq!(lost, ["openpgp", "smime"]);
}

/// A message passed on comes back as it went: the words above it in the draft, the message apart.
/// One another program changed is not split off, and is not dropped either.
#[test]
fn a_message_passed_on_is_read_back_apart_only_while_it_is_untouched() {
    let identity = me();
    let html = "<div>---------- Forwarded message ----------</div><br><div><table><tr><td>\
                <a href=\"https://example.test/page\">linked</a>\
                <img src=\"cid:logo@example.test\"></td></tr></table></div>";
    let picture = b"\x89PNG\r\n\x1a\nlogo".to_vec();
    let text = "---------- Forwarded message ----------\nFrom: Bob <bob@example.test>\n\nwords\n";
    let mut draft = Draft::blank(&identity, now());
    draft.subject = "Fwd: Lunch".to_owned();
    draft.text = "See below.".to_owned();
    draft.original = Some(mail_domain::Original {
        text: text.to_owned(),
        html: BlobHash::of(html.as_bytes()),
        pictures: vec![PendingAttachment {
            name: "logo.png".to_owned(),
            mime: mime::IMAGE_PNG,
            blob: BlobHash::of(&picture),
            cid: ContentId::parse("logo@example.test"),
        }],
    });
    let parts = vec![
        (BlobHash::of(html.as_bytes()), html.as_bytes().to_vec()),
        (BlobHash::of(&picture), picture.clone()),
    ];
    let id = mail_domain::mime::draft_message_id(&draft, &identity);
    let raw = draft_copy(&draft, &identity, &id, None, None, &parts).expect("built");

    let taken = |raw: &[u8]| {
        read(
            raw,
            std::slice::from_ref(&identity),
            None,
            now(),
            BlobHash::of,
        )
    };
    let back = taken(&raw).expect("our own copy is taken");
    assert_eq!(back.draft.text.trim_end(), "See below.");
    assert_eq!(back.draft.html, None);
    assert!(back.files.is_empty());
    let passed = back.original.expect("the message passed on");
    assert_eq!(passed.text.trim_end(), text.trim_end());
    assert_eq!(passed.html, html);
    assert_eq!(passed.pictures.len(), 1);
    assert_eq!(passed.pictures[0].bytes, picture);

    // The block is not the one the copy says it put.
    let changed = String::from_utf8(raw).expect("ascii").replace(
        &BlobHash::of(html.as_bytes()).to_string(),
        &BlobHash::of(b"another").to_string(),
    );
    match taken(changed.as_bytes()) {
        Ok(got) => assert!(got.original.is_none() && got.draft.html.is_some()),
        Err(why) => assert!(matches!(why, Refusal::Html(_)), "{why}"),
    }
}
