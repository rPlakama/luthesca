//! Background metadata matching queue worker (`metadata_match_jobs`).
//!
//! Runs politely in the background when enabled, pulling pending jobs ordered
//! by `(priority DESC, created_at ASC)`, executing the provider waterfall
//! through the rate-limiting governor, and updating FTS5 + `nucleo` in batches.

use std::sync::Arc;
use std::time::Duration;

use luthesca_metadata::{
    ExternalId, MatchDecision, MatchPolicy, MatchQuery, MediaKind, MetadataCandidate,
    MetadataError, ProviderId, TargetKind, evaluate_candidates, extract_ids_from_text,
};
use serde::Serialize;
use sqlx::Row;

use super::apply::apply_candidate;
use super::runtime::MetadataRuntime;
use crate::search;
use crate::server::services::now_ms;

/// SSE progress event emitted to administrators on `/api/v1/events`.
#[derive(Debug, Clone, Serialize)]
pub struct MetadataMatchNotice {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub target_kind: String,
    pub target_id: String,
    pub title: String,
    /// `"matched" | "needs_review" | "not_found" | "rate_limited" | "failed" | "sweep_started"`
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    pub pending: i64,
}

/// Post-scan opt-in metadata auto-match hook (no-op when disabled).
pub(crate) async fn enqueue_post_scan(runtime: &Arc<MetadataRuntime>, library_id: Option<&str>) {
    if runtime.is_enabled().await {
        let _ = enqueue_sweep(runtime, library_id, 5, false).await;
    }
}

/// Enqueues unmatched/retry-eligible targets for `library_id` (or all `auto_match = 1`
/// libraries when `library_id` is `None`). Returns the number of jobs enqueued.
pub(crate) async fn enqueue_sweep(
    runtime: &Arc<MetadataRuntime>,
    library_id: Option<&str>,
    priority: i64,
    force: bool,
) -> Result<u64, sqlx::Error> {
    let now = now_ms();
    let libraries: Vec<(String, String)> = match library_id {
        Some(id) => {
            sqlx::query_as("SELECT id, media_type FROM library_roots WHERE id = ?1 AND enabled = 1")
                .bind(id)
                .fetch_all(&runtime.databases.library_read)
                .await?
        }
        None => {
            sqlx::query_as(
                "SELECT id, media_type FROM library_roots WHERE enabled = 1 AND auto_match = 1",
            )
            .fetch_all(&runtime.databases.library_read)
            .await?
        }
    };

    let mut count = 0_u64;
    for (lib_id, _media_type) in libraries {
        // 1. Series targets (manga, novel, and multi-book series)
        let series_ids: Vec<String> = if force {
            sqlx::query_scalar(
                "SELECT id FROM series WHERE library_id = ?1 AND metadata_locked = 0",
            )
            .bind(&lib_id)
            .fetch_all(&runtime.databases.library_read)
            .await?
        } else {
            sqlx::query_scalar(
                "SELECT id FROM series WHERE library_id = ?1 AND metadata_locked = 0 \
                 AND match_status IN ('unmatched', 'not_found') \
                 AND (next_match_retry_at IS NULL OR next_match_retry_at <= ?2)",
            )
            .bind(&lib_id)
            .bind(now)
            .fetch_all(&runtime.databases.library_read)
            .await?
        };
        for sid in series_ids {
            if insert_job(runtime, TargetKind::Series, &sid, &lib_id, priority, now).await? {
                count += 1;
            }
        }

        // 2. Standalone works (not belonging to any series)
        let work_ids: Vec<String> = if force {
            sqlx::query_scalar(
                "SELECT id FROM works WHERE library_id = ?1 AND series_id IS NULL \
                 AND metadata_locked = 0",
            )
            .bind(&lib_id)
            .fetch_all(&runtime.databases.library_read)
            .await?
        } else {
            sqlx::query_scalar(
                "SELECT id FROM works WHERE library_id = ?1 AND series_id IS NULL \
                 AND metadata_locked = 0 \
                 AND match_status IN ('unmatched', 'not_found') \
                 AND (next_match_retry_at IS NULL OR next_match_retry_at <= ?2)",
            )
            .bind(&lib_id)
            .bind(now)
            .fetch_all(&runtime.databases.library_read)
            .await?
        };
        for wid in work_ids {
            if insert_job(runtime, TargetKind::Work, &wid, &lib_id, priority, now).await? {
                count += 1;
            }
        }
    }

    if count > 0 {
        runtime.databases.bump_write_epoch();
        runtime.notify_worker().await;
    }
    Ok(count)
}

/// Enqueues a single series or work at high priority.
pub(crate) async fn enqueue_single(
    runtime: &Arc<MetadataRuntime>,
    target_kind: TargetKind,
    target_id: &str,
    library_id: &str,
    priority: i64,
) -> Result<(), sqlx::Error> {
    let now = now_ms();
    let _ = insert_job(runtime, target_kind, target_id, library_id, priority, now).await?;
    runtime.databases.bump_write_epoch();
    runtime.notify_worker().await;
    Ok(())
}

async fn insert_job(
    runtime: &MetadataRuntime,
    target_kind: TargetKind,
    target_id: &str,
    library_id: &str,
    priority: i64,
    now: i64,
) -> Result<bool, sqlx::Error> {
    let res = sqlx::query(
        "INSERT INTO metadata_match_jobs \
         (id, target_kind, target_id, library_id, priority, state, attempts, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, 'pending', 0, ?6, ?6) \
         ON CONFLICT(target_kind, target_id) DO UPDATE SET \
         state = 'pending', priority = MAX(metadata_match_jobs.priority, excluded.priority), \
         updated_at = excluded.updated_at \
         WHERE metadata_match_jobs.state <> 'running'",
    )
    .bind(uuid::Uuid::now_v7().to_string())
    .bind(target_kind.as_str())
    .bind(target_id)
    .bind(library_id)
    .bind(priority)
    .bind(now)
    .execute(&runtime.databases.library_write)
    .await?;
    Ok(res.rows_affected() > 0)
}

/// Main background worker loop. Sleeps on `wake` when idle or disabled.
pub(crate) async fn run_worker_loop(runtime: Arc<MetadataRuntime>) {
    // Recover any jobs left in `running` from an unclean crash.
    let _ = sqlx::query("UPDATE metadata_match_jobs SET state = 'pending' WHERE state = 'running'")
        .execute(&runtime.databases.library_write)
        .await;

    let mut dirty_search_count = 0usize;
    loop {
        if !runtime.is_enabled().await {
            runtime.wake.notified().await;
            continue;
        }

        let job = match claim_next_job(&runtime).await {
            Ok(Some(job)) => job,
            Ok(None) => {
                if dirty_search_count > 0 {
                    refresh_search_indexes(&runtime).await;
                    dirty_search_count = 0;
                }
                tokio::select! {
                    () = runtime.wake.notified() => {}
                    () = tokio::time::sleep(Duration::from_secs(30)) => {}
                }
                continue;
            }
            Err(err) => {
                tracing::warn!(%err, "failed to claim metadata match job");
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            }
        };

        let matched = process_job(&runtime, &job).await;
        if matched {
            dirty_search_count += 1;
            if dirty_search_count >= 10 {
                refresh_search_indexes(&runtime).await;
                dirty_search_count = 0;
            }
        }
    }
}

struct ClaimedJob {
    id: String,
    target_kind: TargetKind,
    target_id: String,
    library_id: String,
}

async fn claim_next_job(runtime: &MetadataRuntime) -> Result<Option<ClaimedJob>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT id, target_kind, target_id, library_id FROM metadata_match_jobs \
         WHERE state = 'pending' ORDER BY priority DESC, created_at ASC LIMIT 1",
    )
    .fetch_optional(&runtime.databases.library_read)
    .await?;
    let Some(row) = row else {
        return Ok(None);
    };
    let id: String = row.try_get("id")?;
    let kind_raw: String = row.try_get("target_kind")?;
    let target_id: String = row.try_get("target_id")?;
    let library_id: String = row.try_get("library_id")?;
    let Some(target_kind) = TargetKind::parse(&kind_raw) else {
        let _ = sqlx::query("DELETE FROM metadata_match_jobs WHERE id = ?1")
            .bind(&id)
            .execute(&runtime.databases.library_write)
            .await;
        return Ok(None);
    };
    sqlx::query(
        "UPDATE metadata_match_jobs SET state = 'running', attempts = attempts + 1, updated_at = ?1 \
         WHERE id = ?2",
    )
    .bind(now_ms())
    .bind(&id)
    .execute(&runtime.databases.library_write)
    .await?;
    Ok(Some(ClaimedJob {
        id,
        target_kind,
        target_id,
        library_id,
    }))
}

/// Executes one queued match job. Returns `true` if catalog metadata was updated.
async fn process_job(runtime: &MetadataRuntime, job: &ClaimedJob) -> bool {
    let cfg = runtime.config_snapshot().await;
    let Ok((query, policy, title)) =
        build_query_and_policy(runtime, job, &cfg.default_policy).await
    else {
        finish_job(runtime, &job.id, "done", None).await;
        return false;
    };

    let media_kind = query.media_kind.unwrap_or(MediaKind::Manga);
    let waterfall: Vec<ProviderId> = if !policy.provider_order.is_empty() {
        policy.provider_order.clone()
    } else {
        ProviderId::default_waterfall(media_kind).to_vec()
    };
    let active_providers: Vec<ProviderId> = waterfall
        .into_iter()
        .filter(|p| cfg.enabled_providers.contains(p))
        .collect();

    if active_providers.is_empty() {
        finish_job(runtime, &job.id, "failed", Some("no enabled providers")).await;
        return false;
    }

    let Ok((_, provider_map)) = runtime.provider_bundle() else {
        finish_job(runtime, &job.id, "failed", Some("provider client error")).await;
        return false;
    };

    let mut all_candidates: Vec<MetadataCandidate> = Vec::new();
    let mut all_rate_limited = true;

    // Tier 1: Deterministic external IDs or ISBN first!
    for ext in &query.external_ids {
        if let Some(pid) = ProviderId::parse(&ext.provider)
            && active_providers.contains(&pid)
            && let Some(prov) = provider_map.get(&pid)
        {
            match prov.get_by_id(&ext.external_id).await {
                Ok(Some(mut cand)) => {
                    cand.confidence = 1.0;
                    all_candidates.push(cand);
                    all_rate_limited = false;
                    break;
                }
                Ok(None) => all_rate_limited = false,
                Err(MetadataError::RateLimited { .. }) => {}
                Err(err) => {
                    all_rate_limited = false;
                    tracing::debug!(provider = pid.as_str(), %err, "deterministic id lookup failed");
                }
            }
        }
    }

    if all_candidates.is_empty()
        && let Some(isbn) = query.isbn.as_deref()
    {
        for &pid in &active_providers {
            let Some(prov) = provider_map.get(&pid) else {
                continue;
            };
            if !prov.capabilities().supports_isbn {
                continue;
            }
            match prov.get_by_isbn(isbn).await {
                Ok(Some(mut cand)) => {
                    cand.confidence = 1.0;
                    all_candidates.push(cand);
                    all_rate_limited = false;
                    break;
                }
                Ok(None) => all_rate_limited = false,
                Err(MetadataError::RateLimited { .. }) => {}
                Err(err) => {
                    all_rate_limited = false;
                    tracing::debug!(provider = pid.as_str(), %err, "isbn lookup failed");
                }
            }
        }
    }

    // Tier 2: Waterfall fuzzy search across active providers
    if all_candidates.is_empty() {
        for &pid in &active_providers {
            let Some(prov) = provider_map.get(&pid) else {
                continue;
            };
            match prov.search(&query).await {
                Ok(cands) => {
                    all_rate_limited = false;
                    let decision =
                        evaluate_candidates(&query, cands.clone(), cfg.auto_match_threshold);
                    if let MatchDecision::AutoMatch(best) = decision {
                        all_candidates = vec![*best];
                        break;
                    }
                    all_candidates.extend(cands);
                }
                Err(MetadataError::RateLimited { .. }) => {}
                Err(MetadataError::NotConfigured { .. }) => {
                    all_rate_limited = false;
                }
                Err(err) => {
                    all_rate_limited = false;
                    tracing::debug!(provider = pid.as_str(), %err, "provider search failed");
                }
            }
        }
    }

    if all_candidates.is_empty() && all_rate_limited {
        // Re-queue politely and pause briefly so we don't spin while providers are parked.
        let _ = sqlx::query(
            "UPDATE metadata_match_jobs SET state = 'pending', updated_at = ?1 WHERE id = ?2",
        )
        .bind(now_ms())
        .bind(&job.id)
        .execute(&runtime.databases.library_write)
        .await;
        emit_progress(runtime, job, &title, "rate_limited", None).await;
        tokio::time::sleep(Duration::from_secs(10)).await;
        return false;
    }

    let decision = evaluate_candidates(&query, all_candidates, cfg.auto_match_threshold);
    let cooldown_ms = i64::from(cfg.retry_cooldown_days.max(1)) * 86_400_000;
    let now = now_ms();

    match decision {
        MatchDecision::AutoMatch(best) => {
            match apply_candidate(
                runtime,
                job.target_kind,
                &job.target_id,
                &best,
                &policy,
                false,
            )
            .await
            {
                Ok(_) => {
                    finish_job(runtime, &job.id, "done", None).await;
                    emit_progress(
                        runtime,
                        job,
                        &title,
                        "matched",
                        Some(best.provider.as_str()),
                    )
                    .await;
                    true
                }
                Err(err) => {
                    let msg = err.to_string();
                    finish_job(runtime, &job.id, "failed", Some(&msg)).await;
                    emit_progress(runtime, job, &title, "failed", None).await;
                    false
                }
            }
        }
        MatchDecision::NeedsReview(mut candidates) => {
            candidates.sort_by(|a, b| {
                b.confidence
                    .partial_cmp(&a.confidence)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            candidates.retain(|c| c.confidence.is_finite() && c.confidence >= 0.10);
            candidates.truncate(25);
            let snapshot = serde_json::to_string(&candidates).ok();
            mark_target_unmatched(runtime, job, "needs_review", now, now + cooldown_ms).await;
            finish_job_with_candidates(runtime, &job.id, "needs_review", None, snapshot.as_deref())
                .await;
            emit_progress(runtime, job, &title, "needs_review", None).await;
            false
        }
        MatchDecision::NotFound => {
            mark_target_unmatched(runtime, job, "not_found", now, now + cooldown_ms).await;
            finish_job(runtime, &job.id, "done", None).await;
            emit_progress(runtime, job, &title, "not_found", None).await;
            false
        }
    }
}

async fn build_query_and_policy(
    runtime: &MetadataRuntime,
    job: &ClaimedJob,
    default_policy: &MatchPolicy,
) -> Result<(MatchQuery, MatchPolicy, String), sqlx::Error> {
    let lib_row =
        sqlx::query("SELECT media_type, match_policy_json FROM library_roots WHERE id = ?1")
            .bind(&job.library_id)
            .fetch_one(&runtime.databases.library_read)
            .await?;
    let media_raw: String = lib_row.try_get("media_type")?;
    let policy_raw: String = lib_row.try_get("match_policy_json")?;
    let policy: MatchPolicy = if policy_raw.trim() == "{}" || policy_raw.trim().is_empty() {
        default_policy.clone()
    } else {
        serde_json::from_str(&policy_raw).unwrap_or_else(|_| default_policy.clone())
    };
    let media_kind = MediaKind::parse(&media_raw);

    let (title, author, isbn, fs_hint) = match job.target_kind {
        TargetKind::Series => {
            let row = sqlx::query("SELECT title, author FROM series WHERE id = ?1")
                .bind(&job.target_id)
                .fetch_one(&runtime.databases.library_read)
                .await?;
            let title: String = row.try_get("title")?;
            let author: Option<String> = row.try_get("author")?;
            let sample =
                sqlx::query("SELECT isbn, fs_path FROM works WHERE series_id = ?1 LIMIT 1")
                    .bind(&job.target_id)
                    .fetch_optional(&runtime.databases.library_read)
                    .await?;
            let isbn = sample
                .as_ref()
                .and_then(|r| r.try_get::<Option<String>, _>("isbn").ok().flatten());
            let fs_path = sample
                .as_ref()
                .and_then(|r| r.try_get::<String, _>("fs_path").ok())
                .unwrap_or_default();
            (title, author, isbn, fs_path)
        }
        TargetKind::Work => {
            let row = sqlx::query("SELECT title, author, isbn, fs_path FROM works WHERE id = ?1")
                .bind(&job.target_id)
                .fetch_one(&runtime.databases.library_read)
                .await?;
            (
                row.try_get("title")?,
                row.try_get("author")?,
                row.try_get("isbn")?,
                row.try_get("fs_path")?,
            )
        }
    };

    let mut external_ids: Vec<ExternalId> = sqlx::query(
        "SELECT provider, external_id, url FROM metadata_external_ids \
         WHERE target_kind = ?1 AND target_id = ?2",
    )
    .bind(job.target_kind.as_str())
    .bind(&job.target_id)
    .fetch_all(&runtime.databases.library_read)
    .await?
    .into_iter()
    .filter_map(|r| {
        Some(ExternalId {
            provider: r.try_get("provider").ok()?,
            external_id: r.try_get("external_id").ok()?,
            url: r.try_get("url").ok().flatten(),
        })
    })
    .collect();

    // Also extract Jellyfin-style folder tags like `[alid-30002]` from `fs_path`.
    for ext in extract_ids_from_text(&fs_hint) {
        if !external_ids
            .iter()
            .any(|e| e.provider == ext.provider && e.external_id == ext.external_id)
        {
            external_ids.push(ext);
        }
    }

    let query = MatchQuery {
        title: title.clone(),
        author,
        media_kind,
        isbn,
        external_ids,
        ..MatchQuery::default()
    };
    Ok((query, policy, title))
}

async fn mark_target_unmatched(
    runtime: &MetadataRuntime,
    job: &ClaimedJob,
    status: &str,
    now: i64,
    next_retry_at: i64,
) {
    let sql = match job.target_kind {
        TargetKind::Series => {
            "UPDATE series SET match_status = ?1, last_match_attempt_at = ?2, \
             next_match_retry_at = ?3 WHERE id = ?4"
        }
        TargetKind::Work => {
            "UPDATE works SET match_status = ?1, last_match_attempt_at = ?2, \
             next_match_retry_at = ?3 WHERE id = ?4"
        }
    };
    let _ = sqlx::query(sql)
        .bind(status)
        .bind(now)
        .bind(next_retry_at)
        .bind(&job.target_id)
        .execute(&runtime.databases.library_write)
        .await;
}

async fn finish_job(runtime: &MetadataRuntime, job_id: &str, state: &str, error: Option<&str>) {
    finish_job_with_candidates(runtime, job_id, state, error, None).await;
}

async fn finish_job_with_candidates(
    runtime: &MetadataRuntime,
    job_id: &str,
    state: &str,
    error: Option<&str>,
    candidates_json: Option<&str>,
) {
    let _ = sqlx::query(
        "UPDATE metadata_match_jobs \
         SET state = ?1, last_error = ?2, candidates_json = ?3, updated_at = ?4 \
         WHERE id = ?5",
    )
    .bind(state)
    .bind(error)
    .bind(candidates_json)
    .bind(now_ms())
    .bind(job_id)
    .execute(&runtime.databases.library_write)
    .await;
    runtime.databases.bump_write_epoch();
}

async fn emit_progress(
    runtime: &MetadataRuntime,
    job: &ClaimedJob,
    title: &str,
    status: &str,
    provider: Option<&str>,
) {
    let pending: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM metadata_match_jobs WHERE state = 'pending'")
            .fetch_one(&runtime.databases.library_read)
            .await
            .unwrap_or(0);
    runtime.events.publish_metadata_match(MetadataMatchNotice {
        kind: "metadata_match",
        target_kind: job.target_kind.as_str().to_owned(),
        target_id: job.target_id.clone(),
        title: title.to_owned(),
        status: status.to_owned(),
        provider: provider.map(str::to_owned),
        pending,
    });
}

async fn refresh_search_indexes(runtime: &MetadataRuntime) {
    if let Err(err) = search::rebuild_from_library(&runtime.databases.library_write).await {
        tracing::warn!(%err, "failed to rebuild FTS5 after metadata match batch");
    }
    let budget = search::budget_bytes(u64::from(runtime.config.search.nucleo_budget_mib));
    if let Ok(catalog) = search::build_catalog(&runtime.databases.library_read, budget).await {
        runtime.catalog.swap(catalog);
    }
}
