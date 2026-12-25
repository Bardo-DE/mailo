//! `icons refresh`: one line per provider, what landed.

use mail_core::provider::icon::{IconError, file_stem};
use mail_discover::provider::Provider;

/// What `mailo icons refresh` prints. Failures are a line here; the caller logs them.
pub(super) fn report(results: &[(Provider, Result<usize, IconError>)]) -> String {
    let mut out = String::new();
    for (provider, result) in results {
        let stem = file_stem(*provider);
        match result {
            Ok(bytes) => {
                putln!(out, "{stem}: wrote {bytes} bytes");
            }
            Err(IconError::Unmapped) => {
                putln!(out, "{stem}: letters only");
            }
            Err(_) => {
                putln!(out, "{stem}: not updated");
            }
        }
    }
    out
}
