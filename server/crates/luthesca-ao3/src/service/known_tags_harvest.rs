//! Harvesting and transactional upsert helpers for `ao3_known_tags.db`.

use std::collections::HashMap;

use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};

use crate::consts::KNOWN_TAGS_IMPORT_MAX_BYTES;
use crate::db::{CheckpointMode, TempSqliteFile};
use crate::error::{Ao3Error, Result};
use crate::parser::lists::{LiveFandom, LiveTagHit};
use crate::parser::search::{LiveTagFacets, LiveWork};
use crate::parser::work::WorkPage;
use crate::time::now_secs;

use super::Ao3Service;
use super::browse::AutocompleteHit;
use super::known_tags::{
    KnownTagInput, KnownTagsImportReport, normalize_tag_kind, sanitize_tag_name,
};

const SQLITE_MAGIC: &[u8; 16] = b"SQLite format 3\0";

struct MergedTag {
    kind: &'static str,
    name_lower: String,
    name: String,
    canonical: bool,
    canonical_name: Option<String>,
    work_count: Option<u64>,
    use_count: u64,
    source: String,
}

impl Ao3Service {
    /// Batch-upserts valid public AO3 tags into `ao3_known_tags` inside a
    /// single SQLite transaction, returning the count of unique valid tags upserted.
    pub(crate) async fn record_known_tags(&self, inputs: &[KnownTagInput<'_>]) -> Result<usize> {
        if inputs.is_empty() {
            return Ok(0);
        }

        let mut merged: HashMap<(&'static str, String), MergedTag> = HashMap::new();
        for input in inputs {
            let Some(name) = sanitize_tag_name(input.name) else {
                continue;
            };
            let kind = normalize_tag_kind(input.kind);
            let name_lower = name.to_lowercase();
            let canon_name = input
                .canonical_name
                .and_then(sanitize_tag_name)
                .filter(|c| !c.eq_ignore_ascii_case(name))
                .map(str::to_string);

            merged
                .entry((kind, name_lower.clone()))
                .and_modify(|entry| {
                    if input.canonical && !entry.canonical {
                        entry.canonical = true;
                        entry.name = name.to_string();
                        entry.source = input.source.to_string();
                    }
                    if canon_name.is_some() {
                        entry.canonical_name.clone_from(&canon_name);
                    }
                    if let Some(wc) = input.work_count {
                        entry.work_count = Some(wc);
                    }
                    entry.use_count = entry.use_count.saturating_add(1);
                })
                .or_insert_with(|| MergedTag {
                    kind,
                    name_lower,
                    name: name.to_string(),
                    canonical: input.canonical,
                    canonical_name: canon_name,
                    work_count: input.work_count,
                    use_count: 1,
                    source: input.source.to_string(),
                });
        }

        if merged.is_empty() {
            return Ok(0);
        }

        let now = now_secs();
        let mut tx = self
            .known_tags_db
            .pool()
            .begin()
            .await
            .map_err(|e| Ao3Error::Db(format!("begin known_tags tx: {e}")))?;

        for item in merged.values() {
            sqlx::query(
                "INSERT INTO ao3_known_tags \
                 (kind, name_lower, name, canonical, canonical_name, work_count, use_count, \
                  source, first_seen_at, last_seen_at) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?) \
                 ON CONFLICT(kind, name_lower) DO UPDATE SET \
                     name = CASE \
                         WHEN excluded.canonical > ao3_known_tags.canonical THEN excluded.name \
                         ELSE ao3_known_tags.name \
                     END, \
                     canonical = MAX(ao3_known_tags.canonical, excluded.canonical), \
                     canonical_name = COALESCE(excluded.canonical_name, ao3_known_tags.canonical_name), \
                     work_count = COALESCE(excluded.work_count, ao3_known_tags.work_count), \
                     use_count = ao3_known_tags.use_count + excluded.use_count, \
                     source = CASE \
                         WHEN excluded.canonical > ao3_known_tags.canonical THEN excluded.source \
                         ELSE ao3_known_tags.source \
                     END, \
                     last_seen_at = MAX(ao3_known_tags.last_seen_at, excluded.last_seen_at)",
            )
            .bind(item.kind)
            .bind(&item.name_lower)
            .bind(&item.name)
            .bind(i64::from(item.canonical))
            .bind(&item.canonical_name)
            .bind(item.work_count.and_then(|v| i64::try_from(v).ok()))
            .bind(i64::try_from(item.use_count).unwrap_or(1))
            .bind(&item.source)
            .bind(now)
            .bind(now)
            .execute(&mut *tx)
            .await
            .map_err(|e| Ao3Error::Db(format!("upsert ao3_known_tags: {e}")))?;

            if item.kind != "tag" {
                sqlx::query(
                    "DELETE FROM ao3_known_tags \
                     WHERE kind = 'tag' AND name_lower = ? AND canonical_name IS NULL",
                )
                .bind(&item.name_lower)
                .execute(&mut *tx)
                .await
                .map_err(|e| Ao3Error::Db(format!("prune generic known_tag: {e}")))?;
            }
        }

        let upserted = merged.len();
        tx.commit()
            .await
            .map_err(|e| Ao3Error::Db(format!("commit known_tags tx: {e}")))?;
        Ok(upserted)
    }

    /// Harvests tags from a cached `WorkPage` if and only if it is public.
    pub(crate) async fn harvest_work_page_tags(&self, work: &WorkPage) {
        if work.restricted {
            return;
        }
        let mut batch = Vec::new();
        push_tag_slice(&mut batch, "fandom", &work.fandoms, false, "work");
        push_tag_slice(
            &mut batch,
            "relationship",
            &work.relationships,
            false,
            "work",
        );
        push_tag_slice(&mut batch, "character", &work.characters, false, "work");
        push_tag_slice(&mut batch, "freeform", &work.additional_tags, false, "work");
        push_tag_slice(&mut batch, "pseud", &work.authors, false, "work");
        let _ = self.record_known_tags(&batch).await;
    }

    /// Harvests tags from public `LiveWork` listings and optional sidebar facets.
    pub(crate) async fn harvest_live_works_tags(
        &self,
        works: &[LiveWork],
        facets: Option<&LiveTagFacets>,
        source: &str,
    ) {
        let mut batch = Vec::new();
        let has_restricted = works.iter().any(|w| w.restricted);
        for work in works {
            if work.restricted {
                continue;
            }
            push_tag_slice(&mut batch, "fandom", &work.fandoms, false, source);
            push_tag_slice(
                &mut batch,
                "relationship",
                &work.relationships,
                false,
                source,
            );
            push_tag_slice(&mut batch, "character", &work.characters, false, source);
            push_tag_slice(&mut batch, "freeform", &work.additional_tags, false, source);
            push_tag_slice(&mut batch, "pseud", &work.authors, false, source);
        }
        // Defense-in-depth: never harvest facets if any work on the page was restricted
        // (synthesized/sidebar facets may include tags from restricted works).
        if !has_restricted && let Some(facets) = facets {
            for (kind, group) in [
                ("fandom", &facets.fandoms),
                ("relationship", &facets.relationships),
                ("character", &facets.characters),
                ("freeform", &facets.freeforms),
            ] {
                for f in group {
                    batch.push(KnownTagInput {
                        kind,
                        name: &f.name,
                        canonical: false,
                        canonical_name: None,
                        work_count: None,
                        source,
                    });
                }
            }
        }
        let _ = self.record_known_tags(&batch).await;
    }

    /// Harvests canonical autocomplete suggestions returned by AO3.
    pub(crate) async fn harvest_autocomplete_hits(&self, kind: &str, hits: &[AutocompleteHit]) {
        let batch: Vec<KnownTagInput<'_>> = hits
            .iter()
            .map(|hit| KnownTagInput {
                kind,
                name: &hit.name,
                canonical: true,
                canonical_name: None,
                work_count: None,
                source: "autocomplete",
            })
            .collect();
        let _ = self.record_known_tags(&batch).await;
    }

    /// Harvests tag search hits returned by AO3 `/tags/search`.
    pub(crate) async fn harvest_tag_search_hits(&self, hits: &[LiveTagHit]) {
        let batch: Vec<KnownTagInput<'_>> = hits
            .iter()
            .map(|hit| KnownTagInput {
                kind: &hit.kind,
                name: &hit.name,
                canonical: hit.canonical,
                canonical_name: None,
                work_count: Some(hit.count),
                source: "tag_search",
            })
            .collect();
        let _ = self.record_known_tags(&batch).await;
    }

    /// Harvests fandoms from `/media` or `/media/<slug>/fandoms`.
    pub(crate) async fn harvest_fandoms(&self, fandoms: &[LiveFandom]) {
        let batch: Vec<KnownTagInput<'_>> = fandoms
            .iter()
            .map(|fandom| KnownTagInput {
                kind: "fandom",
                name: &fandom.name,
                canonical: true,
                canonical_name: None,
                work_count: fandom.count,
                source: "fandom_directory",
            })
            .collect();
        let _ = self.record_known_tags(&batch).await;
    }

    /// Harvests a validated tag or synonym->canonical redirect observed on
    /// `/tags/<tag>/works`.
    pub(crate) async fn harvest_tag_resolution(&self, requested: &str, canonical: Option<&str>) {
        let mut batch = Vec::new();
        if let Some(canon) = canonical.and_then(sanitize_tag_name) {
            if !canon.eq_ignore_ascii_case(requested.trim()) {
                batch.push(KnownTagInput {
                    kind: "tag",
                    name: requested,
                    canonical: false,
                    canonical_name: Some(canon),
                    work_count: None,
                    source: "tag_redirect",
                });
            }
            batch.push(KnownTagInput {
                kind: "tag",
                name: canon,
                canonical: true,
                canonical_name: None,
                work_count: None,
                source: "tag_redirect",
            });
        } else {
            batch.push(KnownTagInput {
                kind: "tag",
                name: requested,
                canonical: true,
                canonical_name: None,
                work_count: None,
                source: "tag_works",
            });
        }
        let _ = self.record_known_tags(&batch).await;
    }

    /// Lazily seeds `ao3_known_tags.db` once per service lifecycle from any
    /// pre-existing public cached rows in `ao3_works` (concurrent callers wait
    /// on the `OnceCell` so backfill completes deterministically).
    pub(crate) async fn ensure_known_tags_backfilled(&self) {
        let _ = self
            .known_tags_backfilled
            .get_or_init(|| async {
                let existing_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ao3_known_tags")
                    .fetch_one(self.known_tags_db.pool())
                    .await
                    .unwrap_or(0);
                if existing_count > 0 {
                    return;
                }
                let Ok(public_works) = self.load_visible_cached_meta(None).await else {
                    return;
                };
                if public_works.is_empty() {
                    return;
                }
                let mut batch = Vec::new();
                for item in &public_works {
                    let s = &item.summary;
                    push_tag_slice(&mut batch, "fandom", &s.fandoms, false, "work");
                    push_tag_slice(&mut batch, "relationship", &s.relationships, false, "work");
                    push_tag_slice(&mut batch, "character", &s.characters, false, "work");
                    push_tag_slice(&mut batch, "freeform", &s.additional_tags, false, "work");
                    push_tag_slice(&mut batch, "pseud", &s.authors, false, "work");
                }
                let _ = self.record_known_tags(&batch).await;
            })
            .await;
    }

    /// Validates and merges a shared `ao3_known_tags.db` SQLite file into this
    /// server's `ao3_known_tags.db` without deleting existing tags.
    pub async fn import_known_tags_db(&self, bytes: &[u8]) -> Result<KnownTagsImportReport> {
        if bytes.len() < SQLITE_MAGIC.len() || &bytes[..16] != SQLITE_MAGIC {
            return Err(Ao3Error::Validation(
                "file is not a valid SQLite 3 database".into(),
            ));
        }
        if bytes.len() > KNOWN_TAGS_IMPORT_MAX_BYTES {
            return Err(Ao3Error::Validation(
                "known tags database exceeds maximum import size".into(),
            ));
        }

        let tmp = TempSqliteFile::write_private("known-tags-import", bytes.to_vec()).await?;

        // Open read-only + immutable so directly copied WAL-mode `.db` files
        // work without `-shm`, and disable `trusted_schema` on untrusted uploads.
        let opts = SqliteConnectOptions::new()
            .filename(tmp.path())
            .read_only(true)
            .immutable(true)
            .pragma("trusted_schema", "OFF");
        let src_pool = match SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
        {
            Ok(pool) => pool,
            Err(e) => {
                tmp.cleanup().await;
                return Err(Ao3Error::Validation(format!(
                    "could not open SQLite file: {e}"
                )));
            }
        };

        let schema_sql: Option<(Option<String>,)> = sqlx::query_as(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'ao3_known_tags'",
        )
        .fetch_optional(&src_pool)
        .await
        .map_err(|e| Ao3Error::Validation(format!("could not inspect SQLite schema: {e}")))?;
        let valid_table = schema_sql.and_then(|(s,)| s).is_some_and(|s| {
            !s.trim_start()
                .to_ascii_uppercase()
                .starts_with("CREATE VIRTUAL")
        });
        if !valid_table {
            src_pool.close().await;
            tmp.cleanup().await;
            return Err(Ao3Error::Validation(
                "database does not contain a valid ao3_known_tags table".into(),
            ));
        }

        // Stream rows in bounded 2,000-row keyset pages so large imports stay
        // strictly bounded in memory.
        let mut imported = 0usize;
        let mut last_rowid: i64 = 0;
        loop {
            #[expect(
                clippy::type_complexity,
                reason = "SQLite import projection for ao3_known_tags"
            )]
            let page: Vec<(
                i64,
                String,
                String,
                i64,
                Option<String>,
                Option<i64>,
                String,
            )> = match sqlx::query_as(
                "SELECT rowid, kind, name, canonical, canonical_name, work_count, source \
                     FROM ao3_known_tags \
                     WHERE rowid > ? \
                     ORDER BY rowid ASC \
                     LIMIT 2000",
            )
            .bind(last_rowid)
            .fetch_all(&src_pool)
            .await
            {
                Ok(rows) => rows,
                Err(e) => {
                    src_pool.close().await;
                    tmp.cleanup().await;
                    return Err(Ao3Error::Validation(format!(
                        "invalid ao3_known_tags schema: {e}"
                    )));
                }
            };
            if page.is_empty() {
                break;
            }
            if let Some((rid, ..)) = page.last() {
                last_rowid = *rid;
            }
            let batch: Vec<KnownTagInput<'_>> = page
                .iter()
                .map(
                    |(_, kind, name, canonical, canonical_name, work_count, source)| {
                        KnownTagInput {
                            kind,
                            name,
                            canonical: *canonical != 0,
                            canonical_name: canonical_name.as_deref(),
                            work_count: work_count.and_then(|v| u64::try_from(v).ok()),
                            source: if source.trim().is_empty() {
                                "import"
                            } else {
                                source.as_str()
                            },
                        }
                    },
                )
                .collect();
            let accepted = match self.record_known_tags(&batch).await {
                Ok(n) => n,
                Err(err) => {
                    src_pool.close().await;
                    tmp.cleanup().await;
                    return Err(err);
                }
            };
            imported = imported.saturating_add(accepted);
        }

        src_pool.close().await;
        tmp.cleanup().await;

        let _ = self
            .known_tags_db
            .checkpoint(CheckpointMode::Truncate)
            .await;

        let total_i64: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ao3_known_tags")
            .fetch_one(self.known_tags_db.pool())
            .await
            .map_err(|e| Ao3Error::Db(format!("count ao3_known_tags after import: {e}")))?;

        Ok(KnownTagsImportReport {
            imported,
            total: usize::try_from(total_i64.max(0)).unwrap_or(0),
        })
    }
}

fn push_tag_slice<'a>(
    batch: &mut Vec<KnownTagInput<'a>>,
    kind: &'static str,
    values: &'a [String],
    canonical: bool,
    source: &'a str,
) {
    for value in values {
        batch.push(KnownTagInput {
            kind,
            name: value,
            canonical,
            canonical_name: None,
            work_count: None,
            source,
        });
    }
}
