//! What an attachment's card says of the file, under the picture or the lines it draws.

use std::time::Duration;

// The labels.
pub const KIND: &str = "Kind";
pub const SIZE: &str = "Size";
pub const DIMENSIONS: &str = "Dimensions";
pub const DURATION: &str = "Duration";
pub const TITLE: &str = "Title";
pub const AUTHOR: &str = "Author";
pub const PAGES: &str = "Pages";
pub const SLIDES: &str = "Slides";
pub const FAMILY: &str = "Family";
pub const STYLE: &str = "Style";
pub const ENCODING: &str = "Encoding";

// The kinds.
pub const IMAGE: &str = "Image";
pub const PDF: &str = "PDF";
pub const DOCUMENT: &str = "Document";
pub const BOOK: &str = "Book";
pub const FONT: &str = "Font";
pub const AUDIO: &str = "Audio";
pub const VIDEO: &str = "Video";
pub const TABLE: &str = "Table";
pub const DATA: &str = "Data";
pub const ARCHIVE: &str = "Archive";
pub const TEXT: &str = "Text";

/// A picture's size in pixels.
pub fn dimensions(width: u32, height: u32) -> String {
    format!("{width} × {height}")
}

/// How long a recording lasts, as a player shows it: "3:07", "1:02:09".
pub fn duration(lasts: Duration) -> String {
    let seconds = lasts.as_secs();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours == 0 {
        format!("{minutes}:{seconds:02}")
    } else {
        format!("{hours}:{minutes:02}:{seconds:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recording_lasts_what_a_player_would_show() {
        for (seconds, shown) in [(0, "0:00"), (187, "3:07"), (3729, "1:02:09")] {
            assert_eq!(duration(Duration::from_secs(seconds)), shown);
        }
    }
}
