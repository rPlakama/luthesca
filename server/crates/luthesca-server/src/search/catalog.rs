//! The bounded in-memory `nucleo` fuzzy catalog and its atomic swap handle.
//!
//! Heap usage is measured per entry (struct body plus every owned string and
//! haystack) and bounded by `search.nucleo_budget_mib`; [`FuzzyCatalog::search`]
//! is synchronous and lock-free for readers because the scan swaps a whole new
//! snapshot in.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering as AtomicOrdering};

use parking_lot::RwLock;

thread_local! {
    /// Per-thread `nucleo::Matcher` scratch space so concurrent searches run
    /// in parallel without contending on a shared mutex.
    static NUCLEO_MATCHER: RefCell<nucleo::Matcher> =
        RefCell::new(nucleo::Matcher::new(nucleo::Config::DEFAULT));
}

use super::fuzzy::{NormalizedField, PreparedQuery, score_normalized_fields};

/// Column weights for the in-memory fuzzy score (title dominates, tags least).
const TITLE_WEIGHT: u32 = 100;
const SERIES_WEIGHT: u32 = 90;
const AUTHOR_WEIGHT: u32 = 80;
const TAGS_WEIGHT: u32 = 60;
/// Extra credit per additional matching column, so "frieren" in title *and*
/// author outranks a title-only hit of the same base score.
const EXTRA_COLUMN_BONUS: u32 = 8;

/// One indexed catalog row, shared by the FTS table, the fuzzy catalog and the
/// search responses.
///
/// `sort_score` is an in-memory ranking tie-break (e.g. reading popularity);
/// it is not a `work_search` column and decodes as `0` from SQL. Bigger ranks
/// first, after the text score.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkSearchRow {
    pub work_id: String,
    pub library_id: String,
    pub media_type: String,
    pub title: String,
    pub author: Option<String>,
    pub series_title: Option<String>,
    pub tags_text: Option<String>,
    pub sort_score: i64,
}

impl WorkSearchRow {
    /// The haystack columns matched by the fuzzy catalog, with their weights.
    fn columns(&self) -> [(&str, u32); 4] {
        [
            (self.title.as_str(), TITLE_WEIGHT),
            (self.series_title.as_deref().unwrap_or(""), SERIES_WEIGHT),
            (self.author.as_deref().unwrap_or(""), AUTHOR_WEIGHT),
            (self.tags_text.as_deref().unwrap_or(""), TAGS_WEIGHT),
        ]
    }
}

/// Manual `FromRow` (instead of the derive) keeps the crate independent of
/// sqlx's optional macro feature; the columns are exactly [`FTS_SELECT`].
impl<'r> sqlx::FromRow<'r, sqlx::sqlite::SqliteRow> for WorkSearchRow {
    fn from_row(row: &'r sqlx::sqlite::SqliteRow) -> std::result::Result<Self, sqlx::Error> {
        use sqlx::Row;
        Ok(Self {
            work_id: row.try_get("work_id")?,
            library_id: row.try_get("library_id")?,
            media_type: row.try_get("media_type")?,
            title: row.try_get("title")?,
            author: row.try_get("author")?,
            series_title: row.try_get("series_title")?,
            tags_text: row.try_get("tags_text")?,
            sort_score: row.try_get("sort_score")?,
        })
    }
}

/// One ranked search result plus the rank that produced it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub row: WorkSearchRow,
    /// `nucleo` fuzzy score; FTS5-only hits carry `0` and keep SQL rank order.
    pub score: u32,
}

/// A pre-converted fuzzy haystack for one catalog entry.
struct FuzzyEntry {
    row: WorkSearchRow,
    /// Unicode/ASCII haystacks in [`WorkSearchRow::columns`] order.
    columns: [nucleo::Utf32String; 4],
    /// Pre-tokenized lowercase haystacks for edit-distance & token scoring.
    normalized: [NormalizedField; 4],
    /// Lowercased title, used only as a deterministic sort tie-break.
    lower_title: String,
    /// Budget charge for this entry; see [`FuzzyCatalog::estimated_bytes`].
    bytes: usize,
}

/// The bounded in-memory fuzzy catalog.
///
/// Built once per scan generation and swapped atomically through
/// [`CatalogHandle`]; [`FuzzyCatalog::search`] is synchronous and takes `&self`,
/// so readers never wait for a rebuild.
pub struct FuzzyCatalog {
    entries: Vec<FuzzyEntry>,
    budget_bytes: usize,
    estimated_bytes: usize,
    truncated: bool,
    revision: i64,
}

impl std::fmt::Debug for FuzzyCatalog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FuzzyCatalog")
            .field("entries", &self.entries.len())
            .field("budget_bytes", &self.budget_bytes)
            .field("estimated_bytes", &self.estimated_bytes)
            .field("truncated", &self.truncated)
            .field("revision", &self.revision)
            .finish_non_exhaustive()
    }
}

impl FuzzyCatalog {
    /// Builds a catalog from rows, stopping at `budget_bytes`.
    pub fn build(rows: impl IntoIterator<Item = WorkSearchRow>, budget_bytes: usize) -> Self {
        let mut builder = CatalogBuilder::new(budget_bytes);
        for row in rows {
            if !builder.push(row) {
                break;
            }
        }
        builder.finish()
    }

    /// Starts an incremental catalog build for a paged scan/exporter.
    pub fn builder(budget_bytes: usize) -> CatalogBuilder {
        CatalogBuilder::new(budget_bytes)
    }

    /// The number of indexed entries (books, not bytes).
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the catalog holds no entries (always true on a zero budget).
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The configured heap budget in bytes.
    pub fn budget_bytes(&self) -> usize {
        self.budget_bytes
    }

    /// Measured heap bytes of entries plus their strings.
    pub fn estimated_bytes(&self) -> usize {
        self.estimated_bytes
    }

    /// Whether rows were dropped because of the budget.
    pub fn is_truncated(&self) -> bool {
        self.truncated
    }

    /// The `meta.library_rev` this catalog was built from (`0` if unknown).
    pub fn revision(&self) -> i64 {
        self.revision
    }

    /// Fuzzy searches the catalog, ranking by weighted column score.
    ///
    /// The query is cleaned with [`clean_query`] first, so FTS5 punctuation is
    /// literal here too and `re:` still matches `Re:Zero`. Returns at most
    /// `limit` hits; an empty (or punctuation-only) query returns none.
    pub fn search(&self, raw: &str, limit: usize) -> Vec<SearchHit> {
        let query = PreparedQuery::new(raw);
        if query.is_empty() || limit == 0 || self.entries.is_empty() {
            return Vec::new();
        }
        let pattern = nucleo::pattern::Pattern::parse(
            &query.cleaned,
            nucleo::pattern::CaseMatching::Ignore,
            nucleo::pattern::Normalization::Smart,
        );
        let mut scored: Vec<(u32, &FuzzyEntry)> = Vec::new();
        NUCLEO_MATCHER.with(|cell| {
            let mut matcher = cell.borrow_mut();
            for entry in &self.entries {
                if let Some(score) = score_entry(&query, &pattern, &mut matcher, entry) {
                    scored.push((score, entry));
                }
            }
        });
        scored.sort_by(|(a_score, a), (b_score, b)| {
            b_score
                .cmp(a_score)
                .then_with(|| b.row.sort_score.cmp(&a.row.sort_score))
                .then_with(|| a.lower_title.cmp(&b.lower_title))
                .then_with(|| a.row.work_id.cmp(&b.row.work_id))
        });
        scored
            .into_iter()
            .take(limit)
            .map(|(score, entry)| SearchHit {
                row: entry.row.clone(),
                score,
            })
            .collect()
    }
}

/// Incremental [`FuzzyCatalog`] builder; [`Self::push`] reports when the budget
/// is exhausted so a paged scan can stop fetching rows immediately.
pub struct CatalogBuilder {
    entries: Vec<FuzzyEntry>,
    budget_bytes: usize,
    estimated_bytes: usize,
    truncated: bool,
    revision: i64,
}

impl CatalogBuilder {
    pub(crate) fn new(budget_bytes: usize) -> Self {
        Self {
            entries: Vec::new(),
            budget_bytes,
            estimated_bytes: 0,
            truncated: false,
            revision: 0,
        }
    }

    /// Adds one row. Returns `false` once the budget cannot fit it; the builder
    /// is then finished and keeps the entries accepted so far.
    pub fn push(&mut self, row: WorkSearchRow) -> bool {
        let entry = FuzzyEntry::new(row);
        if self.estimated_bytes.saturating_add(entry.bytes) > self.budget_bytes {
            self.truncated = true;
            return false;
        }
        self.estimated_bytes = self.estimated_bytes.saturating_add(entry.bytes);
        self.entries.push(entry);
        true
    }

    /// Records the `meta.library_rev` the rows came from.
    pub fn set_revision(&mut self, revision: i64) {
        self.revision = revision;
    }

    /// Seals the catalog.
    pub fn finish(mut self) -> FuzzyCatalog {
        // Free the slack the page loader accumulated; a rebuilt catalog should
        // not hold the Vec's growth over-allocation.
        self.entries.shrink_to_fit();
        FuzzyCatalog {
            entries: self.entries,
            budget_bytes: self.budget_bytes,
            estimated_bytes: self.estimated_bytes,
            truncated: self.truncated,
            revision: self.revision,
        }
    }
}

impl FuzzyEntry {
    fn new(row: WorkSearchRow) -> Self {
        let raw_cols = row.columns();
        let normalized: [NormalizedField; 4] = raw_cols.map(|(text, _)| NormalizedField::new(text));
        let columns: [nucleo::Utf32String; 4] = normalized
            .each_ref()
            .map(|field| nucleo::Utf32String::from(field.lower.as_str()));
        let lower_title = row.title.to_lowercase();
        // Budget = entry body + every owned string (ids, display strings,
        // haystacks, normalized tokens, sort key). Haystacks are charged at
        // 4 bytes/char, the worst case of Utf32String's ASCII and Unicode variants.
        let mut bytes = std::mem::size_of::<Self>();
        bytes += row.work_id.len()
            + row.library_id.len()
            + row.media_type.len()
            + row.title.len()
            + row.author.as_deref().map_or(0, str::len)
            + row.series_title.as_deref().map_or(0, str::len)
            + row.tags_text.as_deref().map_or(0, str::len)
            + lower_title.len();
        for column in &columns {
            bytes = bytes.saturating_add(column.len().saturating_mul(4));
        }
        for field in &normalized {
            bytes = bytes.saturating_add(field.heap_bytes());
        }
        Self {
            row,
            columns,
            normalized,
            lower_title,
            bytes,
        }
    }
}

/// Scores one entry against a parsed pattern + closest-result fuzzy scorer.
fn score_entry(
    query: &PreparedQuery,
    pattern: &nucleo::pattern::Pattern,
    matcher: &mut nucleo::Matcher,
    entry: &FuzzyEntry,
) -> Option<u32> {
    let weights = [TITLE_WEIGHT, SERIES_WEIGHT, AUTHOR_WEIGHT, TAGS_WEIGHT];
    let mut nucleo_best = 0u32;
    let mut matched_columns = 0u32;
    for (column, weight) in entry.columns.iter().zip(weights) {
        if column.is_empty() {
            continue;
        }
        if let Some(score) = pattern.score(column.slice(..), matcher) {
            nucleo_best = nucleo_best.max(score.saturating_mul(weight) / 100);
            matched_columns += 1;
        }
    }
    let nucleo_bonus = (matched_columns > 0)
        .then(|| nucleo_best.saturating_add((matched_columns - 1) * EXTRA_COLUMN_BONUS));

    let fields = [
        (&entry.normalized[0], TITLE_WEIGHT),
        (&entry.normalized[1], SERIES_WEIGHT),
        (&entry.normalized[2], AUTHOR_WEIGHT),
        (&entry.normalized[3], TAGS_WEIGHT),
    ];
    score_normalized_fields(query, &fields, nucleo_bonus)
}

/// Atomic holder for the current catalog; the scan swaps a rebuilt catalog in
/// and HTTP readers keep searching the previous snapshot until they drop it.
#[derive(Debug)]
pub struct CatalogHandle {
    current: RwLock<Arc<FuzzyCatalog>>,
    revision: AtomicI64,
    generation: AtomicU64,
}

impl Default for CatalogHandle {
    fn default() -> Self {
        Self::new(FuzzyCatalog::build(std::iter::empty(), 0))
    }
}

impl CatalogHandle {
    /// Wraps the initial catalog.
    pub fn new(catalog: FuzzyCatalog) -> Self {
        let revision = catalog.revision();
        Self {
            current: RwLock::new(Arc::new(catalog)),
            revision: AtomicI64::new(revision),
            generation: AtomicU64::new(0),
        }
    }

    /// Swaps in a freshly rebuilt catalog and returns the previous snapshot's
    /// revision. In-flight searches keep the old snapshot alive (it is `Arc`ed
    /// out under a read lock).
    pub fn swap(&self, catalog: FuzzyCatalog) -> i64 {
        let revision = catalog.revision();
        let mut current = self.current.write();
        let previous = std::mem::replace(&mut *current, Arc::new(catalog));
        drop(current);
        self.revision.store(revision, AtomicOrdering::Release);
        self.generation.fetch_add(1, AtomicOrdering::AcqRel);
        previous.revision()
    }

    /// The current snapshot; cheap (one `Arc` clone under a read lock).
    pub fn snapshot(&self) -> Arc<FuzzyCatalog> {
        Arc::clone(&self.current.read())
    }

    /// The `meta.library_rev` of the current snapshot.
    pub fn revision(&self) -> i64 {
        self.revision.load(AtomicOrdering::Acquire)
    }

    /// How many catalogs have been swapped in (diagnostics and tests).
    pub fn generation(&self) -> u64 {
        self.generation.load(AtomicOrdering::Acquire)
    }

    /// Fuzzy-searches the current snapshot without blocking on SQLite.
    pub fn search(&self, raw: &str, limit: usize) -> Vec<SearchHit> {
        self.snapshot().search(raw, limit)
    }
}
