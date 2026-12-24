//! Attachments through anyview: a stored part opened, and its first page and facts ready to draw.
//!
//! The bytes come from the client and anyview reads them from memory: nothing is written to a
//! file. The strip asks for every stored part of a message at once, and each is looked at alone,
//! so that one message holds one part's bytes and pixels at a time.

use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::Duration;

use anyview::{ErrorKind, Fact, Kind, Page, Size, View};
use mail_core::client::Client;
use mail_domain::MessageId;
use mail_ui_model::copy;
use tokio::sync::Semaphore;

use super::peek::{HEAD, mailo_draws};

/// The most bytes of a part that are read, and that one inside it unpacks to.
const MAX_BYTES: u64 = 32 << 20;

/// The most pixels of a picture that is decoded: a photograph from a phone is the largest thing a
/// message carries.
const MAX_PIXELS: u64 = 40_000_000;

/// The longest one part may take.
const MAX_TIME: Duration = Duration::from_millis(500);

/// The room a picture is fitted into, under a megapixel: the strip remembers a few of them.
const ROOM: Size = Size::new(1200, 800);

/// A part as its card draws it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Looked {
    pub name: String,
    /// None for a part there is nothing to draw of.
    pub page: Option<Arc<Page>>,
    /// What is known of it, each under its label.
    pub facts: Vec<(&'static str, String)>,
}

impl Looked {
    /// Whether it is a picture, the one thing a tile shows.
    pub(super) fn is_picture(&self) -> bool {
        matches!(self.page.as_deref(), Some(Page::Image(_)))
    }
}

/// What anyview made of a stored part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Seen {
    /// The card to draw.
    Ready(Looked),
    /// Still on the server: nothing is fetched to look at it.
    NotHere,
    /// mailo's to draw, not anyview's (`peek::mailo_draws`).
    Own,
    /// No card, and why.
    Failed(String),
}

/// Attachment `index` of `message`, looked at by anyview: read from the client here, then opened
/// on a blocking thread.
pub(super) async fn see(client: &Client, message: MessageId, index: usize) -> Seen {
    static TURN: Semaphore = Semaphore::const_new(1);
    let _turn = TURN.acquire().await;
    let message = match client.stored().message(message).await {
        Ok(message) => message,
        Err(why) => return unreadable(why),
    };
    let Some(attachment) = message.attachments.get(index) else {
        return Seen::Failed(copy::status::no_attachment(index));
    };
    if !attachment.is_here() {
        return Seen::NotHere;
    }
    let bytes = match client.stored().attachment(&message, index).await {
        Ok(bytes) => bytes,
        Err(why) => return unreadable(why),
    };
    if mailo_draws(&attachment.name, &bytes[..bytes.len().min(HEAD)]) {
        return Seen::Own;
    }
    let name = mail_core::client::attach::safe_name(&attachment.name);
    tokio::task::spawn_blocking(move || look(name, bytes))
        .await
        .unwrap_or_else(unreadable)
}

/// The part called `name`, opened and its first page drawn. A panic in a reader on hostile bytes
/// is a part that could not be read.
fn look(name: String, bytes: Vec<u8>) -> Seen {
    catch_unwind(AssertUnwindSafe(|| opened(name, bytes))).unwrap_or_else(|_| {
        log::warn!("the reader of an attachment's format panicked");
        Seen::Failed(copy::status::UNREADABLE.to_owned())
    })
}

fn opened(name: String, bytes: Vec<u8>) -> Seen {
    let length = bytes.len() as u64;
    let view = View::options()
        .name(name.clone())
        .max_bytes(MAX_BYTES)
        .max_pixels(MAX_PIXELS)
        .timeout(MAX_TIME)
        .svg(false)
        .read(Cursor::new(bytes));
    let mut view = match view {
        Ok(view) => view,
        // Not a fault of the file's: it is shown as a file, with its size.
        Err(why) if is_only_undrawn(&why) => {
            return Seen::Ready(Looked {
                name,
                page: None,
                facts: worded(&Fact::Length(length)).into_iter().collect(),
            });
        }
        Err(why) => return refused(&why),
    };
    let page = match view.page(0, ROOM) {
        Ok(page) => Some(Arc::new(page)),
        Err(why) if why.kind() == ErrorKind::NoSuchPage || is_only_undrawn(&why) => None,
        Err(why) => return refused(&why),
    };
    let kind = kind(view.kind()).map(|kind| (copy::facts::KIND, kind.to_owned()));
    Seen::Ready(Looked {
        name,
        page,
        facts: kind
            .into_iter()
            .chain(view.facts().iter().filter_map(worded))
            .collect(),
    })
}

/// Whether `why` says there is nothing to draw, of a file that may be sound.
fn is_only_undrawn(why: &anyview::Error) -> bool {
    matches!(
        why.kind(),
        ErrorKind::Unsupported | ErrorKind::TooLarge | ErrorKind::TimedOut
    )
}

fn refused(why: &anyview::Error) -> Seen {
    match why.kind() {
        ErrorKind::Locked => Seen::Failed(copy::status::LOCKED.to_owned()),
        ErrorKind::Damaged => Seen::Failed(copy::status::DAMAGED.to_owned()),
        _ => unreadable(why),
    }
}

/// A part that could not be read: the reason goes to the log, and the card says only that.
fn unreadable(why: impl std::fmt::Display) -> Seen {
    log::warn!("an attachment could not be read for its preview: {why}");
    Seen::Failed(copy::status::UNREADABLE.to_owned())
}

/// What a person calls a file of `kind`; none for a kind this has no word for.
fn kind(kind: Kind) -> Option<&'static str> {
    Some(match kind {
        Kind::Image => copy::facts::IMAGE,
        Kind::Pdf => copy::facts::PDF,
        Kind::Document => copy::facts::DOCUMENT,
        Kind::Book => copy::facts::BOOK,
        Kind::Font => copy::facts::FONT,
        Kind::Audio => copy::facts::AUDIO,
        Kind::Video => copy::facts::VIDEO,
        Kind::Table => copy::facts::TABLE,
        Kind::Tree => copy::facts::DATA,
        Kind::Archive => copy::facts::ARCHIVE,
        Kind::Text => copy::facts::TEXT,
        _ => return None,
    })
}

/// `fact` under its label; none for a fact this has no words for.
fn worded(fact: &Fact) -> Option<(&'static str, String)> {
    Some(match fact {
        Fact::Length(bytes) => (copy::facts::SIZE, mail_domain::human_size(*bytes)),
        Fact::Dimensions(size) => (
            copy::facts::DIMENSIONS,
            copy::facts::dimensions(size.width, size.height),
        ),
        Fact::Duration(lasts) => (copy::facts::DURATION, copy::facts::duration(*lasts)),
        Fact::Title(title) => (copy::facts::TITLE, title.clone()),
        Fact::Author(author) => (copy::facts::AUTHOR, author.clone()),
        Fact::Pages(pages) => (copy::facts::PAGES, pages.to_string()),
        Fact::Slides(slides) => (copy::facts::SLIDES, slides.to_string()),
        Fact::FontFamily(family) => (copy::facts::FAMILY, family.clone()),
        Fact::FontStyle(style) => (copy::facts::STYLE, style.clone()),
        Fact::Encoding(encoding) => (copy::facts::ENCODING, (*encoding).to_owned()),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready(name: &str, bytes: &[u8]) -> Looked {
        match look(name.to_owned(), bytes.to_vec()) {
            Seen::Ready(looked) => looked,
            seen => panic!("{name}: {seen:?}"),
        }
    }

    #[tokio::test]
    async fn a_part_that_is_not_in_the_store_is_an_error_not_a_panic() {
        let (_dir, store) = mail_core::client::testing::seed::open().await;
        let client = Client::open(
            Arc::new(store),
            mail_core::client::ClientConfig::new(tokio::runtime::Handle::current()),
        );
        let seen = see(&client, MessageId::generate(), 0).await;
        assert!(matches!(seen, Seen::Failed(_)), "{seen:?}");
    }

    #[test]
    fn a_picture_is_drawn_and_says_how_large_it_is() {
        let picture = image::RgbImage::from_pixel(64, 32, image::Rgb([30, 120, 200]));
        let mut png = Cursor::new(Vec::new());
        picture.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let png = png.into_inner();
        let looked = ready("beach.png", &png);
        assert!(looked.is_picture());
        assert_eq!(
            looked.facts,
            [
                ("Kind", "Image".to_owned()),
                ("Size", mail_domain::human_size(png.len() as u64)),
                ("Dimensions", "64 × 32".to_owned()),
            ]
        );
    }

    #[test]
    fn a_part_no_reader_knows_and_a_picture_too_large_to_decode_are_files_with_a_size() {
        // The head of a bitmap that says it is 10 000 pixels each way.
        let side = 10_000u32.to_le_bytes();
        let mut large = [&b"BM"[..], &[0; 8], &[54, 0, 0, 0, 40, 0, 0, 0]].concat();
        large.extend([side, side].concat());
        large.extend([1, 0, 24, 0]);
        large.extend([0; 24]);
        for (name, bytes) in [("x.bin", &b"\0\x01\x02\xFF\0"[..]), ("x.bmp", &large)] {
            let looked = ready(name, bytes);
            assert_eq!(looked.page, None, "{name}");
            let size = mail_domain::human_size(bytes.len() as u64);
            assert!(looked.facts.contains(&("Size", size)), "{name}: {looked:?}");
        }
    }

    #[test]
    fn a_damaged_part_says_so() {
        let seen = look("x.zip".to_owned(), b"PK\x03\x04 and nothing else".to_vec());
        assert_eq!(seen, Seen::Failed(copy::status::DAMAGED.to_owned()));
    }

    #[test]
    fn an_svg_is_only_ever_its_own_words() {
        let looked = ready("x", br#"<svg xmlns="http://www.w3.org/2000/svg"/>"#);
        assert!(!looked.is_picture());
    }
}
