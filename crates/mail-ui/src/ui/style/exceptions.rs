//! What mailo's own CSS and markup still may not do by the UI kit's lint, and why. Each entry is
//! one selector, compared whole; a reason names why the rule is right for mailo as it stands,
//! and a gap in the UI kit is reported to the UI kit (coherence rule 3 in `CONTRIBUTING.md`), never
//! patched here.
//!
//! There is none at present: the UI kit v0.3.44 lints `text-overflow` as the Blitz mailo pins draws it,
//! which took the `.truncate` line; the UI kit v0.2.21 put a short-labelled Setting row's control at the
//! row's end, which was the line before that.

use ui_lint::Exception;

pub(super) const STYLE: &[Exception] = &[];

pub(in crate::ui) const MARKUP: &[Exception] = &[];
