//! Hybrid catalog search: in-memory `nucleo` fuzzy index + revision-gated FTS5.
//!
//! InitialIMPL.md §A.1.3 ("Hybrid Search Architecture") and §A.1.6 stage 4:
//!
//! * [`FuzzyCatalog`] is the in-memory [`nucleo`] catalog of
//!   `(work_id, title, author, series_title, sort_score)` entries. Its heap
//!   footprint is measured entry-by-entry (string bytes plus entry bodies) and
//!   bounded by `search.nucleo_budget_mib` (64 MiB by default), so a huge
//!   library degrades by truncation instead of exhausting RAM.
//! * [`Engine`] selects `hybrid`, `nucleo` or `fts`, mirroring Musika's
//!   `MUSIKA_SEARCH_ENGINE`. Hybrid answers from `nucleo` first and lets SQLite
//!   FTS5 (`work_search`) answer or backfill when the catalog is truncated,
//!   absent, or the fuzzy match returned fewer rows than requested.
//! * [`rebuild_from_library`] is the revision-gated FTS5 rebuild: it walks the
//!   catalog with keyset pagination (`WHERE id > ?1 ORDER BY id LIMIT 500`,
//!   never `OFFSET`) and skips the whole pass when `meta.library_rev` equals
//!   `meta.search_rev` and the indexed row count still matches.
//! * FTS5 input is tokenised exactly like `references/musika/src/search.rs`:
//!   non-alphanumerics become separators, then every whitespace token is
//!   double-quoted and suffixed with `*`. FTS5 operators typed by a user
//!   (`"`, `*`, `NEAR(`, `-`, `^`, `:`) therefore stay literal instead of
//!   changing the query's meaning.
//!
//! Text search never panics on malformed input: an empty or fully punctuated
//! query returns no hits before any SQL is built.

mod catalog;
mod engine;
mod fts;
pub(crate) mod fuzzy;
mod query;
mod response;

pub use catalog::{CatalogBuilder, CatalogHandle, FuzzyCatalog, SearchHit, WorkSearchRow};
pub use engine::{
    DEFAULT_NUCLEO_BUDGET_MIB, Engine, KEY_PAGE, MAX_SEARCH_LIMIT, budget_bytes, clean_query,
    fts_query,
};
pub use fts::{
    SeriesSearchRow, build_catalog, fts_search, library_revision, load_catalog_page,
    rebuild_from_library, search_revision, series_fts_search, write_library_revision,
    write_search_revision,
};
pub use fuzzy::{PreparedQuery, score_text_fields};
pub use query::{ParsedSearchQuery, normalize_tag_key, parse_search_query};
pub use response::{SearchResponse, search, search_arc};

#[cfg(test)]
mod tests;
