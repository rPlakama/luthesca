//! Keyset (cursor) pagination for `GET /api/v1/works`.
//!
//! The catalog is ordered by a stable `(sort key, id)` pair and the next page
//! is fetched with a strict `WHERE (key, id) > (?, ?)` comparison — never
//! `OFFSET` — so page `N` costs the same as page 1 on a 100k-work library
//! (InitialIMPL.md §A.1.3 "Keyset Pagination"). Cursors are opaque
//! base64url-encoded JSON carrying the sort kind, the last row's sort key(s)
//! and its id; a cursor minted for a different `sort` is rejected (400) instead
//! of silently returning a mixed-up page.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::Value;

use super::ApiError;

/// Maximum rows per page (also the batch size the search rebuild uses).
pub(crate) const PAGE_LIMIT: i64 = 500;

/// Default page size when `?limit=` is absent.
pub(crate) const DEFAULT_LIMIT: i64 = 50;

/// Canonical series ordering key with a legacy fallback for rows that have not
/// been scanned/backfilled yet (fixtures and freshly migrated databases).
///
/// Precomputed keys are `rank|primary|secondary|kind|natural-title`; legacy
/// rows derive the same shape from `series_order` (rank 0 numbered, rank 2
/// unnumbered) and `sort_title`.
pub(crate) const SERIES_ORDER_KEY_SQL: &str = "COALESCE(w.series_sort_key, \
     CASE WHEN w.series_order IS NOT NULL THEN '0|' || printf('%012d', \
       CAST(ROUND(CASE WHEN w.series_order < 0 THEN 0 ELSE w.series_order END * 10000) \
       AS INTEGER)) || '|000000000000|0|' || w.sort_title \
     ELSE '2|000000000000|000000000000|4|' || w.sort_title END)";

/// The `?sort=` orderings of the catalog list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sort {
    /// `works.sort_title`, then id (default; the library grid order).
    Title,
    /// `works.added_at DESC`, then id.
    Added,
    /// `works.updated_at DESC`, then id.
    Updated,
    /// series title, series order, then id.
    Series,
    /// Series index order (`series.sort_title`, `series.id`); internal only —
    /// [`Sort::parse`] never returns it (the public `?sort=` surface is fixed
    /// to the four works orderings).
    SeriesList,
    /// Series index ordered by most recently updated (`series.updated_at DESC`,
    /// `series.id DESC`).
    SeriesUpdated,
    /// Works inside one series: `series_order` (NULLs last), then
    /// `sort_title`, then id. Internal only, used by the series detail page.
    SeriesWorks,
}

impl Sort {
    /// Parses `?sort=`, defaulting to [`Sort::Title`].
    pub(crate) fn parse(raw: Option<&str>) -> Result<Self, ApiError> {
        match raw.map(str::trim).filter(|raw| !raw.is_empty()) {
            None => Ok(Self::Title),
            Some("title") => Ok(Self::Title),
            Some("added") => Ok(Self::Added),
            Some("updated") => Ok(Self::Updated),
            Some("series") => Ok(Self::Series),
            Some(_) => Err(ApiError::BadRequest(
                "sort must be one of: title, added, updated, series",
            )),
        }
    }

    /// Wire spelling.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Added => "added",
            Self::Updated => "updated",
            Self::Series => "series",
            Self::SeriesList => "series_list",
            Self::SeriesUpdated => "series_updated",
            Self::SeriesWorks => "series_works",
        }
    }

    /// The `ORDER BY` clause (always ends with a unique tie-break).
    pub(crate) fn order_by(self) -> String {
        match self {
            Self::Title => "ORDER BY w.sort_title ASC, w.id ASC".to_owned(),
            Self::Added => "ORDER BY w.added_at DESC, w.id DESC".to_owned(),
            Self::Updated => "ORDER BY w.updated_at DESC, w.id DESC".to_owned(),
            Self::Series => {
                format!("ORDER BY COALESCE(s.title, '') ASC, {SERIES_ORDER_KEY_SQL} ASC, w.id ASC")
            }
            Self::SeriesList => "ORDER BY s.sort_title ASC, s.id ASC".to_owned(),
            Self::SeriesUpdated => "ORDER BY s.updated_at DESC, s.id DESC".to_owned(),
            Self::SeriesWorks => {
                format!("ORDER BY {SERIES_ORDER_KEY_SQL} ASC, w.id ASC")
            }
        }
    }
}

/// One bound SQL value used by the keyset predicate.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Bind {
    /// Text sort key.
    Text(String),
    /// Integer sort key.
    Int(i64),
}

/// The position of the last row of a page.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Cursor {
    /// Sort the cursor belongs to.
    pub(crate) sort: Sort,
    /// The last row's sort key values (1 for title/added/updated, 2 for series).
    pub(crate) key: Vec<Value>,
    /// The last row's `works.id`.
    pub(crate) id: String,
}

impl Cursor {
    /// Builds a cursor from the last row's sort key and id.
    pub(crate) fn new(sort: Sort, key: Vec<Value>, id: impl Into<String>) -> Self {
        Self {
            sort,
            key,
            id: id.into(),
        }
    }
}

/// Encodes a cursor as opaque base64url (no padding).
pub(crate) fn encode_cursor(cursor: &Cursor) -> String {
    let value = serde_json::json!({
        "s": cursor.sort.as_str(),
        "k": cursor.key,
        "i": cursor.id,
    });
    URL_SAFE_NO_PAD.encode(value.to_string().as_bytes())
}

/// Decodes and validates a cursor for the requested sort and key arity.
///
/// # Errors
///
/// Returns [`ApiError::BadRequest`] for malformed, foreign-sort or wrong-shape
/// cursors; the message never echoes the cursor value.
pub(crate) fn decode_cursor(
    raw: &str,
    expected_sort: Sort,
    expected_keys: usize,
) -> Result<Cursor, ApiError> {
    if raw.len() > 2048 {
        return Err(ApiError::BadRequest("invalid cursor"));
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(raw.trim())
        .map_err(|_| ApiError::BadRequest("invalid cursor"))?;
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|_| ApiError::BadRequest("invalid cursor"))?;
    let sort = value
        .get("s")
        .and_then(Value::as_str)
        .ok_or(ApiError::BadRequest("invalid cursor"))?;
    if sort != expected_sort.as_str() {
        return Err(ApiError::BadRequest(
            "cursor does not match the requested sort",
        ));
    }
    let key = value
        .get("k")
        .and_then(Value::as_array)
        .ok_or(ApiError::BadRequest("invalid cursor"))?
        .clone();
    if key.len() != expected_keys {
        return Err(ApiError::BadRequest("invalid cursor"));
    }
    let valid_types = match expected_sort {
        Sort::Title | Sort::SeriesList => key.first().is_some_and(Value::is_string),
        Sort::Added | Sort::Updated | Sort::SeriesUpdated => {
            key.first().and_then(Value::as_i64).is_some()
        }
        Sort::Series => {
            key.first().is_some_and(Value::is_string) && key.get(1).is_some_and(Value::is_string)
        }
        Sort::SeriesWorks => key.first().is_some_and(Value::is_string),
    };
    if !valid_types {
        return Err(ApiError::BadRequest("invalid cursor"));
    }
    let id = value
        .get("i")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or(ApiError::BadRequest("invalid cursor"))?;
    Ok(Cursor {
        sort: expected_sort,
        key,
        id: id.to_owned(),
    })
}

/// Number of sort-key columns each ordering uses.
pub(crate) fn key_arity(sort: Sort) -> usize {
    match sort {
        Sort::Title | Sort::Added | Sort::Updated => 1,
        Sort::Series => 2,
        Sort::SeriesList | Sort::SeriesUpdated | Sort::SeriesWorks => 1,
    }
}

/// Renders the keyset predicate (always "strictly after `cursor`") and its
/// binds, in SQL placeholder order.
pub(crate) fn keyset_clause(sort: Sort, cursor: Option<&Cursor>) -> (String, Vec<Bind>) {
    let Some(cursor) = cursor else {
        return (String::new(), Vec::new());
    };
    match sort {
        Sort::Title => {
            let (Some(Value::String(key)), Some(id)) = (cursor.key.first(), Some(&cursor.id))
            else {
                return (String::new(), Vec::new());
            };
            (
                " AND (w.sort_title > ? OR (w.sort_title = ? AND w.id > ?))".to_owned(),
                vec![
                    Bind::Text(key.clone()),
                    Bind::Text(key.clone()),
                    Bind::Text(id.clone()),
                ],
            )
        }
        Sort::Added | Sort::Updated => {
            let (Some(literal), Some(id)) = (cursor.key.first(), Some(&cursor.id)) else {
                return (String::new(), Vec::new());
            };
            let Some(timestamp) = literal.as_i64() else {
                return (String::new(), Vec::new());
            };
            let column = if sort == Sort::Added {
                "w.added_at"
            } else {
                "w.updated_at"
            };
            (
                format!(" AND ({column} < ? OR ({column} = ? AND w.id < ?))"),
                vec![
                    Bind::Int(timestamp),
                    Bind::Int(timestamp),
                    Bind::Text(id.clone()),
                ],
            )
        }
        Sort::Series => {
            let (Some(Value::String(title)), Some(Value::String(key)), Some(id)) =
                (cursor.key.first(), cursor.key.get(1), Some(&cursor.id))
            else {
                return (String::new(), Vec::new());
            };
            (
                format!(
                    " AND (COALESCE(s.title, '') > ? \
                     OR (COALESCE(s.title, '') = ? \
                         AND ({SERIES_ORDER_KEY_SQL} > ? \
                              OR ({SERIES_ORDER_KEY_SQL} = ? AND w.id > ?))))"
                ),
                vec![
                    Bind::Text(title.clone()),
                    Bind::Text(title.clone()),
                    Bind::Text(key.clone()),
                    Bind::Text(key.clone()),
                    Bind::Text(id.clone()),
                ],
            )
        }
        Sort::SeriesList => {
            let (Some(Value::String(sort_title)), Some(id)) =
                (cursor.key.first(), Some(&cursor.id))
            else {
                return (String::new(), Vec::new());
            };
            (
                " AND (s.sort_title > ? OR (s.sort_title = ? AND s.id > ?))".to_owned(),
                vec![
                    Bind::Text(sort_title.clone()),
                    Bind::Text(sort_title.clone()),
                    Bind::Text(id.clone()),
                ],
            )
        }
        Sort::SeriesUpdated => {
            let (Some(literal), Some(id)) = (cursor.key.first(), Some(&cursor.id)) else {
                return (String::new(), Vec::new());
            };
            let Some(timestamp) = literal.as_i64() else {
                return (String::new(), Vec::new());
            };
            (
                " AND (s.updated_at < ? OR (s.updated_at = ? AND s.id < ?))".to_owned(),
                vec![
                    Bind::Int(timestamp),
                    Bind::Int(timestamp),
                    Bind::Text(id.clone()),
                ],
            )
        }
        Sort::SeriesWorks => {
            let (Some(Value::String(key)), Some(id)) = (cursor.key.first(), Some(&cursor.id))
            else {
                return (String::new(), Vec::new());
            };
            (
                format!(
                    " AND ({SERIES_ORDER_KEY_SQL} > ? \
                     OR ({SERIES_ORDER_KEY_SQL} = ? AND w.id > ?))"
                ),
                vec![
                    Bind::Text(key.clone()),
                    Bind::Text(key.clone()),
                    Bind::Text(id.clone()),
                ],
            )
        }
    }
}

/// Applies bind values to a query, preserving placeholder order.
pub(crate) fn apply_binds<'q>(
    mut query: sqlx::query::Query<'q, sqlx::Sqlite, sqlx::sqlite::SqliteArguments>,
    binds: impl IntoIterator<Item = Bind>,
) -> sqlx::query::Query<'q, sqlx::Sqlite, sqlx::sqlite::SqliteArguments> {
    for value in binds {
        query = match value {
            Bind::Text(text) => query.bind(text),
            Bind::Int(number) => query.bind(number),
        };
    }
    query
}

/// Normalizes `?limit=` to `1..=PAGE_LIMIT`.
pub(crate) fn page_limit(raw: Option<i64>) -> i64 {
    raw.unwrap_or(DEFAULT_LIMIT).clamp(1, PAGE_LIMIT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_round_trip_and_validation() {
        let cursor = Cursor::new(Sort::Title, vec![Value::String("frieren".into())], "work-2");
        let encoded = encode_cursor(&cursor);
        let decoded = decode_cursor(&encoded, Sort::Title, 1).expect("cursor decodes");
        assert_eq!(decoded.id, "work-2");
        assert_eq!(decoded.sort, Sort::Title);
        assert_eq!(decoded.key, cursor.key);

        assert!(
            decode_cursor(&encoded, Sort::Added, 1).is_err(),
            "sort mismatch"
        );
        assert!(
            decode_cursor(&encoded, Sort::Series, 2).is_err(),
            "arity mismatch"
        );
        let series_cursor = Cursor::new(
            Sort::SeriesList,
            vec![Value::String("frieren".into())],
            "series-2",
        );
        let encoded_series = encode_cursor(&series_cursor);
        assert!(
            decode_cursor(&encoded_series, Sort::SeriesList, 1).is_ok(),
            "series list cursors round-trip"
        );
        assert!(decode_cursor("not base64!!", Sort::Title, 1).is_err());
        assert!(decode_cursor(&"A".repeat(4096), Sort::Title, 1).is_err());
    }

    #[test]
    fn keyset_clauses_strictly_advance() {
        let title = Cursor::new(Sort::Title, vec![Value::String("b".into())], "w2");
        let (clause, binds) = keyset_clause(Sort::Title, Some(&title));
        assert!(clause.contains("w.sort_title > ?"));
        assert_eq!(binds.len(), 3);

        let added = Cursor::new(Sort::Added, vec![Value::from(10_i64)], "w2");
        let (clause, binds) = keyset_clause(Sort::Added, Some(&added));
        assert!(clause.contains("w.added_at < ?"));
        assert_eq!(binds.len(), 3);

        let series = Cursor::new(
            Sort::Series,
            vec![
                Value::String("frieren".into()),
                Value::String("0|key".into()),
            ],
            "w2",
        );
        let (clause, binds) = keyset_clause(Sort::Series, Some(&series));
        assert!(clause.contains("w.series_sort_key"));
        assert_eq!(binds.len(), 5);

        let series_list = Cursor::new(
            Sort::SeriesList,
            vec![Value::String("the lantern sea cycle".into())],
            "series-1",
        );
        let (clause, binds) = keyset_clause(Sort::SeriesList, Some(&series_list));
        assert!(clause.contains("s.sort_title > ?"));
        assert_eq!(binds.len(), 3);

        let series_works =
            Cursor::new(Sort::SeriesWorks, vec![Value::String("0|key".into())], "w1");
        let (clause, binds) = keyset_clause(Sort::SeriesWorks, Some(&series_works));
        assert!(clause.contains("w.series_sort_key"));
        assert_eq!(binds.len(), 3);
        assert_eq!(key_arity(Sort::SeriesList), 1);
        assert_eq!(key_arity(Sort::SeriesWorks), 1);

        assert_eq!(
            keyset_clause(Sort::Title, None),
            (String::new(), Vec::new())
        );
    }

    #[test]
    fn limits_and_sorts_are_normalized() {
        assert_eq!(page_limit(None), DEFAULT_LIMIT);
        assert_eq!(page_limit(Some(0)), 1);
        assert_eq!(page_limit(Some(-5)), 1);
        assert_eq!(page_limit(Some(501)), PAGE_LIMIT);
        assert_eq!(Sort::parse(None).expect("default"), Sort::Title);
        assert_eq!(Sort::parse(Some("series")).expect("series"), Sort::Series);
        assert!(Sort::parse(Some("author")).is_err());
        // The series-page orderings are internal cursors, never `?sort=` values.
        assert!(Sort::parse(Some("series_list")).is_err());
        assert!(Sort::parse(Some("series_works")).is_err());
        assert_eq!(Sort::SeriesList.as_str(), "series_list");
        assert_eq!(Sort::SeriesWorks.as_str(), "series_works");
    }
}
