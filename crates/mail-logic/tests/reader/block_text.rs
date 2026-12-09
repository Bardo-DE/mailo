//! Flowed text, both `delsp` directions, and the monospace veto.

use crate::support::block as support;

use mail_logic::reader::{Block, Dir};
use mail_mime::{Delsp, Flowed};
use support::{sketch, text};

const LISTPOST: &str = include_str!("../fixtures/reader/block/listpost.txt");

#[test]
fn flowed_delsp_joins_or_keeps_the_space() {
    let cases: &[(&str, Flowed, &str)] = &[
        (
            "delsp no keeps the flow space",
            Flowed::Flowed { delsp: Delsp::No },
            "This is a flowed paragraph that continues on the next line.",
        ),
        (
            "delsp yes deletes the flow space",
            Flowed::Flowed { delsp: Delsp::Yes },
            "This is a flowed paragraph thatcontinues on the next line.",
        ),
    ];
    for (name, mode, expect) in cases {
        let doc = text(LISTPOST, *mode);
        let got = sketch(&doc);
        assert!(got.contains(expect), "{name}\n{got}");
    }
}

#[test]
fn cjk_delsp_does_not_insert_a_space_and_the_other_way_does() {
    let raw = include_str!("../fixtures/reader/block/cjk.txt");
    let yes = text(raw, Flowed::Flowed { delsp: Delsp::Yes });
    let no = text(raw, Flowed::Flowed { delsp: Delsp::No });
    let yes = sketch(&yes);
    let no = sketch(&no);
    assert!(
        yes.contains("日本語の文がここで折り返される。"),
        "delsp=yes mangled CJK: {yes}"
    );
    assert!(!yes.contains("ここで 折"), "delsp=yes kept a space: {yes}");
    assert!(
        no.contains("日本語の文がここで 折り返される。"),
        "delsp=no dropped the space: {no}"
    );
}

/// One row: its name, the raw text, its mode, what the sketch contains, and what it must not.
type Case = (
    &'static str,
    &'static str,
    Flowed,
    &'static [&'static str],
    &'static [&'static str],
);

const CASES: &[Case] = &[
    (
        "stuffing comes off and a stuffed quote is a quote",
        " Hello\n > quoted line\n",
        Flowed::Flowed { delsp: Delsp::No },
        &["p ltr Hello\n", "quote\n", "quoted line"],
        &[],
    ),
    (
        "a depth change ends a flowed paragraph",
        "still flowing \n> and then quoted\n",
        Flowed::Flowed { delsp: Delsp::No },
        &["p ltr still flowing\n", "and then quoted"],
        &[],
    ),
    (
        // Fixed lines in one run join with a space, but the trailing flow-space
        // is not a second space, and nothing is deleted the way delsp would.
        "fixed text does not flow on a trailing space",
        "alpha \nbeta\n",
        Flowed::Fixed,
        &["alpha", "beta"],
        &["alphabeta"],
    ),
];

#[test]
fn short_texts_sketch_as_expected() {
    for (name, raw, mode, contains, not_contains) in CASES {
        let got = sketch(&text(raw, *mode));
        for want in *contains {
            assert!(got.contains(want), "{name}: missing {want:?} in {got}");
        }
        for unwanted in *not_contains {
            assert!(!got.contains(unwanted), "{name}: has {unwanted:?} in {got}");
        }
    }
}

#[test]
fn signature_is_the_last_marker() {
    let raw = "\
See the marker.

-- 
not the signature

More prose.

-- 
Ada
ada@example.test
";
    let doc = text(raw, Flowed::Fixed);
    let got = sketch(&doc);
    let sig_at = got.find("sig\n").expect(&got);
    let body = &got[..sig_at];
    let sig = &got[sig_at..];
    assert!(
        body.contains("not the signature") && body.contains("More prose"),
        "the first `-- ` swallowed the body: {got}"
    );
    assert!(
        sig.contains("Ada") && sig.contains("ada@example.test"),
        "the last `-- ` was not the signature: {got}"
    );
    assert!(
        !sig.contains("More prose"),
        "signature took the first `-- `: {got}"
    );
}

#[test]
fn a_quoted_signature_is_not_the_one_at_depth_zero() {
    let raw = "\
Thanks.

> -- 
> Quoted Person

-- 
Real Name
";
    let doc = text(raw, Flowed::Fixed);
    let got = sketch(&doc);
    assert!(got.contains("Quoted Person"), "{got}");
    let sig_at = got.find("sig\n").expect(&got);
    assert!(
        got[sig_at..].contains("Real Name"),
        "depth 0 signature was missed: {got}"
    );
    assert!(
        !got[sig_at..].contains("Quoted Person"),
        "the quoted `-- ` became the signature: {got}"
    );
}

#[test]
fn an_ascii_table_becomes_code_and_a_justified_note_does_not() {
    let doc = text(LISTPOST, Flowed::Flowed { delsp: Delsp::No });
    let got = sketch(&doc);
    assert!(
        got.contains("code ") && got.contains("apples") && got.contains("pears"),
        "the ascii table was not code: {got}"
    );
    let code = doc.blocks.iter().any(|block| {
        matches!(block, Block::Code { text, .. } if text.contains("apples") && text.contains('|').then_some(()).is_none() && text.contains("qty"))
    });
    assert!(code, "table text was not a Code block: {got}");

    let note = text(
        include_str!("../fixtures/reader/block/justified.txt"),
        Flowed::Fixed,
    );
    let got = sketch(&note);
    assert!(!got.contains("code "), "justified prose became code: {got}");
    assert!(
        matches!(note.blocks.first(), Some(Block::Paragraph { .. })),
        "{got}"
    );
}

#[test]
fn a_rust_block_is_code_with_its_language() {
    let doc = text(LISTPOST, Flowed::Flowed { delsp: Delsp::No });
    let code = doc.blocks.iter().find_map(|block| match block {
        Block::Code { lang, text } if text.contains("fn main") => Some((lang, text)),
        _ => None,
    });
    let (lang, text) = code.unwrap_or_else(|| panic!("{}", sketch(&doc)));
    assert_eq!(lang.as_deref(), Some("rust"));
    assert!(text.contains("println!"), "{text}");
}

#[test]
fn hebrew_and_english_take_their_own_directions() {
    let doc = text(
        include_str!("../fixtures/reader/block/hebrew.txt"),
        Flowed::Fixed,
    );
    let dirs: Vec<_> = doc
        .blocks
        .iter()
        .filter_map(|block| match block {
            Block::Paragraph { dir, .. } => Some(*dir),
            _ => None,
        })
        .collect();
    assert_eq!(dirs, vec![Dir::Rtl, Dir::Ltr], "{}", sketch(&doc));
}

/// Each link in `blocks`, as the text it shows and the URL it opens.
fn links(blocks: &[Block]) -> Vec<(String, String)> {
    fn spans_links(spans: &[mail_logic::reader::Span], out: &mut Vec<(String, String)>) {
        for span in spans {
            if let mail_logic::reader::Span::Link { url, spans } = span {
                let shown = spans
                    .iter()
                    .map(|span| match span {
                        mail_logic::reader::Span::Text(text) => text.as_str(),
                        _ => "",
                    })
                    .collect();
                out.push((shown, url.as_str().to_owned()));
            }
        }
    }
    let mut out = Vec::new();
    for block in blocks {
        match block {
            Block::Paragraph { spans, .. } => spans_links(spans, &mut out),
            Block::Quote { blocks, .. } | Block::Signature(blocks) => out.extend(links(blocks)),
            _ => {}
        }
    }
    out
}

/// A linkify case: what it is, the text, and each link's words and where it goes.
type Linked = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
);

#[test]
fn addresses_in_plain_text_are_links() {
    let fixed = Flowed::Fixed;
    let cases: &[Linked] = &[
        (
            "a bare https",
            "See https://a.test/x now",
            &[("https://a.test/x", "https://a.test/x")],
        ),
        (
            "www gets https",
            "at www.a.test.",
            &[("www.a.test", "https://www.a.test/")],
        ),
        (
            "a sentence's full stop",
            "Go to http://a.test/p.",
            &[("http://a.test/p", "http://a.test/p")],
        ),
        (
            "brackets around it",
            "(see https://a.test/x)",
            &[("https://a.test/x", "https://a.test/x")],
        ),
        (
            "its own brackets",
            "https://a.test/wiki/A_(b)",
            &[("https://a.test/wiki/A_(b)", "https://a.test/wiki/A_(b)")],
        ),
        (
            "angle brackets",
            "<https://a.test/y>",
            &[("https://a.test/y", "https://a.test/y")],
        ),
        (
            "ends at CJK text",
            "網址https://a.test/z。謝謝",
            &[("https://a.test/z", "https://a.test/z")],
        ),
        (
            "an email",
            "write ada@example.test, please",
            &[("ada@example.test", "mailto:ada@example.test")],
        ),
        (
            "tracking comes off",
            "https://a.test/?utm_source=x&id=1",
            &[("https://a.test/?utm_source=x&id=1", "https://a.test/?id=1")],
        ),
        (
            "two",
            "https://a.test and b@c.test",
            &[
                ("https://a.test", "https://a.test/"),
                ("b@c.test", "mailto:b@c.test"),
            ],
        ),
        (
            "no scheme to trust",
            "javascript:alert(1) ftp://a.test",
            &[],
        ),
        ("not a domain", "user@localhost and 3@4", &[]),
        ("a bare prefix", "https:// and www.", &[]),
        ("inside a word", "xhttps://a.test", &[]),
    ];
    for (name, raw, expected) in cases {
        let got = links(&text(raw, fixed).blocks);
        let expected: Vec<(String, String)> = expected
            .iter()
            .map(|(shown, url)| ((*shown).to_owned(), (*url).to_owned()))
            .collect();
        assert_eq!(got, expected, "{name}");
    }
}

#[test]
fn a_quoted_link_and_its_line_breaks_stay() {
    let doc = text(
        "On Monday, Ada wrote:\n> see\n> https://a.test/q\n",
        Flowed::Fixed,
    );
    assert_eq!(
        links(&doc.blocks),
        vec![("https://a.test/q".to_owned(), "https://a.test/q".to_owned())]
    );
}

#[test]
fn unflow_gives_back_the_lines_the_writer_meant() {
    let no = Delsp::No;
    let yes = Delsp::Yes;
    let cases: &[(&str, &str, Delsp, &str)] = &[
        (
            "soft lines join",
            "one \ntwo \nthree\nfour",
            no,
            "one two three\nfour",
        ),
        ("delsp=yes drops the marker", "日本 \n語", yes, "日本語"),
        (
            "stuffing comes off",
            " From here\n  two",
            no,
            "From here\n two",
        ),
        ("the separator is hard", "Hi\n-- \nAda", no, "Hi\n-- \nAda"),
        (
            "quotes join at their depth",
            "> a \n> b\n>> c \n>> d",
            no,
            "> a b\n>> c d",
        ),
        ("a change of depth ends a join", "> a \nb", no, "> a \nb"),
        ("spaced markers", "> > a \n> > b", no, ">> a b"),
        ("an empty quoted line", "> a\n>\n> b", no, "> a\n>\n> b"),
        ("crlf", "a \r\nb\r\n", no, "a b\n"),
    ];
    for (name, text, delsp, expected) in cases {
        assert_eq!(mail_mime::unflow(text, *delsp), *expected, "{name}");
    }
}

/// A sender's run of closing brackets is trimmed in one pass: counting them again for each one
/// trimmed took minutes for a message this size.
// A test times itself; a decision never reads the clock.
#[test]
#[allow(clippy::disallowed_methods)]
fn a_long_run_of_closing_brackets_is_trimmed_at_once() {
    let raw = format!("http://a.test/{}", ")".repeat(200_000));
    let began = std::time::Instant::now();
    let got = links(&text(&raw, Flowed::Fixed).blocks);
    assert_eq!(
        got,
        vec![("http://a.test/".to_owned(), "http://a.test/".to_owned())]
    );
    assert!(
        began.elapsed() < std::time::Duration::from_secs(10),
        "{:?}",
        began.elapsed()
    );
}
