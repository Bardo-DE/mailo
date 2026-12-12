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
//! Every image is measured from its header before a pixel is decoded, and one past
//! [`MAX_SIDE`] or [`MAX_PIXELS`] is refused with a sentence instead: a few hundred bytes can
//! claim a picture that would take gigabytes to hold. The decoder is given the same limits, so a
//! header that lies about its size still cannot allocate past [`MAX_ALLOC`].

use crate::attach::AttachError;
use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};

use mail_logic::attachment_image::{Fit, Kind, Page, Picture, Refusal, Unavailable, sniff};

use image::{ImageFormat, ImageReader, Limits};
use mail_domain::MessageId;
use mail_store::{Store, blob};

/// The most bytes of an image read to preview it. A photograph from a phone is a few MB.
pub const MAX_IMAGE_BYTES: u64 = 32 << 20;

/// The most bytes of a PDF read to preview it.
pub const MAX_PDF_BYTES: u64 = 64 << 20;

/// The longest side, in pixels, of an image decoded to preview it.
pub const MAX_SIDE: u32 = 12_000;

/// The most pixels an image decoded to preview it may have: 40 megapixels, 160 MB as RGBA.
pub const MAX_PIXELS: u64 = 40_000_000;

/// The most the decoder may allocate for one image.
const MAX_ALLOC: u64 = 256 << 20;

/// How many bytes decide what a part is.
const SNIFF: usize = 16;

/// The format an image of `kind` is decoded as: none for a PDF.
fn format_of(kind: Kind) -> Option<ImageFormat> {
    match kind {
        Kind::Png => Some(ImageFormat::Png),
        Kind::Jpeg => Some(ImageFormat::Jpeg),
        Kind::Gif => Some(ImageFormat::Gif),
        Kind::WebP => Some(ImageFormat::WebP),
        Kind::Pdf => None,
    }
}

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
    let head = blob::head(&mut write, &blob, SNIFF)
        .await
        .map_err(|e| unavailable(&e))?
        .ok_or(Unavailable::NotAPicture)?;
    let kind = sniff(&head).ok_or(Unavailable::NotAPicture)?;
    let size = blob::size(&mut write, &blob)
        .await
        .map_err(|e| unavailable(&e))?
        .ok_or(Unavailable::NotAPicture)?;
    if size > max_bytes_of(kind) {
        return Err(Unavailable::Refused(Refusal::TooManyBytes(size)));
    }
    let bytes = blob::get(&mut write, &blob)
        .await
        .map_err(|e| unavailable(&e))?
        .ok_or(Unavailable::NotAPicture)?;
    // The copy of a part decoded out of its message is kept for the next look.
    write.commit().await.map_err(|e| unavailable(&e))?;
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
    let Some(format) = format_of(kind) else {
        return Err(Refusal::Unreadable);
    };
    // The header alone, under the reader's own default limits: the claim is what is measured,
    // so the preview's tighter limits would refuse it here without saying what it claimed.
    let (width, height) = ImageReader::with_format(Cursor::new(bytes), format)
        .into_dimensions()
        .map_err(|_| Refusal::Unreadable)?;
    if !decodable(width, height) {
        return Err(Refusal::TooLarge { width, height });
    }
    let decode = || {
        let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
        reader.limits(limits());
        reader.decode()
    };
    let decoded = catch_unwind(AssertUnwindSafe(decode))
        .map_err(|_| Refusal::Unreadable)?
        .map_err(|_| Refusal::Unreadable)?;
    let shown = if decoded.width() > fit.width || decoded.height() > fit.height {
        decoded.thumbnail(fit.width, fit.height)
    } else {
        decoded
    };
    let mut png = Vec::new();
    shown
        .to_rgba8()
        .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
        .map_err(|_| Refusal::Unreadable)?;
    Ok(Picture {
        uri: png_uri(&png),
        width: shown.width(),
        height: shown.height(),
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
/// is the last page. A panic in the reader on hostile bytes reads as unreadable.
pub fn pdf_page(bytes: Vec<u8>, number: u32, fit: Fit) -> Result<Page, Refusal> {
    catch_unwind(AssertUnwindSafe(|| render_page(bytes, number, fit)))
        .unwrap_or(Err(Refusal::Unreadable))
}

/// Without the `pdf` feature there is no reader to ask: a PDF is one that could not be read.
#[cfg(not(feature = "pdf"))]
fn render_page(_bytes: Vec<u8>, _number: u32, _fit: Fit) -> Result<Page, Refusal> {
    Err(Refusal::Unreadable)
}

#[cfg(feature = "pdf")]
fn render_page(bytes: Vec<u8>, number: u32, fit: Fit) -> Result<Page, Refusal> {
    use pdfrum::{Document, Error, RenderOptions, VelloCpuBackend};
    let doc = match Document::from_bytes(bytes) {
        Ok(doc) => doc,
        Err(Error::WrongPassword) => return Err(Refusal::Locked),
        Err(_) => return Err(Refusal::Unreadable),
    };
    let count = doc.page_count();
    if count == 0 {
        return Err(Refusal::Empty);
    }
    let number = number.min(count - 1);
    let page = doc.page(number).map_err(|_| Refusal::Unreadable)?;
    let (width, height) = (page.width(), page.height());
    if !(width > 0.0 && height > 0.0) {
        return Err(Refusal::Unreadable);
    }
    let scale = (f64::from(fit.width) / width).min(f64::from(fit.height) / height);
    let options = RenderOptions::builder()
        .scale(scale)
        .background(pdfrum::Color::WHITE)
        .build();
    let pixmap = page
        .render_with(VelloCpuBackend, &options)
        .map_err(|_| Refusal::Unreadable)?;
    let (w, h) = (pixmap.width(), pixmap.height());
    let rgba =
        image::RgbaImage::from_raw(w, h, pixmap.to_straight_rgba()).ok_or(Refusal::Unreadable)?;
    let mut png = Vec::new();
    rgba.write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
        .map_err(|_| Refusal::Unreadable)?;
    Ok(Page {
        picture: Picture {
            uri: png_uri(&png),
            width: w,
            height: h,
        },
        number,
        count,
    })
}

#[cfg(test)]
#[path = "attachment_image_tests.rs"]
mod tests;
