//! Unit tests for the series browse API helpers (`series.rs`).

use super::*;

#[test]
fn summary_lists_are_split_sorted_and_deduped() {
    assert_eq!(
        split_summary_list(Some("novel,manga,novel".to_owned())),
        vec!["manga".to_owned(), "novel".to_owned()]
    );
    assert_eq!(
        split_summary_list(Some("cbz, cbr,".to_owned())),
        vec!["cbr".to_owned(), "cbz".to_owned()]
    );
    assert!(split_summary_list(None).is_empty());
    assert!(split_summary_list(Some(String::new())).is_empty());
}

#[test]
fn cover_urls_require_a_cover_work() {
    assert_eq!(series_cover_url(None, None), None);
    assert_eq!(
        series_cover_url(Some("w1"), Some("hash")),
        Some("/api/v1/works/w1/cover?size=thumb&v=hash".to_owned())
    );
    assert_eq!(
        series_cover_url(Some("w1"), None),
        Some("/api/v1/works/w1/cover?size=thumb".to_owned())
    );
    // A series-level cover id always wins and carries its version.
    assert_eq!(
        resolved_series_cover_url_versioned(
            "s1",
            Some("series-cover"),
            Some("w1"),
            Some("work-cover")
        ),
        Some("/api/v1/series/s1/cover?size=thumb&v=series-cover".to_owned())
    );
    assert_eq!(
        resolved_series_cover_url_versioned("s1", None, Some("w1"), Some("work-cover")),
        Some("/api/v1/works/w1/cover?size=thumb&v=work-cover".to_owned())
    );
    assert_eq!(
        resolved_series_cover_url("s1", None, Some("w1")),
        Some("/api/v1/works/w1/cover?size=thumb".to_owned()),
        "the 3-argument compatibility wrapper keeps the unversioned fallback"
    );
}

#[test]
fn projection_repeats_the_library_set_once_per_subquery() {
    let sql = series_select(3);
    assert_eq!(sql.matches("w.library_id IN (?,?,?)").count(), 5);
    assert!(sql.contains("AS cover_work_id"));
    assert!(sql.contains("AS cover_work_cover_id"));
    assert!(sql.contains("AS media_types"));
    assert!(sql.contains("AS formats"));
}

#[test]
fn invalid_cursors_are_rejected_for_each_page_kind() {
    assert!(decode_page_cursor(Some("not-a-cursor"), Sort::SeriesList).is_err());
    assert!(decode_page_cursor(Some(""), Sort::SeriesList).is_ok());
    let list_cursor = encode_cursor(&Cursor::new(
        Sort::SeriesList,
        vec![Value::String("a".into())],
        "s1",
    ));
    assert!(
        decode_page_cursor(Some(&list_cursor), Sort::SeriesWorks).is_err(),
        "a series-index cursor cannot page a works list"
    );
}

#[tokio::test]
async fn series_search_and_ordering_indexes_migrate() {
    use crate::db::{Databases, DbPaths};
    use sqlx::Row;

    let dir = tempfile::tempdir().expect("temp data dir");
    let db = Databases::open(DbPaths::under(dir.path()))
        .await
        .expect("open migrated databases");
    for index in [
        "idx_works_added_id",
        "idx_works_lib_added_id",
        "idx_works_updated_id",
        "idx_works_lib_sort_title_id",
        "idx_series_updated_id",
        "idx_series_sort_title_id",
        "idx_collection_items_work",
    ] {
        let count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = ?1",
        )
        .bind(index)
        .fetch_one(&db.library_read)
        .await
        .expect("index lookup");
        assert_eq!(count, 1, "missing migration index {index}");
    }

    sqlx::query(
        "INSERT INTO series_search (series_id, library_id, title, author) \
         VALUES ('s-1', 'lib-1', 'Frieren', 'Kanehito Yamada')",
    )
    .execute(&db.library_write)
    .await
    .expect("insert series FTS row");
    let hits: i64 =
        sqlx::query("SELECT COUNT(*) AS hits FROM series_search WHERE series_search MATCH 'frie*'")
            .fetch_one(&db.search)
            .await
            .expect("series FTS query")
            .get("hits");
    assert_eq!(hits, 1, "the series FTS5 table must be queryable");
}
