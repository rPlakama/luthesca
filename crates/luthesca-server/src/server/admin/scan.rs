//! Background incremental scan pipeline (InitialIMPL.md §A.1.6 stages 1–4).
//!
//! `POST /api/v1/admin/scan` calls [`spawn`], which claims the single-flight
//! slot and detaches this pipeline. The heavy work runs on the
//! `SCHED_IDLE`/`IOPRIO_CLASS_IDLE` infrastructure:
//!
//! * the `fd` child process is demoted by the T3.2 scanner's `pre_exec` hook and
//!   the bulk reconciliation writes go through [`Databases::scan_write`], the
//!   pool `db.rs` already demotes to `SCHED_IDLE`;
//! * stage 3 extraction (adapter inspect + cover/palette) runs with at most
//!   `scanner.parallel_workers` concurrent futures and every CPU-heavy cover
//!   decode runs on a blocking worker (`process_cover`);
//! * stage 4 commits in per-work micro-transactions, prunes missing files only
//!   under roots the empty-root abort guard found healthy, bumps
//!   `meta.library_rev`, rebuilds FTS5 and swaps the `nucleo` catalog.
//!
//! Progress is forwarded event-by-event to `/api/v1/events` (the scanner's own
//! stage-2 "scan_completed" is swallowed; this module emits the real completion
//! after stage 4). Errors are recoverable per file: one corrupt archive only
//! produces a `warning` event and never aborts the scan or the prune pass.
//!
//! # Deferred follow-ups (review A2)
//!
//! Stage-3 extraction currently runs as ordinary `tokio` futures on the shared
//! runtime: only the `fd` child (`pre_exec` demotion in the T3.2 scanner) and
//! the [`crate::db::Databases::scan_write`] pool are `SCHED_IDLE`-demoted, and
//! there is no API-side cancellation token yet. Follow-up work (tracked
//! separately): run extraction on a dedicated demoted blocking pool and wire
//! [`crate::scanner::ScanCancellation`] to a cancel endpoint.
//!
//! [`Databases::scan_write`]: crate::db::Databases

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result, bail};
use futures_util::StreamExt;
use serde::Serialize;

use super::write;
use crate::formats::InspectedWork;
use crate::scanner::fallbacks;
use crate::scanner::{
    FdScanner, FileClassification, FileFingerprint, ScanOptions, ScanProgress, ScanStage,
    ScanWarningCode, ScannedFile,
};
use crate::search;
use crate::server::AppState;
use crate::server::services::{ScanReport, Services, now_ms};

/// A root owner: `(library_id, media_type)`.
type RootOwner = (String, String);

/// Owner of the most specific configured root containing `path`, mirroring the
/// scanner's deepest-root attribution (nested roots: longest canonical prefix
/// wins; two different roots cannot tie because both would be prefixes of the
/// same path). `None` when the path is outside every root of this scan, which
/// leaves its gate entry untouched.
fn root_owner_for<'a>(
    owners: &'a HashMap<PathBuf, RootOwner>,
    path: &Path,
) -> Option<&'a RootOwner> {
    owners
        .iter()
        .filter(|(root, _)| path.starts_with(root))
        .max_by_key(|(root, _)| root.as_os_str().len())
        .map(|(_, owner)| owner)
}

/// What `POST /admin/scan` returns after claiming the slot.
#[derive(Debug, Serialize)]
pub(crate) struct ScanAccepted {
    /// UUIDv7 of the running scan.
    pub scan_id: String,
    /// Library filter, or `null` for all libraries.
    pub library_id: Option<String>,
    /// Unix milliseconds when the scan started.
    pub started_at: i64,
}

/// Claims the scan slot and spawns the background pipeline.
///
/// # Errors
///
/// `409 conflict` when a scan is already running.
pub(crate) fn spawn(
    state: AppState,
    services: Arc<Services>,
    library_id: Option<String>,
) -> Result<ScanAccepted, crate::server::ApiError> {
    let scan_id = services.scan.try_start(library_id.as_deref())?;
    let started_at = now_ms();
    let accepted = ScanAccepted {
        scan_id: scan_id.clone(),
        library_id: library_id.clone(),
        started_at,
    };
    let scan_services = Arc::clone(&services);
    tokio::spawn(async move {
        run(state, scan_services, library_id, scan_id, started_at).await;
    });
    Ok(accepted)
}

/// Runs one scan and records its report, never panicking the runtime.
async fn run(
    state: AppState,
    services: Arc<Services>,
    library_id: Option<String>,
    scan_id: String,
    started_at: i64,
) {
    let outcome = execute(
        &state,
        &services,
        library_id.as_deref(),
        &scan_id,
        started_at,
    )
    .await;
    let report = match outcome {
        Ok(report) => report,
        Err(error) => {
            let message = bounded(&format!("{error:#}"));
            tracing::error!(%error, "background scan failed");
            services
                .events
                .publish_scan(ScanProgress::ScanFailed { message });
            ScanReport {
                scan_id: scan_id.clone(),
                library_id: library_id.clone(),
                started_at,
                finished_at: now_ms(),
                error: Some(bounded(&format!("{error:#}"))),
                ..ScanReport::default()
            }
        }
    };
    services.scan.finish(report);
}

/// One scraped file's stage-3 result.
#[derive(Debug, Default)]
struct FileOutcome {
    /// The work row was written (or updated).
    updated: bool,
    /// Canonical `fs_path` recorded in the catalog, for the prune pass.
    catalogued_path: Option<String>,
    /// Fatal per-file error (work not written).
    error: Option<String>,
    /// Recoverable warnings (cover pipeline failure, …).
    warnings: Vec<String>,
}

/// Stage 1–4 pipeline for one scan.
async fn execute(
    state: &AppState,
    services: &Arc<Services>,
    library_id: Option<&str>,
    scan_id: &str,
    started_at: i64,
) -> Result<ScanReport> {
    let libraries = write::load_libraries(&state.databases.library_read, library_id)
        .await
        .context("failed to load library roots")?;
    if libraries.is_empty() {
        bail!("no enabled library roots are configured");
    }

    // Map each configured root to its (canonical) scanner root and owner.
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut owners: HashMap<PathBuf, RootOwner> = HashMap::new();
    let mut baselines: Vec<(PathBuf, u64)> = Vec::new();
    for library in &libraries {
        let existing: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM works WHERE library_id = ?1")
            .bind(&library.id)
            .fetch_one(&state.databases.library_read)
            .await
            .context("failed to count library works for the empty-root guard")?;
        let existing = u64::try_from(existing).unwrap_or(0);
        for path in &library.paths {
            let canonical = match std::fs::canonicalize(path) {
                Ok(canonical) => canonical,
                Err(error) => {
                    tracing::warn!(
                        %error,
                        root = %path.display(),
                        library = %library.id,
                        "library root cannot be canonicalized; it will be skipped"
                    );
                    continue;
                }
            };
            owners
                .entry(canonical.clone())
                .or_insert_with(|| (library.id.clone(), library.media_type.clone()));
            roots.push(canonical.clone());
            baselines.push((canonical, existing));
        }
    }
    if roots.is_empty() {
        bail!("no library root could be validated for scanning");
    }
    let mut options = ScanOptions::new(roots)
        .with_fd_bin(PathBuf::from(state.config.scanner.fd_bin.trim()))
        .with_empty_root_abort_guard(state.config.scanner.empty_root_abort_guard);
    for (root, existing) in baselines {
        options = options.with_root_baseline(root, existing);
    }

    // Re-home (bug fix): a gate entry whose stored owner differs from the owner
    // configured for the most specific scanned root containing it must be
    // re-inspected, so drop it from the fast-stat gate. Stage 3 then re-extracts
    // the file and stage 4 upserts the same work id with the new
    // `library_id`/`media_type`/series. Paths outside this scan's roots (or under
    // a same-owner root) keep the unchanged fast path.
    let inputs = write::load_stat_gate(&state.databases.library_read)
        .await
        .context("failed to build the stat gate")?
        .into_scan_inputs(|path, work| {
            root_owner_for(&owners, path).is_none_or(|(library_id, media_type)| {
                *library_id == work.library_id && *media_type == work.media_type
            })
        });
    if inputs.rehomed > 0 {
        tracing::info!(
            rehomed = inputs.rehomed,
            "dropped re-homed paths from the stat gate; they will be re-inspected"
        );
    }
    let gate = inputs.gate;
    let existing_ids = Arc::new(inputs.work_ids);
    let owners = Arc::new(owners);

    // Bridge scanner progress into the SSE bus; swallow the stage-2 completion
    // because the real completion is emitted after stage 4.
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel::<ScanProgress>();
    let events = services.events.clone();
    let bridge = tokio::spawn(async move {
        while let Some(event) = receiver.recv().await {
            if matches!(event, ScanProgress::ScanCompleted { .. }) {
                continue;
            }
            events.publish_scan(event);
        }
    });
    let scanner = FdScanner::new(options);
    let outcome = scanner.scan_with_progress(&gate, None, Some(&sender)).await;
    drop(sender);
    let _ = bridge.await;
    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(error) => {
            let message = bounded(&error.to_string());
            services
                .events
                .publish_scan(ScanProgress::ScanFailed { message });
            return Err(anyhow::Error::new(error)).context("scanner discovery failed");
        }
    };
    let stats = outcome.stats;

    // Stage 3a: bounded parallel inspection + cover pipeline. Media type per
    // root is carried in `owners`; every future only *prepares* a work row, so
    // the series identity of the whole batch can be resolved before the first
    // row is written (a folder's §5.1 declared majority needs every work in the
    // folder, and one folder must upsert exactly one series row).
    let workers = usize::try_from(state.config.scanner.parallel_workers.max(1)).unwrap_or(1);
    let total = u64::try_from(outcome.changed.len()).unwrap_or(u64::MAX);
    let processed = Arc::new(AtomicU64::new(0));
    let prepared_outcomes: Vec<Result<PreparedFile, FileOutcome>> =
        futures_util::stream::iter(outcome.changed.into_iter().map(|file| {
            let state = state.clone();
            let services = Arc::clone(services);
            let existing_ids = Arc::clone(&existing_ids);
            let owners = Arc::clone(&owners);
            let processed = Arc::clone(&processed);
            async move {
                let Some(owner) = owners.get(&file.root).cloned() else {
                    return Err(FileOutcome {
                        error: Some("discovered file is under an unknown library root".to_owned()),
                        ..FileOutcome::default()
                    });
                };
                let prepared = prepare_file(&state, &services, &file, &owner, &existing_ids).await;
                let done = processed.fetch_add(1, Ordering::Relaxed) + 1;
                if done.is_multiple_of(16) || done == total {
                    services.events.publish_scan(ScanProgress::StageProgress {
                        stage: ScanStage::Extract,
                        processed: done,
                        total,
                    });
                }
                prepared
            }
        }))
        .buffer_unordered(workers)
        .collect()
        .await;

    let mut prepared = Vec::with_capacity(prepared_outcomes.len());
    let mut results: Vec<FileOutcome> = Vec::with_capacity(prepared_outcomes.len());
    for prepared_outcome in prepared_outcomes {
        match prepared_outcome {
            Ok(work) => prepared.push(work),
            Err(file_outcome) => results.push(file_outcome),
        }
    }

    // Stage 3b: folder/filename fallbacks (§5.1/§5.2), then one series row per
    // (library, title), then the parallel work-row write pass.
    resolve_series(&mut prepared);
    let series_warnings = assign_series_ids(state, &mut prepared).await;
    for warning in series_warnings {
        publish_warning(services, ScanWarningCode::UnreadableFile, &warning);
    }
    let write_results: Vec<FileOutcome> =
        futures_util::stream::iter(prepared.into_iter().map(|work| {
            let state = state.clone();
            async move { commit_prepared(&state, work).await }
        }))
        .buffer_unordered(workers)
        .collect()
        .await;
    results.extend(write_results);

    let mut updated = 0_u64;
    let mut errors = 0_u64;
    let mut catalogued: HashSet<String> =
        HashSet::with_capacity(outcome.unchanged.len() + results.len());
    for path in &outcome.unchanged {
        catalogued.insert(path.to_string_lossy().into_owned());
    }
    for result in results {
        if let Some(path) = result.catalogued_path {
            catalogued.insert(path);
        }
        if result.updated {
            updated += 1;
        }
        if let Some(message) = result.error {
            errors += 1;
            publish_warning(services, ScanWarningCode::ArchiveInspect, &message);
        }
        for warning in result.warnings {
            publish_warning(services, ScanWarningCode::UnreadableFile, &warning);
        }
    }

    services.events.publish_scan(ScanProgress::StageProgress {
        stage: ScanStage::Commit,
        processed: updated,
        total,
    });

    // Stage 4: prune only under healthy roots, then refresh search.
    let aborted: HashSet<&PathBuf> = outcome
        .aborted_roots
        .iter()
        .map(|root| &root.root)
        .collect();
    let mut healthy: HashMap<String, Vec<PathBuf>> = HashMap::new();
    for root in &outcome.roots {
        if aborted.contains(&root.canonical) {
            continue;
        }
        if let Some((owner_id, _)) = owners.get(&root.canonical) {
            healthy
                .entry(owner_id.clone())
                .or_default()
                .push(root.canonical.clone());
        }
    }
    let mut pruned = 0_u64;
    for library in &libraries {
        let Some(roots) = healthy.get(&library.id) else {
            continue;
        };
        match write::prune_library(
            &state.databases.scan_write,
            &state.databases.media,
            &library.id,
            roots,
            &catalogued,
        )
        .await
        {
            Ok(outcome) => pruned += outcome.pruned,
            Err(error) => {
                errors += 1;
                tracing::error!(%error, library = %library.id, "failed to prune missing works");
            }
        }
    }

    let revision = match search::library_revision(&state.databases.scan_write).await {
        Ok(revision) => revision.unwrap_or(0).saturating_add(1),
        Err(error) => {
            tracing::warn!(%error, "failed to read the library revision; using 1");
            1
        }
    };
    if let Err(error) = search::write_library_revision(&state.databases.scan_write, revision).await
    {
        tracing::warn!(%error, "failed to record the library revision");
        errors += 1;
    }
    match search::rebuild_from_library(&state.databases.scan_write).await {
        Ok(_) => {}
        Err(error) => {
            tracing::error!(%error, "failed to rebuild the FTS5 search index");
            errors += 1;
        }
    }
    let budget = search::budget_bytes(u64::from(state.config.search.nucleo_budget_mib));
    match search::build_catalog(&state.databases.library_read, budget).await {
        Ok(catalog) => services.install_catalog(catalog),
        Err(error) => tracing::warn!(%error, "failed to rebuild the in-memory search catalog"),
    }

    let finished_at = now_ms();
    let duration_ms = u64::try_from((finished_at - started_at).max(0)).unwrap_or(u64::MAX);
    for library in &libraries {
        if let Err(error) = write::mark_library_scanned(
            &state.databases.scan_write,
            &library.id,
            finished_at,
            duration_ms,
        )
        .await
        {
            tracing::warn!(%error, "failed to record the library scan timestamp");
        }
    }
    for (key, value) in [
        ("scan.last_scan_id", scan_id.to_owned()),
        ("scan.last_started_at", started_at.to_string()),
        ("scan.last_finished_at", finished_at.to_string()),
        ("scan.last_duration_ms", duration_ms.to_string()),
        ("scan.last_discovered", stats.discovered.to_string()),
        ("scan.last_updated", updated.to_string()),
        ("scan.last_pruned", pruned.to_string()),
        ("scan.last_errors", errors.to_string()),
    ] {
        if let Err(error) = write::set_meta(&state.databases.scan_write, key, &value).await {
            tracing::warn!(%error, key, "failed to persist scan metadata");
        }
    }
    write::shrink_scan_memory(&state.databases.scan_write).await;
    crate::linux::malloc_trim();

    let report = ScanReport {
        scan_id: scan_id.to_owned(),
        library_id: library_id.map(str::to_owned),
        started_at,
        finished_at,
        duration_ms,
        discovered: stats.discovered,
        changed: stats.changed,
        unchanged: stats.unchanged,
        updated,
        pruned,
        non_media: stats.non_media,
        raster_images: stats.raster_images,
        errors,
        aborted_roots: u64::try_from(outcome.aborted_roots.len()).unwrap_or(u64::MAX),
        error: None,
    };
    services.events.publish_scan(ScanProgress::ScanCompleted {
        discovered: report.discovered,
        changed: report.updated,
        unchanged: report.unchanged,
        non_media: report.non_media,
        aborted_roots: report.aborted_roots,
        duration_ms: report.duration_ms,
    });
    tracing::info!(
        scan_id,
        discovered = report.discovered,
        updated = report.updated,
        pruned = report.pruned,
        errors = report.errors,
        duration_ms = report.duration_ms,
        "background scan finished"
    );
    Ok(report)
}

/// One inspected file held between the parallel extraction pass and the
/// series-resolution + write pass.
#[derive(Debug)]
struct PreparedFile {
    /// Canonical filesystem path.
    path: PathBuf,
    /// Fresh stat fingerprint.
    fingerprint: FileFingerprint,
    /// Existing `works.id` for an unchanged path, fresh UUIDv7 otherwise.
    work_id: String,
    /// Owning `library_roots.id`.
    library_id: String,
    /// Library media family (`manga`/`novel`/`book`).
    media_type: String,
    /// Canonical library root the file was discovered under.
    root: PathBuf,
    /// Adapter metadata; the cover payload was already consumed.
    inspected: InspectedWork,
    /// Display title (container title, else the raw file stem).
    title: String,
    /// Sort key derived from the display title.
    sort_title: String,
    /// Cover id when the cover pipeline succeeded.
    cover_id: Option<String>,
    /// Non-fatal warnings gathered during preparation.
    warnings: Vec<String>,
    /// Resolved `series.id` (after [`assign_series_ids`]).
    series_id: Option<String>,
    /// Resolved series title (metadata, folder majority or cleaned folder).
    series_title: Option<String>,
    /// Resolved series order (metadata, else filename fallback).
    series_order: Option<f64>,
}

/// Stage 3a for one file: inspect the container and run the cover pipeline.
///
/// The returned [`PreparedFile`] carries no writes yet; `Err` reports a file
/// that cannot be catalogued (non-media skip or extraction failure) and is
/// merged into the scan report by the caller.
async fn prepare_file(
    state: &AppState,
    services: &Services,
    file: &ScannedFile,
    owner: &RootOwner,
    existing_ids: &HashMap<PathBuf, String>,
) -> Result<PreparedFile, FileOutcome> {
    let (library_id, media_type) = owner;
    let Some(format_id) = file.classification.format_id() else {
        // `NonMedia` archives and loose raster images are not catalogued; the
        // img_dir grouping stage is not part of this task.
        if matches!(file.classification, FileClassification::RasterImage) {
            tracing::debug!(path = %file.path.display(), "loose raster image left ungrouped");
        }
        return Err(FileOutcome::default());
    };
    let Some(adapter) = services.formats.get_by_format_id(format_id) else {
        return Err(FileOutcome {
            error: Some(format!("no adapter registered for format {format_id}")),
            ..FileOutcome::default()
        });
    };
    let mut inspected = match adapter.inspect(&file.path).await {
        Ok(inspected) => inspected,
        Err(error) => {
            return Err(FileOutcome {
                error: Some(write::short_format_error(&error)),
                ..FileOutcome::default()
            });
        }
    };
    // The adapter may refine the persisted format (content-detected
    // `epub_fxl`); the refined id must resolve for later page/chapter reads.
    if services
        .formats
        .get_by_format_id(inspected.format_id)
        .is_none()
    {
        return Err(FileOutcome {
            error: Some(format!(
                "adapter reported unregistered format {}",
                inspected.format_id
            )),
            ..FileOutcome::default()
        });
    }
    let work_id = existing_ids
        .get(&file.path)
        .cloned()
        .unwrap_or_else(|| uuid::Uuid::now_v7().to_string());
    let title = if inspected.title.trim().is_empty() {
        file.path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled".to_owned())
    } else {
        inspected.title.trim().to_owned()
    };
    let sort_title = inspected
        .sort_title
        .clone()
        .unwrap_or_else(|| crate::server::services::sort_title(&title));
    let mut warnings = Vec::new();
    let cover = inspected.cover.take();
    let cover_id = match (cover, services.covers.as_ref()) {
        (Some(cover), Some(store)) => {
            let options = write::cover_options(&state.config);
            match write::write_cover(&state.databases.media, store, &options, &work_id, cover).await
            {
                Ok(art) => art.map(|art| art.hash),
                Err(error) => {
                    warnings.push(bounded(&format!("{error:#}")));
                    None
                }
            }
        }
        (Some(_), None) => {
            warnings.push("cover cache is not configured".to_owned());
            None
        }
        (None, _) => None,
    };
    Ok(PreparedFile {
        path: file.path.clone(),
        fingerprint: file.fingerprint,
        work_id,
        library_id: library_id.clone(),
        media_type: media_type.clone(),
        inspected,
        title,
        sort_title,
        root: file.root.clone(),
        cover_id,
        warnings,
        series_id: None,
        series_title: None,
        series_order: None,
    })
}

/// Resolves the folder-derived series title and filename-derived series order
/// of every prepared work (§5.1/§5.2) before any row is written.
fn resolve_series(prepared: &mut [PreparedFile]) {
    let titles = {
        let inputs: Vec<fallbacks::SeriesInput<'_>> = prepared
            .iter()
            .map(|work| fallbacks::SeriesInput {
                library_id: &work.library_id,
                path: &work.path,
                library_root: &work.root,
                media_type: &work.media_type,
                declared: work.inspected.series_title.as_deref(),
            })
            .collect();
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

/// First non-null series-level values observed for one series row.
#[derive(Debug, Default)]
struct SeriesBackfill {
    /// First declared author.
    author: Option<String>,
    /// First declared summary.
    summary: Option<String>,
    /// First work cover id.
    cover_id: Option<String>,
}

impl SeriesBackfill {
    /// Keeps the first non-null value of each series-level column.
    fn fill(&mut self, work: &PreparedFile) {
        if self.author.is_none() {
            self.author.clone_from(&work.inspected.author);
        }
        if self.summary.is_none() {
            self.summary.clone_from(&work.inspected.summary);
        }
        if self.cover_id.is_none() {
            self.cover_id.clone_from(&work.cover_id);
        }
    }
}

/// Finds or creates every series row of one scan batch and assigns ids.
///
/// Rows are written serially (one scan writer) before the parallel work pass so
/// all works of a folder resolve to the same `series.id` without the historical
/// find-or-create race. Backfill values are chosen in `fs_path` order, so "first
/// non-null wins" is deterministic across scans.
async fn assign_series_ids(state: &AppState, prepared: &mut [PreparedFile]) -> Vec<String> {
    let mut order: Vec<usize> = (0..prepared.len()).collect();
    order.sort_by(|&left, &right| prepared[left].path.cmp(&prepared[right].path));
    let mut backfills: BTreeMap<(String, String), SeriesBackfill> = BTreeMap::new();
    for index in order {
        let Some(series_title) = prepared[index].series_title.clone() else {
            continue;
        };
        backfills
            .entry((prepared[index].library_id.clone(), series_title))
            .or_default()
            .fill(&prepared[index]);
    }
    let mut ids: HashMap<(String, String), String> = HashMap::new();
    let mut warnings = Vec::new();
    for ((library_id, series_title), backfill) in backfills {
        let series = write::ensure_series(
            &state.databases.scan_write,
            &library_id,
            &series_title,
            now_ms(),
            backfill.author.as_deref(),
            backfill.summary.as_deref(),
            backfill.cover_id.as_deref(),
        )
        .await;
        match series {
            Ok(id) => {
                ids.insert((library_id, series_title), id);
            }
            Err(error) => warnings.push(bounded(&format!("{error:#}"))),
        }
    }
    for work in prepared.iter_mut() {
        let Some(series_title) = work.series_title.clone() else {
            continue;
        };
        work.series_id = ids.get(&(work.library_id.clone(), series_title)).cloned();
    }
    warnings
}

/// Stage 3c for one file: persists the prepared work row.
async fn commit_prepared(state: &AppState, prepared: PreparedFile) -> FileOutcome {
    let fs_path = prepared.path.to_string_lossy().into_owned();
    let now = crate::server::services::now_ms();
    let work = write::WorkWrite {
        id: prepared.work_id,
        library_id: prepared.library_id,
        series_id: prepared.series_id,
        series_order: prepared.series_order,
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
        added_at: now,
        updated_at: now,
    };
    match write::write_work(&state.databases.scan_write, &work).await {
        Ok(()) => FileOutcome {
            updated: true,
            catalogued_path: Some(fs_path),
            error: None,
            warnings: prepared.warnings,
        },
        Err(error) => FileOutcome {
            updated: false,
            catalogued_path: None,
            error: Some(bounded(&format!("{error:#}"))),
            warnings: prepared.warnings,
        },
    }
}

/// Publishes a non-fatal scan warning on the SSE bus.
fn publish_warning(services: &Services, code: ScanWarningCode, message: &str) {
    services.events.publish_scan(ScanProgress::Warning {
        code,
        message: bounded(message),
    });
}

/// Truncates a message so a hostile/corrupt file name cannot flood an event.
fn bounded(message: &str) -> String {
    message.chars().take(240).collect()
}

#[cfg(test)]
mod tests;
