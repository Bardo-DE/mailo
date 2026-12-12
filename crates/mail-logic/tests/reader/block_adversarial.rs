//! The sanitizer's payloads ([`crate::payloads`]), read again as blocks, plus the stack cap.

use crate::support::block as support;

use email_sanitize::RemoteImages;
use mail_domain::mime::Flowed;
use mail_logic::reader::{ImgSrc, Reached, SafeUrl, from_html, from_text, sanitize};
use std::thread::Builder;

#[test]
fn payloads_leave_no_off_scheme_url_and_no_remote_image_when_blocked() {
    for (name, payload) in crate::payloads::PAYLOADS {
        for images in [RemoteImages::Blocked, RemoteImages::Allowed] {
            let safe = sanitize(payload, support::policy(images)).expect("sanitized");
            let doc = from_html(&safe, &[], images);
            for url in support::urls(&doc) {
                assert!(
                    matches!(url.scheme(), "http" | "https" | "mailto"),
                    "{name} ({images:?}) produced a {} URL",
                    url.scheme()
                );
                assert_eq!(
                    url.as_str().parse::<SafeUrl>().ok(),
                    Some(url.clone()),
                    "{name} URL did not round-trip"
                );
            }
            for src in support::images(&doc) {
                match src {
                    ImgSrc::Remote(_) => assert!(
                        images == RemoteImages::Allowed,
                        "{name}: remote image under Blocked"
                    ),
                    ImgSrc::Inline(uri) => {
                        let ok = [
                            "data:image/png;",
                            "data:image/jpeg;",
                            "data:image/gif;",
                            "data:image/webp;",
                        ]
                        .iter()
                        .any(|prefix| uri.as_str().starts_with(prefix));
                        assert!(
                            ok,
                            "{name}: inline image off the allowlist: {}",
                            uri.as_str()
                        );
                    }
                    ImgSrc::Blocked { host } => {
                        assert!(
                            !host.contains('/'),
                            "{name}: blocked host contains a path: {host}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn deep_html_stays_on_a_small_stack() {
    let nested = "<div>".repeat(8_000) + "kept" + &"</div>".repeat(8_000);
    // The program's sanitizer refuses markup this deep; the block walk must still hold up on
    // whatever a sanitizer with a looser limit hands it.
    assert!(sanitize(&nested, support::policy(RemoteImages::Blocked)).is_err());
    let limits = email_sanitize::Limits::default().with_max_depth(20_000);
    let loose = email_sanitize::Sanitizer::builder()
        .limits(limits)
        .build()
        .expect("a sanitizer");
    let safe = loose.sanitize(&nested).expect("sanitized");
    let doc = on_small_stack(move || from_html(&safe, &[], RemoteImages::Blocked));
    assert_eq!(doc.reached, Reached::Depth, "{}", support::sketch(&doc));
    assert!(
        support::plain(&doc).contains("kept"),
        "deep tags dropped their text: {}",
        support::sketch(&doc)
    );
}

#[test]
fn deep_quotes_stay_on_a_small_stack() {
    let raw = ">".repeat(8_000) + " kept\n";
    let doc = on_small_stack(move || from_text(&raw, Flowed::Fixed));
    assert_eq!(doc.reached, Reached::Depth, "{}", support::sketch(&doc));
    assert!(
        support::plain(&doc).contains("kept"),
        "deep quotes dropped their text: {}",
        support::sketch(&doc)
    );
}

fn on_small_stack<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    Builder::new()
        .name("block-cap".into())
        .stack_size(256 * 1024)
        .spawn(work)
        .expect("spawn")
        .join()
        .expect("the walker overflowed a 256 KiB stack")
}
