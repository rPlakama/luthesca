use super::*;

/// In-memory `series` table matching `migrations_library/0001_init.sql`.
async fn series_pool() -> SqlitePool {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .expect("in-memory sqlite");
    sqlx::query(
        "CREATE TABLE series (id TEXT PRIMARY KEY, library_id TEXT NOT NULL, \
         title TEXT NOT NULL, sort_title TEXT NOT NULL, author TEXT, summary TEXT, \
         cover_id TEXT, updated_at INTEGER NOT NULL)",
    )
    .execute(&pool)
    .await
    .expect("create series table");
    pool
}

#[tokio::test]
async fn ensure_series_creates_then_backfills_only_null_columns() {
    let pool = series_pool().await;
    let id = ensure_series(
        &pool,
        "lib",
        "The Boxer",
        1,
        Some("Ada Lovelace"),
        Some("A summary"),
        Some("cover-hash"),
    )
    .await
    .expect("create series");
    let row = sqlx::query("SELECT author, summary, cover_id, sort_title FROM series WHERE id = ?1")
        .bind(&id)
        .fetch_one(&pool)
        .await
        .expect("load created series");
    assert_eq!(
        row.get::<Option<String>, _>("author").as_deref(),
        Some("Ada Lovelace")
    );
    assert_eq!(
        row.get::<Option<String>, _>("summary").as_deref(),
        Some("A summary")
    );
    assert_eq!(
        row.get::<Option<String>, _>("cover_id").as_deref(),
        Some("cover-hash")
    );
    assert_eq!(row.get::<String, _>("sort_title"), "boxer");

    let same = ensure_series(
        &pool,
        "lib",
        "The Boxer",
        2,
        Some("Other Writer"),
        None,
        None,
    )
    .await
    .expect("reuse series");
    assert_eq!(id, same);
    let row = sqlx::query("SELECT author, summary, cover_id FROM series WHERE id = ?1")
        .bind(&id)
        .fetch_one(&pool)
        .await
        .expect("reload series");
    assert_eq!(
        row.get::<Option<String>, _>("author").as_deref(),
        Some("Ada Lovelace")
    );
    assert_eq!(
        row.get::<Option<String>, _>("summary").as_deref(),
        Some("A summary")
    );
    assert_eq!(
        row.get::<Option<String>, _>("cover_id").as_deref(),
        Some("cover-hash")
    );
}

#[tokio::test]
async fn ensure_series_fills_columns_that_are_still_null() {
    let pool = series_pool().await;
    let id = ensure_series(&pool, "lib", "Vagabond", 1, None, None, None)
        .await
        .expect("create bare series");
    let row = sqlx::query("SELECT author FROM series WHERE id = ?1")
        .bind(&id)
        .fetch_one(&pool)
        .await
        .expect("load series");
    assert_eq!(row.get::<Option<String>, _>("author"), None);

    ensure_series(
        &pool,
        "lib",
        "Vagabond",
        2,
        Some("Takehiko Inoue"),
        Some("Miyamoto Musashi"),
        None,
    )
    .await
    .expect("enrich series");
    let row = sqlx::query("SELECT author, summary FROM series WHERE id = ?1")
        .bind(&id)
        .fetch_one(&pool)
        .await
        .expect("reload series");
    assert_eq!(
        row.get::<Option<String>, _>("author").as_deref(),
        Some("Takehiko Inoue")
    );
    assert_eq!(
        row.get::<Option<String>, _>("summary").as_deref(),
        Some("Miyamoto Musashi")
    );
}
