//! Pictures of attachments that are already here: a thumbnail for the reader's strip, and a
//! larger picture, or a PDF's pages, for the viewer it opens.
//!
//! Only stored bytes are ever read. A part still on the server has no preview until it is
//! downloaded, because fetching it to draw a thumbnail would tell its sender it was looked at,
//! and would do so for every message scrolled past.
//!
//! What a part is comes from its first bytes, never its declared type or its name: both are the
//! sender's claim. PNG, JPEG, GIF (its first frame) and WebP are drawn, and a PDF's pages. SVG is
//! never drawn: it is a document, with scripts and references of its own, not a picture.
//!
//! `anyview` reads and draws them. Every image is measured from its header before a pixel is
//! decoded, and one past [`MAX_SIDE`] or [`MAX_PIXELS`] is refused with a sentence instead: a few
//! hundred bytes can claim a picture that would take gigabytes to hold. `anyview` is held to the
//! same pixels, so a header that lies about its size gains nothing.

use crate::attach::AttachError;
use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Duration;

use mail_logic::attachment_image::{Fit, Kind, Page, Picture, Refusal, Unavailable, sniff};

use anyview::{ErrorKind, Fact, Size, View};
use image::{ImageFormat, Limits};
use mail_domain::{BlobHash, MessageId};
use mail_store::{Store, Write, blob};

/// The most bytes of an image read to preview it. A photograph from a phone is a few MB.
pub const MAX_IMAGE_BYTES: u64 = 32 << 20;

/// The most bytes of a PDF read to preview it.
pub const MAX_PDF_BYTES: u64 = 64 << 20;

/// The longest side, in pixels, of an image decoded to preview it.
pub const MAX_SIDE: u32 = 12_000;

/// The most pixels an image decoded to preview it may have: 40 megapixels, 160 MB as RGBA.
pub const MAX_PIXELS: u64 = 40_000_000;

/// The most a decoder may allocate for one image.
const MAX_ALLOC: u64 = 256 << 20;

/// The longest one picture or page may take to draw.
const MAX_TIME: Duration = Duration::from_secs(10);

/// How many bytes decide what a part is.
const SNIFF: usize = 16;

/// The most bytes of `kind` read to preview it.
fn max_bytes_of(kind: Kind) -> u64 {
    match kind {
        Kind::Pdf => MAX_PDF_BYTES,
        Kind::Png | Kind::Jpeg | Kind::Gif | Kind::WebP => MAX_IMAGE_BYTES,
    }
}

/// Attachment `index` of `message`'s stored bytes, if it is a kind that is drawn and not too
/// large to read.
pub async fn load(
    store: &Store,
    message: MessageId,
    index: usize,
) -> Result<(Kind, Vec<u8>), Unavailable> {
    let unavailable = |e: &dyn std::fmt::Display| Unavailable::Store(e.to_string());
    let mut write = store.write().await.map_err(|e| unavailable(&e))?;
    let message = crate::read::message(&mut write, message)
        .await
        .map_err(|e| unavailable(&e))?
        .ok_or(Unavailable::Store("no such message".to_owned()))?;
    let blob = crate::attach::blob_of(&mut write, &message, index)
        .await
        .map_err(|e| match e {
            crate::CoreError::Attachment(AttachError::OnServer { .. }) => Unavailable::NotHere,
            other => Unavailable::Store(other.to_string()),
        })?;
    let read = read(&mut write, &blob).await?;
    // The copy of a part decoded out of its message is kept for the next look.
    write.commit().await.map_err(|e| unavailable(&e))?;
    Ok(read)
}

/// [`load`], for a file a draft carries, which is stored as `blob`.
pub async fn load_file(store: &Store, blob: &BlobHash) -> Result<(Kind, Vec<u8>), Unavailable> {
    let mut write = store
        .write()
        .await
        .map_err(|e| Unavailable::Store(e.to_string()))?;
    read(&mut write, blob).await
}

/// The bytes of `blob`, if they are a kind that is drawn and not too large to read.
async fn read(write: &mut Write, blob: &BlobHash) -> Result<(Kind, Vec<u8>), Unavailable> {
    let unavailable = |e: &dyn std::fmt::Display| Unavailable::Store(e.to_string());
    let head = blob::head(write, blob, SNIFF)
        .await
        .map_err(|e| unavailable(&e))?
        .ok_or(Unavailable::NotAPicture)?;
    let kind = sniff(&head).ok_or(Unavailable::NotAPicture)?;
    let size = blob::size(write, blob)
        .await
        .map_err(|e| unavailable(&e))?
        .ok_or(Unavailable::NotAPicture)?;
    if size > max_bytes_of(kind) {
        return Err(Unavailable::Refused(Refusal::TooManyBytes(size)));
    }
    let bytes = blob::get(write, blob)
        .await
        .map_err(|e| unavailable(&e))?
        .ok_or(Unavailable::NotAPicture)?;
    Ok((kind, bytes))
}

/// Whether an image of `width` × `height` is decoded to preview it.
pub(crate) fn decodable(width: u32, height: u32) -> bool {
    width > 0
        && height > 0
        && width <= MAX_SIDE
        && height <= MAX_SIDE
        && u64::from(width) * u64::from(height) <= MAX_PIXELS
}

/// `bytes`, an image of `kind`, fitted into `fit` and written as a PNG. The header is read
/// first, and an image [`decodable`] refuses is never decoded.
pub fn picture(bytes: &[u8], kind: Kind, fit: Fit) -> Result<Picture, Refusal> {
    if kind == Kind::Pdf {
        return Err(Refusal::Unreadable);
    }
    looking_into(bytes.to_vec(), |view| {
        let claimed = view.facts().iter().find_map(|fact| match fact {
            Fact::Dimensions(size) => Some(*size),
            _ => None,
        });
        match claimed {
            Some(Size { width, height }) if !decodable(width, height) => {
                Err(Refusal::TooLarge { width, height })
            }
            _ => drawn(view, 0, fit),
        }
    })
}

pub(crate) fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_ALLOC);
    limits
}

fn png_uri(png: &[u8]) -> String {
    use base64::Engine as _;
    format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(png)
    )
}

/// Page `number` (from 0) of the PDF `bytes`, fitted into `fit` on white. A number past the end
/// is the last page. Without the `pdf` feature there is no reader to ask, and a PDF is one that
/// could not be read.
pub fn pdf_page(bytes: Vec<u8>, number: u32, fit: Fit) -> Result<Page, Refusal> {
    looking_into(bytes, |view| {
        let count = u32::try_from(view.page_count()).unwrap_or(u32::MAX);
        let last = count.checked_sub(1).ok_or(Refusal::Empty)?;
        let number = number.min(last);
        Ok(Page {
            picture: drawn(view, number, fit)?,
            number,
            count,
        })
    })
}

/// What `look` makes of `bytes` opened. A panic in a reader on hostile bytes reads as unreadable.
fn looking_into<T>(
    bytes: Vec<u8>,
    look: impl FnOnce(&mut View) -> Result<T, Refusal>,
) -> Result<T, Refusal> {
    let options = View::options()
        .max_bytes(MAX_PDF_BYTES)
        .max_pixels(MAX_PIXELS)
        .timeout(MAX_TIME)
        .svg(false);
    catch_unwind(AssertUnwindSafe(|| {
        let mut view = options.read(Cursor::new(bytes)).map_err(refusal)?;
        look(&mut view)
    }))
    .unwrap_or(Err(Refusal::Unreadable))
}

/// Page `number` of `view`, fitted into `fit` and written as a PNG.
fn drawn(view: &mut View, number: u32, fit: Fit) -> Result<Picture, Refusal> {
    let fit = Size::new(fit.width, fit.height);
    let page = view.page(number as usize, fit).map_err(refusal)?;
    let anyview::Page::Image(image) = page else {
        return Err(Refusal::Unreadable);
    };
    let Size { width, height } = image.size();
    let pixels =
        image::RgbaImage::from_raw(width, height, image.into_rgba()).ok_or(Refusal::Unreadable)?;
    let mut png = Vec::new();
    pixels
        .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
        .map_err(|_| Refusal::Unreadable)?;
    Ok(Picture {
        uri: png_uri(&png),
        width,
        height,
    })
}

fn refusal(why: anyview::Error) -> Refusal {
    match why.kind() {
        ErrorKind::Locked => Refusal::Locked,
        ErrorKind::TimedOut => Refusal::TooSlow,
        _ => Refusal::Unreadable,
    }
}

#[cfg(test)]
#[path = "attachment_image_tests.rs"]
mod tests;
