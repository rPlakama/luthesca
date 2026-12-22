//! Helper routines for the background scan pipeline (`B3`, `B10`, `B11`).
//!
//! Kept in a dedicated submodule so `scan.rs` stays comfortably below the
//! 800-LOC modularity ceiling.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use sqlx::Row;
use sqlx::sqlite::SqlitePool;

use super::super::write::{CatalogSnapshot, LibraryRow};
use super::{RootOwner, root_owner_for};
use crate::scanner::fallbacks;
use crate::scanner::series_order::{self, SeriesOrderInput, SeriesOrderSource};

/// An existing catalogued sibling loaded from SQLite so incremental scans
/// preserve the §5.1 folder-majority series title for newly added untagged files.
#[derive(Debug)]
pub(super) struct SiblingSeries {
    pub library_id: String,
    pub path: PathBuf,
    pub library_root: PathBuf,
    pub media_type: String,
    pub series_title: Option<String>,
}

/// Current EPUB TOC chapter-grouping schema version persisted in `meta`.
const EPUB_TOC_SCHEMA_REV: &str = "2";

/// Current explicit-`cNNN(.M)` series-order backfill revision persisted in `meta`.
const SERIES_ORDER_SCHEMA_REV: &str = "2";

/// Returns true when existing EPUBs need a one-time re-inspect to rebuild
/// TOC-grouped chapter rows after a parser upgrade.
pub(super) async fn needs_epub_reparse(pool: &SqlitePool) -> bool {
    sqlx::query_scalar::<_, String>("SELECT value FROM meta WHERE key = 'epub_toc_schema_rev'")
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .as_deref()
        != Some(EPUB_TOC_SCHEMA_REV)
}

pub(super) fn is_epub_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("epub"))
}

/// Clears stale cached chapter HTML and marks the one-time EPUB re-inspect done.
pub(super) async fn finish_epub_reparse(
    scan_write: &SqlitePool,
    media: &SqlitePool,
    full_scan: bool,
) {
    if let Err(error) = sqlx::query("DELETE FROM chapter_cache")
        .execute(media)
        .await
    {
        tracing::warn!(%error, "failed to clear chapter_cache during EPUB reparse");
    }
    if full_scan
        && let Err(error) = sqlx::query(
            "INSERT INTO meta (key, value) VALUES ('epub_toc_schema_rev', ?1) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(EPUB_TOC_SCHEMA_REV)
        .execute(scan_write)
        .await
    {
        tracing::warn!(%error, "failed to record the EPUB TOC schema revision");
    }
}

/// Returns true when existing series works need the one-time ordering backfill.
pub(super) async fn needs_series_order_backfill(pool: &SqlitePool) -> bool {
    sqlx::query_scalar::<_, String>("SELECT value FROM meta WHERE key = 'series_order_schema_rev'")
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .as_deref()
        != Some(SERIES_ORDER_SCHEMA_REV)
}

/// Backfills structured series-position evidence and canonical sort keys for
/// existing series works without touching files.
///
/// Unchanged files are skipped by the scan stat gate, so parser/schema
/// improvements alone would leave old `series_order` values and NULL sort keys
/// in place. This pass reads only stored title/path/order columns and rewrites
/// every series row so ordering queries can rely on `series_sort_key`.
pub(super) async fn backfill_series_orders(pool: &SqlitePool) -> Result<(), sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, media_type, title, fs_path, series_order FROM works \
         WHERE series_id IS NOT NULL AND media_type IN ('manga', 'novel')",
    )
    .fetch_all(pool)
    .await?;
    let mut updates = Vec::with_capacity(rows.len());
    for row in rows {
        let id: String = row.try_get("id")?;
        let media_type: String = row.try_get("media_type")?;
        let title: String = row.try_get("title")?;
        let fs_path: String = row.try_get("fs_path")?;
        let current: Option<f64> = row.try_get("series_order")?;
        let resolved = series_order::resolve_legacy_order(&media_type, &title, &fs_path, current);
        updates.push((
            id,
            resolved.order,
            resolved.volume,
            resolved.chapter,
            resolved.sub,
            resolved.kind_str().to_owned(),
            resolved.source_str().map(str::to_owned),
            resolved.sort_key,
        ));
    }
    let mut transaction = pool.begin().await?;
    for (id, order, volume, chapter, sub, kind, source, sort_key) in updates {
        sqlx::query(
            "UPDATE works SET series_order = ?1, series_volume = ?2, series_chapter = ?3, \
             series_sub = ?4, series_kind = ?5, series_order_source = ?6, \
             series_sort_key = ?7 WHERE id = ?8",
        )
        .bind(order)
        .bind(volume)
        .bind(chapter)
        .bind(sub)
        .bind(kind)
        .bind(source)
        .bind(sort_key)
        .bind(id)
        .execute(&mut *transaction)
        .await?;
    }
    sqlx::query(
        "INSERT INTO meta (key, value) VALUES ('series_order_schema_rev', ?1) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )
    .bind(SERIES_ORDER_SCHEMA_REV)
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok(())
}

/// Canonicalizes configured root paths on the blocking pool (filesystem
/// metadata must never stall the async runtime). Missing/unreadable roots are
/// logged and skipped.
pub(super) async fn canonicalize_roots(paths: &[PathBuf]) -> Vec<PathBuf> {
    let owned = paths.to_vec();
    tokio::task::spawn_blocking(move || {
        owned
            .into_iter()
            .filter_map(|path| match std::fs::canonicalize(&path) {
                Ok(canonical) => Some(canonical),
                Err(error) => {
                    tracing::warn!(
                        %error,
                        root = %path.display(),
                        "library root cannot be canonicalized; it will be skipped"
                    );
                    None
                }
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

/// Canonicalizes every configured path across **all** enabled libraries so
/// single-library scans still recognize nested child libraries (`B3`).
///
/// When `target_library_id` is `Some(id)`, the targeted library's roots are
/// inserted first so an explicit single-library re-home wins an exact-path tie,
/// while strictly deeper nested child roots still keep ownership of their
/// subtrees.
pub(super) async fn build_all_owners(
    all_libraries: &[LibraryRow],
    target_library_id: Option<&str>,
) -> HashMap<PathBuf, RootOwner> {
    let mut owners = HashMap::new();
    let ordered = all_libraries
        .iter()
        .filter(|lib| target_library_id.is_some_and(|id| lib.id == id))
        .chain(
            all_libraries
                .iter()
                .filter(|lib| !target_library_id.is_some_and(|id| lib.id == id)),
        );
    for library in ordered {
        for canonical in canonicalize_roots(&library.paths).await {
            owners
                .entry(canonical)
                .or_insert_with(|| (library.id.clone(), library.media_type.clone()));
        }
    }
    owners
}

/// Counts existing catalogued works per canonical root path rather than using
/// the whole-library count for every root (`B11`).
pub(super) fn count_root_baselines(
    snapshot: &CatalogSnapshot,
    target_roots: &[PathBuf],
    all_owners: &HashMap<PathBuf, RootOwner>,
) -> Vec<(PathBuf, u64)> {
    let mut counts: HashMap<PathBuf, u64> = target_roots
        .iter()
        .map(|root| (root.clone(), 0_u64))
        .collect();
    for (path, work) in snapshot.entries() {
        let Some(deepest) = deepest_root_for(all_owners, path) else {
            continue;
        };
        if let Some((owner_id, _)) = all_owners.get(deepest)
            && owner_id == &work.library_id
            && let Some(count) = counts.get_mut(deepest)
        {
            *count = count.saturating_add(1);
        }
    }
    target_roots
        .iter()
        .map(|root| (root.clone(), counts.get(root).copied().unwrap_or(0)))
        .collect()
}

fn deepest_root_for<'a>(
    owners: &'a HashMap<PathBuf, RootOwner>,
    path: &Path,
) -> Option<&'a PathBuf> {
    owners
        .keys()
        .filter(|root| path.starts_with(root))
        .max_by_key(|root| root.as_os_str().len())
}

/// Loads already-catalogued siblings for folders touched by changed untagged
/// works so incremental scans keep the §5.1 folder majority intact (`B10`).
pub(super) async fn load_folder_siblings(
    pool: &SqlitePool,
    prepared: &[super::PreparedFile],
) -> Vec<SiblingSeries> {
    let mut folders: HashMap<(&str, PathBuf), &Path> = HashMap::new();
    let mut changed_paths: HashSet<&Path> = HashSet::with_capacity(prepared.len());
    for work in prepared {
        changed_paths.insert(&work.path);
        if work.inspected.series_title.is_some() {
            continue;
        }
        if let Some(folder) = fallbacks::folder_component(&work.path, &work.root) {
            folders
                .entry((&work.library_id, work.root.join(folder)))
                .or_insert(&work.root);
        }
    }
    if folders.is_empty() {
        return Vec::new();
    }
    let mut siblings = Vec::new();
    for ((library_id, folder_dir), library_root) in folders {
        let mut prefix = folder_dir.to_string_lossy().into_owned();
        if !prefix.ends_with('/') {
            prefix.push('/');
        }
        let like_pattern = format!("{}%", escape_like(&prefix));
        let rows = match sqlx::query(
            "SELECT w.fs_path, w.media_type, s.title AS series_title \
             FROM works w LEFT JOIN series s ON s.id = w.series_id \
             WHERE w.library_id = ?1 AND w.fs_path LIKE ?2 ESCAPE '\\'",
        )
        .bind(library_id)
        .bind(&like_pattern)
        .fetch_all(pool)
        .await
        {
            Ok(rows) => rows,
            Err(error) => {
                tracing::warn!(%error, library_id, "failed to load sibling series hints");
                continue;
            }
        };
        for row in rows {
            let Ok(fs_path) = row.try_get::<String, _>("fs_path") else {
                continue;
            };
            let path = PathBuf::from(fs_path);
            if changed_paths.contains(path.as_path()) {
                continue;
            }
            let Ok(media_type) = row.try_get::<String, _>("media_type") else {
                continue;
            };
            let series_title: Option<String> = row.try_get("series_title").ok().flatten();
            siblings.push(SiblingSeries {
                library_id: library_id.to_owned(),
                path,
                library_root: library_root.to_path_buf(),
                media_type,
                series_title,
            });
        }
    }
    siblings
}

/// Resolves the folder-derived series title and filename-derived series order
/// of every prepared work (§5.1/§5.2), incorporating existing catalogued
/// siblings so incremental scans preserve the folder majority (`B10`).
pub(super) fn resolve_series(prepared: &mut [super::PreparedFile], siblings: &[SiblingSeries]) {
    let titles = {
        let mut inputs: Vec<fallbacks::SeriesInput<'_>> =
            Vec::with_capacity(prepared.len() + siblings.len());
        for work in prepared.iter() {
            inputs.push(fallbacks::SeriesInput {
                library_id: &work.library_id,
                path: &work.path,
                library_root: &work.root,
                media_type: &work.media_type,
                declared: work.inspected.series_title.as_deref(),
            });
        }
        for sibling in siblings {
            inputs.push(fallbacks::SeriesInput {
                library_id: &sibling.library_id,
                path: &sibling.path,
                library_root: &sibling.library_root,
                media_type: &sibling.media_type,
                declared: sibling.series_title.as_deref(),
            });
        }
        fallbacks::resolve_series_titles(&inputs)
    };
    for (work, series_title) in prepared.iter_mut().zip(titles) {
        let filename = work
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let resolved = series_order::resolve_series_order(&SeriesOrderInput {
            media_type: &work.media_type,
            has_series: series_title.is_some(),
            title: &work.title,
            filename: &filename,
            declared_number: work
                .inspected
                .series_number
                .or_else(|| {
                    work.inspected
                        .series_volume
                        .is_none()
                        .then_some(work.inspected.series_order)
                        .flatten()
                })
                .map(f64::from),
            declared_volume: work.inspected.series_volume.map(f64::from),
            declared_source: SeriesOrderSource::Metadata,
        });
        work.series_order = resolved.order;
        work.series_volume = resolved.volume;
        work.series_chapter = resolved.chapter;
        work.series_sub = resolved.sub;
        work.series_kind = Some(resolved.kind_str().to_owned());
        work.series_order_source = resolved.source_str().map(str::to_owned);
        work.series_sort_key = Some(resolved.sort_key);
        work.series_title = series_title;
    }
}

/// Checks whether a discovered file belongs to the libraries targeted by this
/// scan (preventing a parent-library scan from stealing a nested child library).
pub(super) fn owner_for_target(
    all_owners: &HashMap<PathBuf, RootOwner>,
    target_ids: &HashSet<String>,
    file_path: &Path,
) -> Option<RootOwner> {
    let owner = root_owner_for(all_owners, file_path)?;
    target_ids.contains(&owner.0).then(|| owner.clone())
}

fn escape_like(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Stage 3c for one file: persists the prepared work row.
pub(super) async fn commit_prepared(
    state: &crate::server::AppState,
    prepared: super::PreparedFile,
) -> super::FileOutcome {
    let fs_path = prepared.path.to_string_lossy().into_owned();
    let now = crate::server::services::now_ms();
    let work = super::super::write::WorkWrite {
        id: prepared.work_id,
        library_id: prepared.library_id,
        series_id: prepared.series_id,
        series_order: prepared.series_order,
        series_volume: prepared.series_volume,
        series_chapter: prepared.series_chapter,
        series_sub: prepared.series_sub,
        series_kind: prepared.series_kind,
        series_order_source: prepared.series_order_source,
        series_sort_key: prepared.series_sort_key,
        media_type: prepared.media_type,
        format: prepared.inspected.format_id.to_owned(),
        pipeline: prepared.inspected.pipeline,
        title: prepared.title,
        sort_title: prepared.sort_title,
        author: prepared.inspected.author,
        summary: prepared.inspected.summary,
        language: prepared.inspected.language,
        fs_path: fs_path.clone(),
        fingerprint: prepared.fingerprint,
        cover_id: prepared.cover_id,
        page_count: prepared.inspected.page_count,
        chapter_count: prepared.inspected.chapter_count,
        chapters: prepared.inspected.chapters,
        tags: prepared.inspected.tags,
        isbn: prepared.inspected.isbn,
        external_urls: prepared.inspected.external_urls,
        added_at: now,
        updated_at: now,
    };
    match super::super::write::write_work(&state.databases.scan_write, &work).await {
        Ok(()) => super::FileOutcome {
            updated: true,
            catalogued_path: Some(fs_path),
            error: None,
            warnings: prepared.warnings,
        },
        Err(error) => super::FileOutcome {
            updated: false,
            catalogued_path: None,
            error: Some(super::bounded(&format!("{error:#}"))),
            warnings: prepared.warnings,
        },
    }
}
