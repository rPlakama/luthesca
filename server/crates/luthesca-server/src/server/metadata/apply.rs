//! Applies a matched [`MetadataCandidate`] to a `series` or `work`,
//! respecting field locks, overwrite policies, and Luthesca's local cover pipeline.

use std::collections::HashSet;

use anyhow::{Context, Result};
use luthesca_metadata::{MatchPolicy, MetadataCandidate, TargetKind, fetch_cover_image};
use sqlx::Row;

use super::runtime::MetadataRuntime;
use crate::formats::CoverImage;
use crate::server::admin::write as scan_write;
use crate::server::services::now_ms;

/// Summary of what changed when applying a candidate.
#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct ApplyOutcome {
    pub cover_updated: bool,
    pub summary_updated: bool,
    pub author_updated: bool,
    pub tags_added: usize,
    pub status_year_updated: bool,
}

/// Applies `candidate` to `(target_kind, target_id)` under `policy`.
///
/// When `force_unlocked` is `true` (explicit admin manual Match), unlocked fields
/// are overwritten even if the policy is fill-only; locked fields are still respected
/// unless explicitly unlocked first.
pub(crate) async fn apply_candidate(
    runtime: &MetadataRuntime,
    target_kind: TargetKind,
    target_id: &str,
    candidate: &MetadataCandidate,
    policy: &MatchPolicy,
    force_unlocked: bool,
) -> Result<ApplyOutcome> {
    let mut outcome = ApplyOutcome::default();
    let now = now_ms();

    let (existing_author, existing_summary, existing_cover, locked_all, locked_fields) =
        load_target_state(runtime, target_kind, target_id).await?;
    if locked_all && !force_unlocked {
        return Ok(outcome);
    }

    let is_locked = |field: &str| locked_fields.contains(field);
    let allow = |fetch: bool, overwrite: bool, has_existing: bool, field: &str| {
        !is_locked(field) && fetch && (force_unlocked || overwrite || !has_existing)
    };

    // 1. Cover download -> existing CoverStore + media.db + M3 palette pipeline!
    // Whenever a metadata match provides a cover and the cover field is not
    // locked, prefer the matched cover over extracted file covers.
    let mut new_cover_id: Option<String> = None;
    if allow(policy.fetch_cover, true, existing_cover.is_some(), "cover")
        && let Some(url) = candidate.cover_url.as_deref()
        && let Some(store) = runtime.covers.as_ref()
        && let Ok((ctx, _)) = runtime.provider_bundle()
    {
        match fetch_cover_image(&ctx.user_agent, url, Some(candidate.provider)).await {
            Ok(fetched) => {
                let options = scan_write::cover_options(&runtime.config);
                let cover_key = format!("meta:{}:{target_id}", target_kind.as_str());
                let cover = CoverImage::new(fetched.bytes, fetched.mime);
                match scan_write::write_cover(
                    &runtime.databases.media,
                    store,
                    &options,
                    &cover_key,
                    cover,
                )
                .await
                {
                    Ok(Some(art)) => {
                        new_cover_id = Some(art.hash);
                        outcome.cover_updated = true;
                    }
                    Ok(None) => {}
                    Err(err) => {
                        tracing::warn!(%err, target_id, "failed to store matched cover");
                    }
                }
            }
            Err(err) => {
                tracing::warn!(%err, target_id, "failed to download matched cover");
            }
        }
    }

    let next_author = if allow(
        policy.fetch_author,
        policy.overwrite_author,
        existing_author.is_some(),
        "author",
    ) && candidate.author.is_some()
    {
        outcome.author_updated = true;
        candidate.author.clone()
    } else {
        existing_author
    };

    let next_summary = if allow(
        policy.fetch_summary,
        policy.overwrite_summary,
        existing_summary.is_some(),
        "summary",
    ) && candidate.summary.is_some()
    {
        outcome.summary_updated = true;
        candidate.summary.clone()
    } else {
        existing_summary
    };

    let next_cover = new_cover_id.or(existing_cover);
    let update_status_year = !is_locked("status") && policy.fetch_status_year;
    if update_status_year && (candidate.status.is_some() || candidate.release_year.is_some()) {
        outcome.status_year_updated = true;
    }

    let alt_titles_json =
        serde_json::to_string(&candidate.alt_titles).unwrap_or_else(|_| "[]".to_owned());

    let mut tx = runtime.databases.library_write.begin().await?;
    match target_kind {
        TargetKind::Series => {
            sqlx::query(
                "UPDATE series SET author = ?1, summary = ?2, cover_id = ?3, \
                 status = CASE WHEN ?4 THEN COALESCE(?5, status) ELSE status END, \
                 release_year = CASE WHEN ?4 THEN COALESCE(?6, release_year) ELSE release_year END, \
                 alt_titles_json = ?7, \
                 match_status = 'matched', match_provider = ?8, match_external_id = ?9, \
                 match_confidence = ?10, matched_at = ?11, last_match_attempt_at = ?11, \
                 next_match_retry_at = NULL, updated_at = ?11 \
                 WHERE id = ?12",
            )
            .bind(next_author.as_deref())
            .bind(next_summary.as_deref())
            .bind(next_cover.as_deref())
            .bind(update_status_year)
            .bind(candidate.status.map(luthesca_metadata::PublicationStatus::as_str))
            .bind(candidate.release_year)
            .bind(&alt_titles_json)
            .bind(candidate.provider.as_str())
            .bind(&candidate.external_id)
            .bind(candidate.confidence)
            .bind(now)
            .bind(target_id)
            .execute(&mut *tx)
            .await
            .context("update matched series")?;

            // Backfill missing author/summary/cover on member works that aren't locked.
            if next_author.is_some() || next_summary.is_some() || next_cover.is_some() {
                let _ = sqlx::query(
                    "UPDATE works SET \
                     author = COALESCE(author, ?1), \
                     summary = COALESCE(summary, ?2), \
                     release_year = COALESCE(release_year, ?3), \
                     cover_id = COALESCE(cover_id, ?4) \
                     WHERE series_id = ?5 AND metadata_locked = 0",
                )
                .bind(next_author.as_deref())
                .bind(next_summary.as_deref())
                .bind(candidate.release_year)
                .bind(next_cover.as_deref())
                .bind(target_id)
                .execute(&mut *tx)
                .await;
            }
        }
        TargetKind::Work => {
            sqlx::query(
                "UPDATE works SET author = ?1, summary = ?2, cover_id = ?3, \
                 release_year = CASE WHEN ?4 THEN COALESCE(?5, release_year) ELSE release_year END, \
                 match_status = 'matched', match_provider = ?6, match_external_id = ?7, \
                 match_confidence = ?8, matched_at = ?9, last_match_attempt_at = ?9, \
                 next_match_retry_at = NULL, updated_at = ?9 \
                 WHERE id = ?10",
            )
            .bind(next_author.as_deref())
            .bind(next_summary.as_deref())
            .bind(next_cover.as_deref())
            .bind(update_status_year)
            .bind(candidate.release_year)
            .bind(candidate.provider.as_str())
            .bind(&candidate.external_id)
            .bind(candidate.confidence)
            .bind(now)
            .bind(target_id)
            .execute(&mut *tx)
            .await
            .context("update matched work")?;
        }
    }

    // 2. Tags (series_tags and/or work_tags)
    if !is_locked("tags") && policy.fetch_tags && !candidate.tags.is_empty() {
        let replace_tags = force_unlocked || policy.overwrite_tags;
        if replace_tags {
            match target_kind {
                TargetKind::Series => {
                    sqlx::query("DELETE FROM series_tags WHERE series_id = ?1")
                        .bind(target_id)
                        .execute(&mut *tx)
                        .await?;
                }
                TargetKind::Work => {
                    sqlx::query("DELETE FROM work_tags WHERE work_id = ?1")
                        .bind(target_id)
                        .execute(&mut *tx)
                        .await?;
                }
            }
        }

        let member_work_ids: Vec<String> = match target_kind {
            TargetKind::Series => sqlx::query_scalar(
                "SELECT id FROM works WHERE series_id = ?1 AND metadata_locked = 0",
            )
            .bind(target_id)
            .fetch_all(&mut *tx)
            .await
            .unwrap_or_default(),
            TargetKind::Work => vec![target_id.to_owned()],
        };

        for tag in &candidate.tags {
            let name = tag.name.trim();
            if name.is_empty() || name.chars().count() > 128 {
                continue;
            }
            let kind = match tag.kind.as_str() {
                "genre" | "theme" | "demographic" | "fandom" | "author" | "character"
                | "custom" => tag.kind.as_str(),
                _ => "genre",
            };
            sqlx::query(
                "INSERT INTO tags (kind, name) VALUES (?1, ?2) ON CONFLICT(kind, name) DO NOTHING",
            )
            .bind(kind)
            .bind(name)
            .execute(&mut *tx)
            .await?;
            let Some(tag_id) =
                sqlx::query_scalar::<_, i64>("SELECT id FROM tags WHERE kind = ?1 AND name = ?2")
                    .bind(kind)
                    .bind(name)
                    .fetch_optional(&mut *tx)
                    .await?
            else {
                continue;
            };
            if target_kind == TargetKind::Series {
                let res = sqlx::query(
                    "INSERT OR IGNORE INTO series_tags (series_id, tag_id) VALUES (?1, ?2)",
                )
                .bind(target_id)
                .bind(tag_id)
                .execute(&mut *tx)
                .await?;
                if res.rows_affected() > 0 {
                    outcome.tags_added += 1;
                }
            }
            for wid in &member_work_ids {
                let res = sqlx::query(
                    "INSERT OR IGNORE INTO work_tags (work_id, tag_id) VALUES (?1, ?2)",
                )
                .bind(wid)
                .bind(tag_id)
                .execute(&mut *tx)
                .await?;
                if target_kind == TargetKind::Work && res.rows_affected() > 0 {
                    outcome.tags_added += 1;
                }
            }
        }
    }

    // 3. Cross-provider external IDs
    for ext in &candidate.external_ids {
        let _ = sqlx::query(
            "INSERT INTO metadata_external_ids (target_kind, target_id, provider, external_id, url) \
             VALUES (?1, ?2, ?3, ?4, ?5) \
             ON CONFLICT(target_kind, target_id, provider) \
             DO UPDATE SET external_id = excluded.external_id, url = COALESCE(excluded.url, metadata_external_ids.url)",
        )
        .bind(target_kind.as_str())
        .bind(target_id)
        .bind(&ext.provider)
        .bind(&ext.external_id)
        .bind(ext.url.as_deref())
        .execute(&mut *tx)
        .await;
    }

    // 4. Clear any pending/needs_review match job for this target.
    let _ = sqlx::query(
        "UPDATE metadata_match_jobs \
         SET state = 'done', candidates_json = NULL, last_error = NULL, updated_at = ?1 \
         WHERE target_kind = ?2 AND target_id = ?3",
    )
    .bind(now)
    .bind(target_kind.as_str())
    .bind(target_id)
    .execute(&mut *tx)
    .await;

    tx.commit().await?;
    runtime.databases.bump_write_epoch();
    Ok(outcome)
}

async fn load_target_state(
    runtime: &MetadataRuntime,
    target_kind: TargetKind,
    target_id: &str,
) -> Result<(
    Option<String>,
    Option<String>,
    Option<String>,
    bool,
    HashSet<String>,
)> {
    let sql = match target_kind {
        TargetKind::Series => {
            "SELECT author, summary, cover_id, metadata_locked, locked_fields_json \
             FROM series WHERE id = ?1"
        }
        TargetKind::Work => {
            "SELECT author, summary, cover_id, metadata_locked, locked_fields_json \
             FROM works WHERE id = ?1"
        }
    };
    let row = sqlx::query(sql)
        .bind(target_id)
        .fetch_one(&runtime.databases.library_read)
        .await
        .context("load target metadata state")?;
    let author: Option<String> = row.try_get("author")?;
    let summary: Option<String> = row.try_get("summary")?;
    let cover_id: Option<String> = row.try_get("cover_id")?;
    let locked_all = row.try_get::<i64, _>("metadata_locked")? != 0;
    let raw_fields: String = row.try_get("locked_fields_json")?;
    let fields: HashSet<String> = serde_json::from_str(&raw_fields).unwrap_or_default();
    Ok((author, summary, cover_id, locked_all, fields))
}
