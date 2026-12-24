//! A Space's colour as one row of the presets and a last swatch, Custom, for the form row of its
//! page. Custom opens the colour on its own in a small popover: the hue by chroma field with a
//! handle per colour, the stops and the grain.
//!
//! Every colour it shows comes from the UI kit's `space::palette`; it computes none.

mod edit;
mod field;
mod handles;
mod stops;
mod swatches;

pub use swatches::PresetSwatches;
