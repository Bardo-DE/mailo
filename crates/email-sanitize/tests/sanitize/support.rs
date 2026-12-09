//! What the tests share: the policy they were written against, as a pair of settings, and the
//! sanitizers built for it once.

use email_sanitize::Sanitizer;
pub use email_sanitize::{Css, RemoteImages, Sanitized};
use std::sync::OnceLock;

/// The program's reserved prefix in these tests.
pub const PREFIX: &str = "app-";

/// The two settings a caller chooses between, as the tests were first written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SanitizePolicy {
    pub remote_images: RemoteImages,
    pub css: Css,
}

impl SanitizePolicy {
    /// Remote images blocked, the sender's CSS removed.
    pub const CURRENT: SanitizePolicy = SanitizePolicy {
        remote_images: RemoteImages::Blocked,
        css: Css::Removed,
    };

    /// Remote images blocked, the sender's CSS kept.
    pub const FRAME: SanitizePolicy = SanitizePolicy {
        css: Css::Scrubbed,
        ..SanitizePolicy::CURRENT
    };
}

/// The sanitizer for `policy`, built once.
pub fn sanitizer(policy: SanitizePolicy) -> &'static Sanitizer {
    static BUILT: [OnceLock<Sanitizer>; 4] = [const { OnceLock::new() }; 4];
    let at = 2 * usize::from(policy.css == Css::Scrubbed)
        + usize::from(policy.remote_images == RemoteImages::Allowed);
    BUILT[at].get_or_init(|| {
        Sanitizer::builder()
            .remote_images(policy.remote_images)
            .css(policy.css)
            .reserved_prefix(PREFIX)
            .build()
            .expect("a sanitizer")
    })
}

/// `html` sanitized under `policy`.
pub fn sanitize(html: &str, policy: SanitizePolicy) -> Sanitized {
    sanitizer(policy).sanitize(html).expect("within the limits")
}
