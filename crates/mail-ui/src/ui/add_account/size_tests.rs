//! The size the window opens at. Its height is measured from the step as it is laid out, and its
//! width is the step's (`tests/app/native_add_account.rs`).

use super::size::{least, opening};
use ui_blitz::Extent;

#[test]
fn the_window_opens_at_the_list_capped_to_the_screen_and_never_below_the_least() {
    let roomy = opening(Some(Extent::new(1920, 1080)));
    assert_eq!(roomy.start(), Extent::new(480, 493));
    assert_eq!(roomy.least(), Some(least()));
    assert_eq!(opening(None).start(), roomy.start());
    // On a small screen the window opens at 85% of it.
    assert_eq!(
        opening(Some(Extent::new(1000, 400))).start(),
        Extent::new(480, 340)
    );
}
