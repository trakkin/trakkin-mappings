use std::collections::{BTreeMap, BTreeSet};

use sqlx::{Postgres, QueryBuilder, Row, Transaction, types::Json};
use trakkin_mappings_corpus::{Commit, CompactRevision, Corpus, Evaluated, MetadataEdit};
use trakkin_mappings_language::{Alignment, Digest, Interval, Meaning, Polarity, contradicts};

use super::{Index, Rebuild, Status, reference_hash};
use crate::{Error, Result};

const STEP_ASSERTIONS: i64 = 2048;

#[derive(Default)]
struct Pending {
    rows: Vec<(Digest, Evaluated)>,
    intervals: usize,
    source_counts: BTreeMap<String, i64>,
}

#[derive(Clone, Copy)]
pub enum Projection {
    Delta,
    Rebuild { discard_staged: bool },
}

impl Pending {
    fn count_sources<'a>(&mut self, sources: impl IntoIterator<Item = &'a str>, change: i64) {
        for source in sources {
            let count = self.source_counts.entry(source.to_owned()).or_default();
            *count += change;
            if *count == 0 {
                self.source_counts.remove(source);
            }
        }
    }
}

async fn track_references(
    tx: &mut Transaction<'_, Postgres>,
    generation: i64,
    ordinal: i64,
    ids: &[String],
) -> Result<()> {
    for chunk in ids.chunks(4096) {
        sqlx::query(
            "INSERT INTO corpus.reference_change (generation, reference_hash, ordinal)
             SELECT DISTINCT generation, reference_hash, $2 AS ordinal
             FROM corpus.native_reference
             WHERE generation = $1 AND id = ANY($3)
             ON CONFLICT (
                 generation, reference_hash) DO UPDATE SET ordinal = excluded.ordinal
             WHERE corpus.reference_change.ordinal < excluded.ordinal",
        )
        .bind(generation)
        .bind(ordinal)
        .bind(chunk)
        .execute(&mut **tx)
        .await?;
        sqlx::query(
            "WITH changed AS (
                 SELECT DISTINCT reference FROM corpus.native_reference
                 WHERE generation = $1 AND id = ANY($2)
             )

             DELETE FROM corpus.partly_mapped
             WHERE
                 left_reference IN (SELECT reference FROM changed)
                 OR right_reference IN (SELECT reference FROM changed)",
        )
        .bind(generation)
        .bind(chunk)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

impl Index {
    pub async fn refresh(
        &self,
        corpus: &mut Corpus,
        projection: Projection,
    ) -> Result<(Status, u64)> {
        let mut visible = self.status().await?.and_then(|status| status.visible);
        let mut staged = self.staged_rebuild().await?;
        let discard = matches!(
            projection,
            Projection::Rebuild {
                discard_staged: true
            }
        ) || staged.as_ref().is_some_and(|job| !job.compatible());
        if discard && let Some(job) = staged.take() {
            self.cancel_rebuild(&job).await?;
            corpus.retain_rebuild(job.target(), false)?;
        }
        let force_full = staged.is_none() && matches!(projection, Projection::Rebuild { .. });
        if let Some(job) = staged {
            let revision = corpus.compact_revision(None, Some(job.target()))?;
            corpus.retain_rebuild(job.target(), true)?;
            self.rebuild_compact(corpus, &revision, job.expected())
                .await?;
            corpus.retain_rebuild(job.target(), false)?;
            visible = Some(job.target().clone());
        }
        let revision =
            corpus.compact_revision(if force_full { None } else { visible.as_ref() }, None);
        if let Some((observed, _)) = corpus.observed() {
            self.observe(corpus.instance(), observed).await?;
        }
        let revision = revision?;
        if revision.is_full() {
            corpus.retain_rebuild(revision.target(), true)?;
            self.rebuild_compact(corpus, &revision, visible.as_ref())
                .await?;
            corpus.retain_rebuild(revision.target(), false)?;
        } else {
            self.publish_compact(corpus, &revision).await?;
        }
        let retired = self.retire().await?;
        Ok((self.status().await?.ok_or(Error::Unbound)?, retired))
    }

    pub async fn publish_compact(&self, corpus: &Corpus, revision: &CompactRevision) -> Result<()> {
        self.write(async |tx| self.apply_delta(tx, corpus, revision).await)
            .await
    }

    async fn apply_delta(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        corpus: &Corpus,
        revision: &CompactRevision,
    ) -> Result<()> {
        let base = revision
            .base()
            .ok_or(Error::Rebuild("compact delta requires a base"))?;
        let edits = revision
            .edits()
            .ok_or(Error::Rebuild("compact delta missing edits"))?;
        let pointer = self.claim(tx, &revision.manifest().instance).await?;
        if pointer.revision.as_ref() == Some(revision.target()) {
            return Ok(());
        }
        if pointer.revision.as_ref() != Some(base) {
            return Err(Error::Rebuild(
                "visible revision changed before compact validation",
            ));
        }
        let ordinal: i64 = sqlx::query_scalar(
            "INSERT INTO corpus.revision (generation, commit_id) VALUES ($1, $2)
             RETURNING ordinal",
        )
        .bind(pointer.generation)
        .bind(revision.target().as_str())
        .fetch_one(&mut **tx)
        .await?;
        let changed = revision.changed_ids().expect("compact delta");
        let ids = changed.iter().map(ToString::to_string).collect::<Vec<_>>();
        track_references(tx, pointer.generation, ordinal, &ids).await?;
        self.update_metadata(tx, pointer.generation, &edits.metadata)
            .await?;
        let Json(source_counts) = sqlx::query_scalar("SELECT source_counts FROM corpus.state")
            .fetch_one(&mut **tx)
            .await?;
        let mut pending = Pending {
            source_counts,
            ..Pending::default()
        };
        let removed = if edits.removed.is_empty() {
            0
        } else {
            sqlx::query(
                r#"
CREATE TEMP TABLE compact_removed (
    id text PRIMARY KEY, statement text NOT NULL
) ON COMMIT DROP
"#,
            )
            .execute(&mut **tx)
            .await?;
            let (ids, (paths, tokens)): (Vec<_>, (Vec<_>, Vec<_>)) = edits
                .removed
                .iter()
                .map(|(id, path, token)| (id.to_string(), (path.as_str(), token.to_string())))
                .unzip();
            let groups: Vec<(Vec<String>, i64)> = sqlx::query_as(
                "WITH removed AS (
                     DELETE FROM corpus.assertion a USING
                         unnest($2::text[], $3::text[], $4::text[]) AS old (id, path, token)
                     WHERE
                         a.generation = $1
                         AND (a.id, a.path, a.record_token) = (old.id, old.path, old.token)
                     RETURNING a.id, a.statement, a.sources
                 ),

                 saved AS (
                     INSERT INTO compact_removed SELECT id, statement FROM removed
                 )

                 SELECT sources, count(*) AS removed_count FROM removed GROUP BY sources",
            )
            .bind(pointer.generation)
            .bind(ids)
            .bind(paths)
            .bind(tokens)
            .fetch_all(&mut **tx)
            .await?;
            let mut removed = 0;
            for (sources, count) in groups {
                pending.count_sources(sources.iter().map(String::as_str), -count);
                removed += count;
            }
            if removed != edits.removed.len() as i64 {
                return Err(Error::Rebuild(
                    "affected Git records do not match the indexed base",
                ));
            }
            removed
        };
        let mut added = 0i64;
        for path in edits.added.keys() {
            added += self
                .compact_shard(tx, corpus, revision, path, pointer.generation, &mut pending)
                .await?;
        }
        self.flush(tx, pointer.generation, &mut pending).await?;
        track_references(tx, pointer.generation, ordinal, &ids).await?;
        let collision: bool = removed > 0
            && sqlx::query_scalar(
                r#"
SELECT
    EXISTS(
        SELECT 1 FROM compact_removed old JOIN corpus.assertion a USING (id)
        WHERE a.generation = $1 AND a.statement <> old.statement
    )
"#,
            )
            .bind(pointer.generation)
            .fetch_one(&mut **tx)
            .await?;
        if collision {
            return Err(Error::Invalid(
                "assertion digest collision across revisions".into(),
            ));
        }
        let agreement = revision.manifest().agreement.as_ref();
        sqlx::query(
            r#"
UPDATE corpus.state SET
    visible = $1,
    assertion_count = assertion_count + $2,
    agreement_title = $3,
    agreement_url = $4,
    source_counts = $5
"#,
        )
        .bind(revision.target().as_str())
        .bind(added - removed)
        .bind(agreement.map(|agreement| agreement.title.as_str()))
        .bind(agreement.map(|agreement| agreement.url.as_str()))
        .bind(Json(pending.source_counts))
        .execute(&mut **tx)
        .await?;
        Ok(())
    }

    async fn update_metadata(
        &self,
        transaction: &mut Transaction<'_, Postgres>,
        generation: i64,
        records: &[MetadataEdit],
    ) -> Result<()> {
        for records in records.chunks(128) {
            let mut query = QueryBuilder::new(
                "UPDATE corpus.assertion a
                 SET record_token = v.after_token, source = v.source
                 FROM (",
            );
            query.push_values(records, |mut row, record| {
                row.push_bind(record.id.to_string())
                    .push_bind(&record.path)
                    .push_bind(record.before.to_string())
                    .push_bind(record.after.to_string())
                    .push_bind(record.source.as_bytes())
                    .push_unseparated("::bytea");
            });
            query
                .push(
                    ") v(id,path,before_token,after_token,source)
                WHERE a.id=v.id AND a.path=v.path AND a.record_token=v.before_token
                AND a.generation=",
                )
                .push_bind(generation);
            let updated = query
                .build()
                .execute(&mut **transaction)
                .await?
                .rows_affected();
            if updated != records.len() as u64 {
                return Err(Error::Rebuild(
                    "metadata base record does not match the index",
                ));
            }
        }
        Ok(())
    }

    pub async fn rebuild_compact(
        &self,
        corpus: &Corpus,
        revision: &CompactRevision,
        expected: Option<&Commit>,
    ) -> Result<()> {
        let job = self.stage_rebuild(revision, expected).await?;
        while !self.rebuild_step(corpus, revision, &job).await? {}
        sqlx::query("ANALYZE corpus.assertion")
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn stage_rebuild(
        &self,
        revision: &CompactRevision,
        expected: Option<&Commit>,
    ) -> Result<Rebuild> {
        if !revision.is_full() {
            return Err(Error::Rebuild("compact rebuild requires a full tree"));
        }
        self.stage_rebuild_target(&revision.manifest().instance, revision.target(), expected)
            .await
    }

    pub async fn rebuild_step(
        &self,
        corpus: &Corpus,
        revision: &CompactRevision,
        job: &Rebuild,
    ) -> Result<bool> {
        if !job.compatible() || !revision.is_full() || revision.target() != &job.target {
            return Err(Error::Conflict("rebuild does not match revision".into()));
        }
        self.write(async |tx| self.advance_rebuild(tx, corpus, revision, job).await)
            .await
    }

    async fn advance_rebuild(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        corpus: &Corpus,
        revision: &CompactRevision,
        job: &Rebuild,
    ) -> Result<bool> {
        let pointer = self.claim(tx, &revision.manifest().instance).await?;
        if pointer.revision.as_ref() == Some(&job.target) && pointer.generation == job.generation {
            return Ok(true);
        }
        if pointer.revision != job.expected {
            return Err(Error::Rebuild(
                "visible revision changed during compact rebuild",
            ));
        }
        let row = sqlx::query(
            r#"
SELECT cursor, written, source_counts
FROM corpus.rebuild
WHERE generation = $1 AND evaluator = $2
"#,
        )
        .bind(job.generation)
        .bind(job.evaluator)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(Error::Conflict("staged rebuild changed".into()))?;
        let cursor: Option<String> = row.try_get("cursor")?;
        let written: i64 = row.try_get("written")?;
        let Json(source_counts) = row.try_get("source_counts")?;
        let mut remaining = revision.paths_after(cursor).peekable();
        if remaining.peek().is_some() {
            let mut pending = Pending {
                source_counts,
                ..Pending::default()
            };
            let mut added = 0;
            let mut last = None;
            for path in remaining {
                added += self
                    .compact_shard(tx, corpus, revision, path, job.generation, &mut pending)
                    .await?;
                last = Some(path);
                if added >= STEP_ASSERTIONS {
                    break;
                }
            }
            self.flush(tx, job.generation, &mut pending).await?;
            let path = last.expect("a step compacts at least one shard");
            sqlx::query(
                r#"
UPDATE corpus.rebuild SET cursor = $2, written = $3, source_counts = $4
WHERE generation = $1
"#,
            )
            .bind(job.generation)
            .bind(path)
            .bind(written + added)
            .bind(Json(pending.source_counts))
            .execute(&mut **tx)
            .await?;
            Ok(false)
        } else {
            let agreement = revision.manifest().agreement.as_ref();
            sqlx::query(
                r#"
UPDATE corpus.state SET
    visible = $1,
    generation = $2,
    assertion_count = $3,
    agreement_title = $4,
    agreement_url = $5,
    evaluator = $6,
    source_counts = $7
"#,
            )
            .bind(job.target.as_str())
            .bind(job.generation)
            .bind(written)
            .bind(agreement.map(|agreement| agreement.title.as_str()))
            .bind(agreement.map(|agreement| agreement.url.as_str()))
            .bind(job.evaluator)
            .bind(Json(source_counts))
            .execute(&mut **tx)
            .await?;
            sqlx::query("DELETE FROM corpus.reference_change")
                .execute(&mut **tx)
                .await?;
            sqlx::query("DELETE FROM corpus.revision")
                .execute(&mut **tx)
                .await?;
            sqlx::query("DELETE FROM corpus.partly_mapped")
                .execute(&mut **tx)
                .await?;
            sqlx::query("INSERT INTO corpus.revision (generation, commit_id) VALUES ($1, $2)")
                .bind(job.generation)
                .bind(job.target.as_str())
                .execute(&mut **tx)
                .await?;
            self.drop_rebuild(tx, job.generation).await?;
            Ok(true)
        }
    }

    async fn compact_shard(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        corpus: &Corpus,
        revision: &CompactRevision,
        path: &str,
        generation: i64,
        pending: &mut Pending,
    ) -> Result<i64> {
        let (text, records) = corpus.read_compact_shard(revision, path)?;
        let mut count = 0;
        let filter = revision.edits().and_then(|edits| edits.added.get(path));
        for (id, record) in records {
            if filter.is_some_and(|ids| !ids.contains(&id)) {
                continue;
            }
            let evaluated = corpus.compact_assertion(revision, path, &text, record)?;
            let meaning = &evaluated.meaning;
            let fragments = match &meaning.alignment {
                Alignment::Positional(fragments) => fragments.len(),
                Alignment::Collective => 0,
            };
            pending.intervals += meaning.left.len() + meaning.right.len() + fragments;
            let statement = evaluated.assertion.record.statement();
            pending.count_sources(super::sources(statement.selections()), 1);
            pending.rows.push((id, evaluated));
            count += 1;
            if pending.rows.len() == 64 || pending.intervals >= 64_000 {
                self.flush(tx, generation, pending).await?;
            }
        }
        Ok(count)
    }

    async fn flush(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        generation: i64,
        pending: &mut Pending,
    ) -> Result<()> {
        if !pending.rows.is_empty() {
            self.compact_batch(tx, generation, &pending.rows).await?;
        }
        pending.rows.clear();
        pending.intervals = 0;
        Ok(())
    }

    async fn compact_batch(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        generation: i64,
        batch: &[(Digest, Evaluated)],
    ) -> Result<()> {
        self.insert(tx, generation, batch.iter().map(|(id, row)| (id, row)))
            .await?;
        let has_positive = batch
            .iter()
            .any(|(_, row)| row.meaning.operator.polarity == Polarity::Assert);
        let has_negative = batch
            .iter()
            .any(|(_, row)| row.meaning.operator.polarity == Polarity::Reject);
        let (positive, negative): (bool, bool) = sqlx::query_as(
            r#"
SELECT
    EXISTS(
        SELECT 1
        FROM corpus.assertion
        WHERE generation = $1 AND operator IN ('<=>', '=>')
    ) AS positive,
    EXISTS(
        SELECT 1
        FROM corpus.assertion
        WHERE
            generation = $1 AND operator IN ('!<=>', '!=>')
    ) AS negative
"#,
        )
        .bind(generation)
        .fetch_one(&mut **tx)
        .await?;
        if !(negative && has_positive || positive && has_negative) {
            return Ok(());
        }
        for (id, row) in batch {
            self.check_compact_contradictions(tx, generation, id, &row.meaning)
                .await?;
        }
        Ok(())
    }

    async fn check_compact_contradictions(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        generation: i64,
        id: &Digest,
        proposed: &Meaning,
    ) -> Result<()> {
        let footprint = |intervals: &[Interval]| {
            intervals
                .iter()
                .map(|interval| reference_hash(interval.domain.root()))
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>()
        };
        let left = footprint(&proposed.left);
        let right = footprint(&proposed.right);
        let opposite = match proposed.operator.polarity {
            Polarity::Assert => ["!<=>", "!=>"],
            Polarity::Reject => ["<=>", "=>"],
        };
        let mut after = String::new();
        let mut checked = 0;
        loop {
            let rows = sqlx::query(
                "SELECT
                     a.id,
                     a.meaning,
                     CASE WHEN octet_length(a.payload) <= 8388608 THEN a.payload END AS payload
                 FROM corpus.assertion a
                 WHERE
                     a.generation = $1
                     AND a.operator = any($2)
                     AND a.id > $3
                     AND EXISTS (
                         SELECT 1
                         FROM corpus.native_reference l
                         WHERE
                             (l.generation, l.id) = (a.generation, a.id)
                             AND l.reference_hash = any($4)
                     )
                     AND EXISTS (
                         SELECT 1
                         FROM corpus.native_reference r
                         WHERE
                             (r.generation, r.id) = (a.generation, a.id)
                             AND r.reference_hash = any($5)
                     )
                 ORDER BY a.id LIMIT 16",
            )
            .bind(generation)
            .bind(&opposite[..])
            .bind(&after)
            .bind(&left)
            .bind(&right)
            .fetch_all(&mut **tx)
            .await?;
            let more = rows.len() == 16;
            for row in rows {
                checked += 1;
                if checked > 100_000 {
                    return Err(Error::Limit("contradiction candidates for one assertion"));
                }
                after = row.try_get("id")?;
                let payload: Option<&str> = row.try_get("payload")?;
                let payload = payload.ok_or(Error::Limit("indexed contradiction payload bytes"))?;
                let fingerprint = trakkin_mappings_language::domain_digest(
                    "trakkin:meaning:v1",
                    payload.as_bytes(),
                );
                if fingerprint.to_string() != row.try_get::<&str, _>("meaning")? {
                    return Err(Error::Rebuild(
                        "indexed meaning fingerprint did not match payload",
                    ));
                }
                let other = Meaning::from_canonical_json(payload)
                    .ok_or(Error::Rebuild("invalid indexed meaning"))?;
                if contradicts(proposed, &other) {
                    return Err(Error::Invalid(format!(
                        "proved contradiction between {id} and {after}"
                    )));
                }
            }
            if !more {
                return Ok(());
            }
        }
    }
}
