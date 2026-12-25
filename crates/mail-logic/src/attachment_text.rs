//! The words inside an attached file, for search: bytes in, text out.
//!
//! The bytes are whatever a sender chose to attach, so every reader here stays inside
//! [`Limits`]. A file that breaks one, is locked with a password or cannot be parsed is not
//! read at all ([`Unread`]); none of that is an error to the person.
//!
//! The time budget is [`pdfrum::Deadline`]'s, which the PDF reader checks as it works and the
//! others here check between pieces.
//!
//! A parser may still panic on bytes nobody foresaw: the caller runs [`text_of`] where a panic
//! ends that file alone.

use std::borrow::Cow;
use std::time::Duration;

use encoding_rs::{Encoding, WINDOWS_1252};
use pdfrum::{Deadline, Document, OpenOptions, Operation};

mod html;
mod rtf;
mod zipped;

#[cfg(test)]
mod tests;

/// How a file's words are got at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Pdf,
    /// Word: `.docx`.
    Word,
    /// Excel: `.xlsx`.
    Excel,
    /// PowerPoint: `.pptx`.
    Slides,
    /// OpenDocument text, sheets and slides.
    OpenDocument,
    Rtf,
    /// Plain text and CSV.
    Plain,
    Html,
}

/// The kind of a file called `name` that its message declares to be `mime`, or `None` for one
/// whose words are not read. The name is asked first: senders label most files
/// `application/octet-stream`.
pub fn kind_of(name: &str, mime: &str) -> Option<Kind> {
    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase());
    let by_name = extension.and_then(|extension| match extension.as_str() {
        "pdf" => Some(Kind::Pdf),
        "docx" | "docm" => Some(Kind::Word),
        "xlsx" | "xlsm" => Some(Kind::Excel),
        "pptx" | "pptm" => Some(Kind::Slides),
        "odt" | "ods" | "odp" => Some(Kind::OpenDocument),
        "rtf" => Some(Kind::Rtf),
        "txt" | "text" | "md" | "csv" | "tsv" | "log" => Some(Kind::Plain),
        "html" | "htm" | "xhtml" => Some(Kind::Html),
        _ => None,
    });
    by_name.or_else(|| match mime.to_ascii_lowercase().as_str() {
        "application/pdf" => Some(Kind::Pdf),
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => {
            Some(Kind::Word)
        }
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => Some(Kind::Excel),
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => {
            Some(Kind::Slides)
        }
        "application/vnd.oasis.opendocument.text"
        | "application/vnd.oasis.opendocument.spreadsheet"
        | "application/vnd.oasis.opendocument.presentation" => Some(Kind::OpenDocument),
        "application/rtf" | "text/rtf" => Some(Kind::Rtf),
        "text/plain" | "text/csv" => Some(Kind::Plain),
        "text/html" => Some(Kind::Html),
        _ => None,
    })
}

/// How far a file is read before it is given up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    /// Most bytes the file itself may be.
    pub input: u64,
    /// Most bytes of text got out of it.
    pub text: usize,
    /// Longest it is worked on.
    pub time: Duration,
    /// Most bytes a zipped document's parts may come to once inflated, all together.
    pub unzipped: u64,
    /// Most files a zipped document may hold.
    pub entries: usize,
    /// Deepest XML elements or RTF groups may nest.
    pub depth: usize,
    /// Most pages a PDF may have.
    pub pages: u32,
    /// Most bytes one compressed stream of a PDF may inflate to.
    pub stream: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            input: 20 * 1024 * 1024,
            text: 1024 * 1024,
            time: Duration::from_secs(5),
            unzipped: 32 * 1024 * 1024,
            entries: 4096,
            depth: 256,
            pages: 1000,
            stream: 32 * 1024 * 1024,
        }
    }
}

/// Why a file's words were not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Unread {
    #[error("it breaks a limit on size, time, nesting or expansion")]
    TooBig,
    #[error("it is encrypted")]
    Encrypted,
    #[error("it is damaged, or not the kind of file it says")]
    Damaged,
}

/// The text of a file of `kind`, as [`Limits`] allow.
pub fn text_of(kind: Kind, bytes: &[u8], limits: &Limits) -> Result<String, Unread> {
    // Past u64::MAX is past any limit: nothing in memory is that long.
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > limits.input {
        return Err(Unread::TooBig);
    }
    let mut out = Out {
        text: String::new(),
        most: limits.text,
        deadline: Deadline::after(limits.time),
    };
    match kind {
        Kind::Pdf => pdf(bytes, limits, &mut out)?,
        Kind::Word | Kind::Excel | Kind::Slides | Kind::OpenDocument => {
            zipped::read(kind, bytes, limits, &mut out)?;
        }
        Kind::Rtf => rtf::read(bytes, limits, &mut out)?,
        Kind::Plain => out.push(&decoded(bytes)?)?,
        Kind::Html => html::read(&decoded(bytes)?, &mut out)?,
    }
    out.in_time()?;
    Ok(out.text)
}

/// The text gathered so far, and what is left of the budget.
struct Out {
    text: String,
    most: usize,
    deadline: Deadline,
}

impl Out {
    fn push(&mut self, more: &str) -> Result<(), Unread> {
        if self.text.len().saturating_add(more.len()) > self.most {
            return Err(Unread::TooBig);
        }
        self.text.push_str(more);
        Ok(())
    }

    /// Ends a word, where the file's own markup does.
    fn end_word(&mut self) -> Result<(), Unread> {
        if self.text.is_empty() || self.text.ends_with(char::is_whitespace) {
            return Ok(());
        }
        self.push(" ")
    }

    fn in_time(&self) -> Result<(), Unread> {
        self.deadline
            .check(Operation::Interpret)
            .map_err(|_| Unread::TooBig)
    }
}

/// Bytes of a text file as text: by its byte-order mark, else UTF-8, else Windows-1252. One with
/// a NUL in it is not text.
fn decoded(bytes: &[u8]) -> Result<Cow<'_, str>, Unread> {
    let text = match Encoding::for_bom(bytes) {
        Some((encoding, mark)) => encoding.decode_without_bom_handling(&bytes[mark..]).0,
        None => match std::str::from_utf8(bytes) {
            Ok(text) => Cow::Borrowed(text),
            Err(_) => WINDOWS_1252.decode_without_bom_handling(bytes).0,
        },
    };
    if text.contains('\0') {
        return Err(Unread::Damaged);
    }
    Ok(text)
}

fn pdf(bytes: &[u8], limits: &Limits, out: &mut Out) -> Result<(), Unread> {
    let bounds = pdfrum::Limits {
        deadline: Some(out.deadline.clone()),
        max_decoded_stream_len: limits.stream,
        ..pdfrum::Limits::default()
    };
    let options = OpenOptions::builder().limits(bounds).build();
    let document = Document::from_bytes_with(bytes.to_vec(), &options).map_err(refused)?;
    // One that opens with no password but restricts its use is left alone too.
    if document.is_encrypted() {
        return Err(Unread::Encrypted);
    }
    let pages = document.page_count();
    if pages > limits.pages {
        return Err(Unread::TooBig);
    }
    for index in 0..pages {
        out.in_time()?;
        let page = document.page(index).map_err(refused)?;
        out.push(&page.text().to_string())?;
        out.end_word()?;
    }
    Ok(())
}

fn refused(why: pdfrum::Error) -> Unread {
    match why {
        pdfrum::Error::WrongPassword => Unread::Encrypted,
        pdfrum::Error::Limit(_) => Unread::TooBig,
        _ => Unread::Damaged,
    }
}
