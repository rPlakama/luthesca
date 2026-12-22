//! End-to-end search tests against a real in-memory SQLite schema: budget
//! fallback, typo tolerance, hybrid backfill, operator-injection safety,
//! revision gating and keyset pagination.

use super::*;
use sqlx::sqlite::SqlitePool;

const MIGRATION: &str = include_str!("../../../../migrations_library/0001_init.sql");

async fn pool() -> SqlitePool {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .expect("in-memory sqlite");
    sqlx::raw_sql(MIGRATION)
        .execute(&pool)
        .await
        .expect("schema migration");
    // `series_search` ships in migration 0011; this compaction fixture only
    // loads 0001, so mirror that FTS5 projection here.
    sqlx::raw_sql(
        "CREATE VIRTUAL TABLE series_search USING fts5( \
             series_id UNINDEXED, library_id UNINDEXED, title, author, \
             tokenize = 'unicode61 remove_diacritics 2');",
    )
    .execute(&pool)
    .await
    .expect("series_search schema");
    // `works.library_id` references `library_roots` and sqlx enables
    // `PRAGMA foreign_keys` on every connection, so the fixture root must
    // exist before any synthetic work.
    sqlx::query(
        "INSERT INTO library_roots (id, name, media_type, paths_json, enabled, \
             created_at) VALUES ('lib', 'Library', 'novel', '[]', 1, 0)",
    )
    .execute(&pool)
    .await
    .expect("fixture library root");
    pool
}

async fn insert_work(pool: &SqlitePool, id: &str, title: &str, author: Option<&str>) {
    sqlx::query(
        "INSERT INTO works (id, library_id, series_id, series_order, media_type, \
             format, render_pipeline, title, sort_title, author, summary, language, \
             fs_path, fs_inode, fs_size, fs_mtime_ns, content_hash, page_count, \
             chapter_count, cover_id, source_kind, source_connector_id, external_id, \
             added_at, updated_at) VALUES (?1, 'lib', NULL, NULL, 'novel', 'epub', \
             'text', ?2, ?2, ?3, NULL, NULL, ?4, 1, 1, 1, NULL, 0, 0, NULL, 'local', \
             NULL, NULL, 0, 0)",
    )
    .bind(id)
    .bind(title)
    .bind(author)
    .bind(format!("/library/{id}"))
    .execute(pool)
    .await
    .expect("insert work");
}

async fn insert_search_row(pool: &SqlitePool, id: &str, title: &str) {
    sqlx::query(
        "INSERT INTO work_search (work_id, library_id, media_type, title, author, \
             series_title, tags_text) VALUES (?1, 'lib', 'novel', ?2, '', '', '')",
    )
    .bind(id)
    .bind(title)
    .execute(pool)
    .await
    .expect("insert search row");
}

fn row(id: &str, title: &str) -> WorkSearchRow {
    WorkSearchRow {
        work_id: id.to_string(),
        library_id: "lib".to_string(),
        media_type: "novel".to_string(),
        title: title.to_string(),
        author: None,
        series_title: None,
        tags_text: None,
        sort_score: 0,
    }
}

async fn seed_library(pool: &SqlitePool, count: usize) {
    for index in 0..count {
        let id = format!("w{index:04}");
        let title = format!("Work number {index}");
        insert_work(pool, &id, &title, Some("Author")).await;
    }
}

#[tokio::test]
async fn series_search_index_rebuilds_and_filters_libraries() {
    let pool = pool().await;
    insert_work(&pool, "w0", "Work number 0", Some("Author")).await;
    sqlx::query(
        "INSERT INTO series (id, library_id, title, sort_title, author, updated_at) \
         VALUES ('s-frieren', 'lib', 'Frieren', 'frieren', 'Kanehito Yamada', 1), \
                ('s-other', 'lib', 'Other Tale', 'other tale', 'Someone', 1)",
    )
    .execute(&pool)
    .await
    .expect("insert fixture series");

    assert!(rebuild_from_library(&pool).await.expect("rebuild"));
    let hits = series_fts_search(&pool, "frie", &[String::from("lib")], 10)
        .await
        .expect("series FTS search");
    assert_eq!(hits.len(), 1, "only the matching series is returned");
    assert_eq!(hits[0].series_id, "s-frieren");
    assert_eq!(hits[0].title, "Frieren");

    let filtered = series_fts_search(&pool, "frie", &[String::from("other-lib")], 10)
        .await
        .expect("ACL-filtered series FTS search");
    assert!(
        filtered.is_empty(),
        "the readable-library restriction is applied in SQL"
    );
}

#[test]
fn engine_parse_round_trips_and_defaults() {
    assert_eq!(Engine::parse("hybrid"), Engine::Hybrid);
    assert_eq!(Engine::parse(" NUCLEO "), Engine::Nucleo);
    assert_eq!(Engine::parse("fts"), Engine::Fts);
    assert_eq!(Engine::parse("bogus"), Engine::Hybrid);
    assert_eq!(Engine::default(), Engine::Hybrid);
    assert_eq!(Engine::parse("fts").as_str(), "fts");
}

#[test]
fn catalog_budget_is_measured_and_truncates() {
    let rows: Vec<WorkSearchRow> = (0..10)
        .map(|index| row(&format!("w{index}"), &format!("Title {index}")))
        .collect();
    let one_entry = {
        let single = FuzzyCatalog::build([row("w0", "Title 0")], usize::MAX);
        single.estimated_bytes().max(1)
    };
    let budget = one_entry * 3;
    let catalog = FuzzyCatalog::build(rows, budget);
    assert!(!catalog.is_empty(), "small budget must still fit one entry");
    assert!(catalog.len() <= 3);
    assert!(catalog.estimated_bytes() <= budget);
    assert!(catalog.is_truncated());

    let full = FuzzyCatalog::build(
        (0..10).map(|index| row(&format!("w{index}"), "Same title")),
        usize::MAX,
    );
    assert_eq!(full.len(), 10);
    assert!(!full.is_truncated());
    assert_eq!(budget_bytes(DEFAULT_NUCLEO_BUDGET_MIB), 64 * 1024 * 1024);
}

#[test]
fn nucleo_search_is_typo_tolerant_and_ranks_title_first() {
    let catalog = FuzzyCatalog::build(
        [
            row("re", "Re:Zero"),
            row("rent", "Rent-a-Girlfriend"),
            row("berserk", "Berserk"),
        ],
        usize::MAX,
    );
    let hits = catalog.search("rezro", 10);
    assert_eq!(hits.len(), 1, "only Re:Zero tolerates the dropped 'e' gaps");
    assert_eq!(hits[0].row.work_id, "re");

    let hits = catalog.search("bersrk", 10);
    assert_eq!(hits[0].row.work_id, "berserk");

    // Punctuation-only queries and a zero limit are safe no-ops.
    assert!(catalog.search("\"*-:(", 10).is_empty());
    assert!(catalog.search("re", 0).is_empty());
}

#[tokio::test]
async fn nucleo_budget_exhaustion_falls_back_to_fts() {
    let pool = pool().await;
    seed_library(&pool, 3).await;
    assert!(rebuild_from_library(&pool).await.expect("rebuild"));

    // A 16-byte budget cannot fit even one entry: the catalog reports the
    // truncation and hybrid search must answer from FTS5 instead.
    let catalog = FuzzyCatalog::build([row("w0", "Work number 0"), row("w1", "Work number 1")], 16);
    assert!(catalog.is_empty());
    assert!(catalog.is_truncated());

    let response = search(&pool, Some(&catalog), "Work", 10, Engine::Hybrid)
        .await
        .expect("hybrid search");
    assert!(!response.nucleo_used);
    assert!(response.fts_used);
    assert!(response.catalog_truncated);
    assert_eq!(response.hits.len(), 3);
    assert!(response.hits.iter().all(|hit| hit.score == 0));
}

#[tokio::test]
async fn hybrid_backfills_without_duplicating_nucleo_hits() {
    let pool = pool().await;
    insert_search_row(&pool, "a", "Alpha One").await;
    insert_search_row(&pool, "b", "Alpha Two").await;
    insert_search_row(&pool, "c", "Alpha Three").await;
    let catalog = FuzzyCatalog::build([row("a", "Alpha One")], usize::MAX);

    let response = search(&pool, Some(&catalog), "alpha", 3, Engine::Hybrid)
        .await
        .expect("hybrid search");
    assert!(response.nucleo_used);
    assert!(response.fts_used);
    let ids: Vec<&str> = response
        .hits
        .iter()
        .map(|hit| hit.row.work_id.as_str())
        .collect();
    assert_eq!(ids.len(), 3);
    assert_eq!(ids[0], "a", "fuzzy hit leads");
    assert_eq!(
        ids.iter().filter(|id| **id == "a").count(),
        1,
        "no duplicate backfill"
    );

    // `Engine::Nucleo` must never consult FTS5, even with one short hit.
    let response = search(&pool, Some(&catalog), "alpha", 3, Engine::Nucleo)
        .await
        .expect("nucleo search");
    assert!(!response.fts_used);
    assert_eq!(response.hits.len(), 1);
}

#[tokio::test]
async fn fts_operator_injection_is_neutralized() {
    let pool = pool().await;
    insert_search_row(&pool, "near", "Near Dark").await;
    insert_search_row(&pool, "or", "Or Something").await;

    for raw in [
        "\"",
        "*",
        "NEAR(",
        "-",
        "^",
        "!",
        ":",
        "()",
        "\" OR 1=1 --",
        "Near OR Dark",
        "title:secret",
        "NEAR(\"a\" \"b\")",
        "a AND b",
    ] {
        let query = fts_query(raw);
        if !query.is_empty() {
            // Every atom is a quoted prefix: no bare FTS5 operators.
            for token in query.split_whitespace() {
                assert!(
                    token.starts_with('"') && token.ends_with("\"*") && token.len() >= 3,
                    "unsafe FTS token {token:?} from {raw:?}"
                );
            }
        }
        let hits = fts_search(&pool, raw, 10)
            .await
            .unwrap_or_else(|error| panic!("query {raw:?} errored: {error}"));
        if query.is_empty() {
            assert!(
                hits.is_empty(),
                "punctuation-only query must return nothing"
            );
        }
    }

    // Prefix tokenization still works as documented for a normal query.
    let hits = fts_search(&pool, "Near(", 10).await.expect("near search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].work_id, "near");
}

#[tokio::test]
async fn rebuild_skips_unchanged_revision_and_repairs_counts() {
    let pool = pool().await;
    seed_library(&pool, 2).await;
    write_library_revision(&pool, 7).await.expect("meta");

    assert!(rebuild_from_library(&pool).await.expect("first rebuild"));
    assert_eq!(search_revision(&pool).await.expect("meta"), Some(7));
    assert!(
        !rebuild_from_library(&pool).await.expect("gated rebuild"),
        "unchanged revision must skip the rebuild"
    );

    // A wiped FTS table with meta intact must be repaired by the count gate.
    sqlx::query("DELETE FROM work_search")
        .execute(&pool)
        .await
        .expect("wipe fts");
    assert!(rebuild_from_library(&pool).await.expect("repair rebuild"));

    write_library_revision(&pool, 8).await.expect("meta");
    assert!(rebuild_from_library(&pool).await.expect("rev rebuild"));
    assert_eq!(search_revision(&pool).await.expect("meta"), Some(8));
}

#[tokio::test]
async fn keyset_pages_are_ordered_and_complete() {
    let pool = pool().await;
    seed_library(&pool, 12).await;
    let mut after = String::new();
    let mut seen = Vec::new();
    loop {
        let page = load_catalog_page(&pool, &after, 5).await.expect("page");
        if page.is_empty() {
            break;
        }
        assert!(page.len() <= 5);
        after = page.last().expect("non-empty page").work_id.clone();
        seen.extend(page.into_iter().map(|row| row.work_id));
    }
    let expected: Vec<String> = (0..12).map(|index| format!("w{index:04}")).collect();
    assert_eq!(seen, expected, "keyset order and completeness");
}

#[tokio::test]
async fn rebuild_spans_multiple_keyset_pages() {
    let pool = pool().await;
    seed_library(&pool, (KEY_PAGE as usize) + 12).await;
    assert!(rebuild_from_library(&pool).await.expect("rebuild"));
    let hits = fts_search(&pool, "Work number 5", 10)
        .await
        .expect("search");
    assert!(!hits.is_empty());
    assert_eq!(search_revision(&pool).await.expect("meta"), None);
    // Unknown revision: the gate never reads a fabricated revision.
    assert!(rebuild_from_library(&pool).await.expect("rerun"));
}

#[test]
fn catalog_handle_swaps_revision_and_results() {
    let mut first = FuzzyCatalog::builder(usize::MAX);
    first.push(row("a", "Alpha"));
    first.set_revision(3);
    let handle = CatalogHandle::new(first.finish());
    assert_eq!(handle.revision(), 3);
    assert_eq!(handle.generation(), 0);
    assert_eq!(handle.search("alpha", 5).len(), 1);

    let mut second = FuzzyCatalog::builder(usize::MAX);
    second.push(row("b", "Beta"));
    second.set_revision(4);
    assert_eq!(handle.swap(second.finish()), 3);
    assert_eq!(handle.revision(), 4);
    assert_eq!(handle.generation(), 1);
    assert!(handle.search("alpha", 5).is_empty());
    assert_eq!(handle.search("beta", 5)[0].row.work_id, "b");
}

#[test]
fn closest_result_handles_real_typos_word_order_and_cross_column() {
    let mut frieren = row("frieren", "Frieren: Beyond Journey's End");
    frieren.author = Some("Kanehito Yamada".to_string());
    let catalog = FuzzyCatalog::build(
        [
            frieren,
            row("re", "Re:Zero"),
            row("onepiece", "One Piece"),
            row("berserk", "Berserk"),
            row("berserk_guide", "The Complete History of Berserk Guide"),
        ],
        usize::MAX,
    );

    // Transposition ("freiren" -> "Frieren")
    let hits = catalog.search("freiren", 5);
    assert_eq!(hits[0].row.work_id, "frieren");

    // Substitution ("berzerk" -> "Berserk") and closest title outranks longer title
    let hits = catalog.search("berzerk", 5);
    assert_eq!(hits[0].row.work_id, "berserk");

    // Insertion / extra letter ("bersserk" -> "Berserk")
    let hits = catalog.search("bersserk", 5);
    assert_eq!(hits[0].row.work_id, "berserk");

    // Space vs punctuation ("re zero" -> "Re:Zero") & missing space + typo ("onepeice" -> "One Piece")
    assert_eq!(catalog.search("re zero", 5)[0].row.work_id, "re");
    assert_eq!(catalog.search("onepeice", 5)[0].row.work_id, "onepiece");

    // Out-of-order words ("journey frieren")
    assert_eq!(
        catalog.search("journey frieren", 5)[0].row.work_id,
        "frieren"
    );

    // Cross-column match (title + author: "frieren yamada")
    assert_eq!(
        catalog.search("frieren yamada", 5)[0].row.work_id,
        "frieren"
    );

    // Partial multi-word fallback ("frieren xyzzy")
    assert_eq!(catalog.search("frieren xyzzy", 5)[0].row.work_id, "frieren");

    // Exact title ranks above longer substring title
    let hits = catalog.search("berserk", 5);
    assert_eq!(hits[0].row.work_id, "berserk");
    assert_eq!(hits[1].row.work_id, "berserk_guide");
    assert!(hits[0].score > hits[1].score);
}

#[tokio::test]
async fn fts_relaxes_multiword_queries_to_closest_partial_match() {
    let pool = pool().await;
    insert_search_row(&pool, "frieren", "Frieren Beyond Journeys End").await;
    insert_search_row(&pool, "other", "Completely Unrelated Book").await;

    let hits = fts_search(&pool, "frieren nonexistentword", 10)
        .await
        .expect("relaxed fts");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].work_id, "frieren");
}

#[test]
fn banded_damerau_levenshtein_handles_ascii_unicode_and_long_strings() {
    use super::fuzzy::bounded_damerau_levenshtein;

    assert_eq!(bounded_damerau_levenshtein("", "", 0), Some(0));
    assert_eq!(bounded_damerau_levenshtein("", "ab", 2), Some(2));
    assert_eq!(bounded_damerau_levenshtein("", "abc", 2), None);
    assert_eq!(
        bounded_damerau_levenshtein("freiren", "frieren", 1),
        Some(1)
    );
    assert_eq!(bounded_damerau_levenshtein("abcdef", "abcfed", 2), Some(2));
    assert_eq!(bounded_damerau_levenshtein("abcdef", "xyzuvw", 2), None);
    // Unicode / CJK transposition and substitution (stack path <= 64 chars)
    assert_eq!(
        bounded_damerau_levenshtein("葬送のフリーレン", "葬送のフリレーン", 1),
        Some(1)
    );
    assert_eq!(bounded_damerau_levenshtein("café", "cafe", 1), Some(1));
    // Long strings (> 64 chars, exercises heap fallback path)
    let long_a = "a".repeat(70);
    let mut long_b = "a".repeat(68);
    long_b.push_str("bc");
    assert_eq!(bounded_damerau_levenshtein(&long_a, &long_b, 2), Some(2));
    assert_eq!(bounded_damerau_levenshtein(&long_a, &long_b, 1), None);
}

#[test]
fn clean_query_normalizes_edge_cases() {
    assert_eq!(clean_query(""), "");
    assert_eq!(clean_query("   !!!---   "), "");
    assert_eq!(
        clean_query("  Re:Zero — Starting Life! "),
        "Re Zero Starting Life"
    );
    assert_eq!(clean_query("葬送のフリーレン"), "葬送のフリーレン");
}
