//! Every integration test of `mail-domain`, in one binary.
//!
//! Each `tests/*.rs` used to be a binary of its own, and each of them linked the whole
//! dependency graph again. A file here is a module, so a test's name gains its file's name
//! as a prefix: `cargo test -p mail-domain --test domain -- <file>::`.

mod filter;
mod folder;
mod incoming;
mod jmap_id;
mod op;
mod presets;
mod section;
mod serde;
mod threading;
