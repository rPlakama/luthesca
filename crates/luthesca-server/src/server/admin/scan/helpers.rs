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
    let _ = sqlx::query("DELETE FROM chapter_cache").execute(media).await;
    if full_scan {
        let _ = sqlx::query(
            "INSERT INTO meta (key, value) VALUES ('epub_toc_schema_rev', ?1) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(EPUB_TOC_SCHEMA_REV)
        .execute(scan_write)
        .await;
    }
}

/// Canonicalizes every configured path across **all** enabled libraries so
/// single-library scans still recognize nested child libraries (`B3`).
///
/// When `target_library_id` is `Some(id)`, the targeted library's roots are
/// inserted first so an explicit single-library re-home wins an exact-path tie,
/// while strictly deeper nested child roots still keep ownership of their
/// subtrees.
pub(super) fn build_all_owners(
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
        for path in &library.paths {
            let Ok(canonical) = std::fs::canonicalize(path) else {
                continue;
            };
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
        work.series_order = fallbacks::resolve_series_order(
            &work.media_type,
            work.inspected.series_order,
            series_title.is_some(),
            &filename,
        );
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
