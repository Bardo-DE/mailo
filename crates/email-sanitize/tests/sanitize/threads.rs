//! A sanitizer is shared by every thread of a program, and what it counts is each call's own.

use email_sanitize::{Builder, Css, Error, ErrorKind, Limits, RemoteImages, Sanitized, Sanitizer};

fn send_sync<T: Send + Sync>() {}

#[test]
fn what_a_caller_holds_is_send_sync_and_debug() {
    send_sync::<Sanitizer>();
    send_sync::<Builder>();
    send_sync::<Sanitized>();
    send_sync::<Error>();
    send_sync::<Limits>();
    send_sync::<Css>();
    send_sync::<RemoteImages>();
    // Debug on all of them, the sanitizer's hooks and cleaner left out of it.
    let sanitizer = Sanitizer::default();
    assert!(format!("{sanitizer:?}").starts_with("Sanitizer"));
    assert!(format!("{:?}", Sanitizer::builder()).starts_with("Builder"));
    let safe = sanitizer.sanitize("<p>x</p>").expect("sanitized");
    assert!(format!("{safe:?}").contains("Sanitized"));
}

/// Eight threads share one sanitizer and each counts its own message's images: no thread sees
/// another's blocked or kept fetches.
#[test]
fn concurrent_calls_count_their_own_images_and_no_others() {
    let blocked = Sanitizer::default();
    let allowed = Sanitizer::builder()
        .remote_images(RemoteImages::Allowed)
        .build()
        .expect("a sanitizer");
    std::thread::scope(|scope| {
        for thread in 0..8_usize {
            let (blocked, allowed) = (&blocked, &allowed);
            scope.spawn(move || {
                for round in 0..200_usize {
                    let count = 1 + (thread + round) % 5;
                    let html: String = (0..count)
                        .map(|n| format!("<img src=\"https://t{thread}.test/{round}/{n}.gif\">"))
                        .collect();
                    let safe = blocked.sanitize(&html).expect("sanitized");
                    assert_eq!(
                        safe.blocked_remote(),
                        count,
                        "thread {thread} round {round}"
                    );
                    assert!(safe.remote_fetches().is_empty());
                    let safe = allowed.sanitize(&html).expect("sanitized");
                    assert_eq!(safe.blocked_remote(), 0);
                    let want: Vec<String> = (0..count)
                        .map(|n| format!("https://t{thread}.test/{round}/{n}.gif"))
                        .collect();
                    assert_eq!(safe.remote_fetches(), want.as_slice());
                }
            });
        }
    });
}

/// A style hook that calls a sanitizer gets an error, and the call it was made inside still
/// counts what it saw.
#[test]
fn a_call_from_inside_a_style_hook_is_refused_and_corrupts_nothing() {
    use std::sync::{Arc, Mutex, OnceLock};

    let inner: Arc<OnceLock<Sanitizer>> = Arc::new(OnceLock::new());
    let said: Arc<Mutex<Vec<bool>>> = Arc::new(Mutex::new(Vec::new()));
    let (hook_inner, hook_said) = (Arc::clone(&inner), Arc::clone(&said));
    let sanitizer = Sanitizer::builder()
        .style_attribute(&["p"], move |style| {
            if let Some(sanitizer) = hook_inner.get() {
                let refused = matches!(
                    sanitizer
                        .sanitize("<p>inside</p>")
                        .err()
                        .map(|e| e.kind().clone()),
                    Some(ErrorKind::Reentrant)
                );
                if let Ok(mut said) = hook_said.lock() {
                    said.push(refused);
                }
            }
            Some(style.to_owned())
        })
        .build()
        .expect("a sanitizer");
    assert!(inner.set(sanitizer.clone()).is_ok());
    let safe = sanitizer
        .sanitize("<img src=\"https://t.test/a.gif\"><p style=\"color:red\">x</p>")
        .expect("sanitized");
    assert_eq!(safe.blocked_remote(), 1);
    assert!(safe.as_str().contains("style=\"color:red\""));
    // Asked once for each of the two passes, and refused each time.
    let said = said.lock().expect("lock");
    assert!(
        !said.is_empty() && said.iter().all(|refused| *refused),
        "{said:?}"
    );
    // And the sanitizer is usable again: the refusal left nothing set.
    assert!(sanitizer.sanitize("<p>again</p>").is_ok());
}
