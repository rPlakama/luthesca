//! Cover extraction, bounded storage and Material 3 palette pipeline.
//!
//! InitialIMPL.md §A.1.6 stage 3 and §A.1.5 threat T4:
//!
//! * **Guard** — [`probe_dimensions`] reads only the image header; a cover whose
//!   declared dimensions exceed [`MAX_SOURCE_EDGE`] (8192 px, the same bound as
//!   `luthesca_theme::MAX_SOURCE_EDGE`) is rejected *before* the decoder
//!   allocates its pixels, so a 20000 x 20000 "image bomb" costs a header parse
//!   instead of a multi-gigabyte allocation.
//! * **Storage** — the full-size source is kept as-is when it fits and
//!   re-encoded to at most [`MAX_STORED_EDGE`] (4096 px) otherwise; the stored
//!   source is content-addressed by its SHA-256 digest.
//! * **Thumbnail** — a [`THUMBNAIL_EDGE`] (320 px) WebP or JPEG thumbnail is
//!   written through [`write_atomic`] (temp file + `rename(2)`), so a reader
//!   never observes a half-written cache file.
//! * **Palette** — a 112 px sample feeds [`luthesca_theme::ColorScheme`]: both
//!   colour-seed modes (`dominant` / `colorful`) and the complete dark + light
//!   32-role maps for `cover_color` are produced through the shared theme crate.
//! * **Single-flight** — [`claim_cover`] / [`claim_thumbnail`] hand out RAII
//!   [`Claim`]s, so concurrent requests never decode/thumbnail the same cover
//!   twice and a cancelled task releases its claim on drop.
//!
//! All decoding/encoding/palette work is CPU-bound; [`process_cover`] runs it on
//! a blocking worker and [`process_all`] bounds how many workers run at once
//! (`scanner.parallel_workers`).

mod claim;
mod pipeline;
mod storage;

pub use claim::{Claim, claim_cover, claim_thumbnail, cover_in_flight, thumbnail_in_flight};
pub use pipeline::{
    CoverArt, CoverColor, CoverError, CoverOptions, CoverPalette, CoverSeed, CoverSource,
    MAX_SOURCE_EDGE, MAX_STORED_EDGE, THUMBNAIL_EDGE, ThumbFormat, build_cover, guard_dimensions,
    probe_dimensions, process_all, process_cover, sha256_hex,
};
pub use storage::{CoverStore, StoredCover, store_cover, write_atomic};

#[cfg(test)]
mod tests;
