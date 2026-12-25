//! Each kind of file, small and built here, and the hostile ones.

use std::io::{Cursor, Write as _};

use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use super::*;

fn zip_of(parts: &[(&str, &str)]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, body) in parts {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(body.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// A one-page PDF saying `words`, with `trailer` added to its trailer dictionary.
fn pdf_of(words: &str, trailer: &str) -> Vec<u8> {
    let stream = format!("BT /F1 12 Tf 72 720 Td ({words}) Tj ET");
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R \
         /Resources << /Font << /F1 5 0 R >> >> >>"
            .to_owned(),
        format!(
            "<< /Length {} >>\nstream\n{stream}\nendstream",
            stream.len()
        ),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
    ];
    let mut pdf = String::from("%PDF-1.4\n");
    let mut at = Vec::new();
    for (number, object) in (1..).zip(&objects) {
        at.push(pdf.len());
        pdf.push_str(&format!("{number} 0 obj\n{object}\nendobj\n"));
    }
    let xref = pdf.len();
    pdf.push_str("xref\n0 6\n0000000000 65535 f \n");
    for offset in at {
        pdf.push_str(&format!("{offset:010} 00000 n \n"));
    }
    pdf.push_str(&format!(
        "trailer\n<< /Size 6 /Root 1 0 R {trailer}>>\nstartxref\n{xref}\n%%EOF\n"
    ));
    pdf.into_bytes()
}

fn words(text: &str) -> Vec<&str> {
    text.split_whitespace().collect()
}

#[test]
fn each_kind_of_file_gives_its_words() {
    let docx = zip_of(&[(
        "word/document.xml",
        "<w:document><w:body><w:p><w:r><w:t>inv</w:t></w:r><w:r><w:t>oice</w:t></w:r></w:p>\
         <w:p><w:r><w:t>Caf&#233; &amp; co</w:t></w:r></w:p></w:body></w:document>",
    )]);
    let xlsx = zip_of(&[
        ("xl/sharedStrings.xml", "<sst><si><t>total</t></si></sst>"),
        (
            "xl/worksheets/sheet1.xml",
            "<worksheet><sheetData><row><c t=\"s\"><v>0</v></c><c><v>4200</v></c>\
             <c t=\"inlineStr\"><is><t>paid</t></is></c></row></sheetData></worksheet>",
        ),
    ]);
    let pptx = zip_of(&[(
        "ppt/slides/slide1.xml",
        "<p:sld><a:p><a:r><a:t>roadmap</a:t></a:r></a:p></p:sld>",
    )]);
    let odt = zip_of(&[(
        "content.xml",
        "<office:document-content><office:styles>ignored</office:styles><office:body>\
         <text:p>min<text:span>utes</text:span><text:s/>agreed</text:p></office:body>\
         </office:document-content>",
    )]);
    let cases: Vec<(&str, Vec<u8>, &[&str])> = vec![
        ("a.pdf", pdf_of("quarterly figures", ""), &["quarterly", "figures"]),
        ("a.docx", docx, &["invoice", "Café", "&", "co"]),
        ("a.xlsx", xlsx, &["total", "4200", "paid"]),
        ("a.pptx", pptx, &["roadmap"]),
        ("a.odt", odt, &["minutes", "agreed"]),
        (
            "a.rtf",
            br"{\rtf1\ansi{\fonttbl{\f0 Arial;}}{\*\generator x;}\f0 Dear caf\'e9\par \u8364?5 due}"
                .to_vec(),
            &["Dear", "café", "€5", "due"],
        ),
        ("a.txt", b"plain words".to_vec(), &["plain", "words"]),
        ("a.csv", b"name,amount\nada,12".to_vec(), &["name,amount", "ada,12"]),
        (
            "a.html",
            b"<style>p{}</style><p>he<b>llo</b></p><script>var no;</script><div>world</div>".to_vec(),
            &["hello", "world"],
        ),
    ];
    for (name, bytes, want) in cases {
        let kind = kind_of(name, "application/octet-stream").unwrap_or_else(|| panic!("{name}"));
        let text =
            text_of(kind, &bytes, &Limits::default()).unwrap_or_else(|why| panic!("{name}: {why}"));
        assert_eq!(words(&text), want, "{name}");
    }
}

#[test]
fn a_hostile_file_is_not_read() {
    let limits = Limits {
        unzipped: 1024 * 1024,
        depth: 16,
        text: 4096,
        ..Limits::default()
    };
    // Eight mebibytes of one letter deflate to a few kilobytes.
    let bomb = zip_of(&[(
        "word/document.xml",
        &format!("<w:p><w:t>{}</w:t></w:p>", "a".repeat(8 << 20)),
    )]);
    let whole = zip_of(&[("word/document.xml", "<w:p><w:t>word</w:t></w:p>")]);
    let cut = whole[..whole.len() / 2].to_vec();
    let deep = zip_of(&[(
        "word/document.xml",
        &format!("{}{}", "<a>".repeat(100), "</a>".repeat(100)),
    )]);
    // The standard security handler with a key no empty password makes.
    let locked = pdf_of(
        "secret",
        &format!(
            "/Encrypt << /Filter /Standard /V 1 /R 2 /P -4 /O <{key}> /U <{key}> >> \
             /ID [<00112233445566778899AABBCCDDEEFF> <00112233445566778899AABBCCDDEEFF>] ",
            key = "ab".repeat(32)
        ),
    );
    let cases: Vec<(&str, Kind, Vec<u8>, Unread)> = vec![
        ("zip bomb", Kind::Word, bomb, Unread::TooBig),
        ("truncated zip", Kind::Word, cut, Unread::Damaged),
        ("deep XML", Kind::Word, deep, Unread::TooBig),
        (
            "deep RTF",
            Kind::Rtf,
            [b"{\\rtf1".as_slice(), &b"{".repeat(100)].concat(),
            Unread::TooBig,
        ),
        (
            "truncated RTF",
            Kind::Rtf,
            b"{\\rtf1 half".to_vec(),
            Unread::Damaged,
        ),
        ("encrypted PDF", Kind::Pdf, locked, Unread::Encrypted),
        ("not a PDF", Kind::Pdf, b"hello".to_vec(), Unread::Damaged),
        (
            "too much text",
            Kind::Plain,
            b"a ".repeat(4096),
            Unread::TooBig,
        ),
        (
            "binary as text",
            Kind::Plain,
            vec![0, 1, 2],
            Unread::Damaged,
        ),
    ];
    for (name, kind, bytes, want) in cases {
        assert_eq!(text_of(kind, &bytes, &limits), Err(want), "{name}");
    }
}
