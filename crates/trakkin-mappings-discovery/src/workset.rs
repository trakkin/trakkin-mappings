use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Result, ensure};
use sqlx::{PgConnection, types::Json};
use trakkin_mappings_corpus::Snapshot;
use trakkin_mappings_language::{Digest, NativeRef};
use trakkin_mappings_source::storage::Pins;

use crate::{
    RuleSet, Sink, Strategy, catalog, consistency::endpoints, identifiers, select::Selection,
    semantics::Engine,
};

const MAX_ROOTS: usize = 50_000;
const MAX_WAVES: usize = 64;
const MATCH: &str = include_str!("../generic/match.sql");

type Revisions = BTreeMap<String, i64>;

pub(crate) struct Workset {
    identity: String,
    pub roots: Option<Vec<String>>,
    pub pins: Pins,
}

async fn identity(
    conn: &mut PgConnection,
    sources: &[&str],
    classes: &[String],
    pins: &Pins,
    rules: &RuleSet,
) -> Result<Option<String>> {
    if rules.rules.iter().any(|rule| {
        !matches!(rule.strategy, Strategy::Align)
            && !identifiers::builtin(rule)
            && rule.query() != Some(MATCH.trim())
    }) {
        return Ok(None);
    }
    let generations: Vec<(String, String)> = sqlx::query_as(
        "SELECT p.source, p.generation::text AS generation
         FROM ingestion.projection_cursor p JOIN ingestion.sources s USING (source)
         WHERE
             p.source = ANY($1) AND p.key IS NULL AND NOT p.rebuilding
             AND p.revision = s.revision AND NOT EXISTS (
                 SELECT 1
                 FROM ingestion.acquisitions a
                 WHERE a.source = p.source AND a.pending
             )
         ORDER BY p.source",
    )
    .bind(sources)
    .fetch_all(conn)
    .await?;
    if generations.len() != sources.len() {
        return Ok(None);
    }
    let key = (
        generations,
        classes,
        rules.digest(),
        Engine::for_pins(pins).fingerprint,
    );
    Ok(Some(
        Digest::of_bytes(&serde_json::to_vec(&key)?).to_string(),
    ))
}

impl Workset {
    pub async fn prepare(
        conn: &mut PgConnection,
        snapshot: &Snapshot,
        sources: &[&str],
        classes: &[String],
        rules: &RuleSet,
        sink: Sink<'_>,
    ) -> Result<Option<Self>> {
        let pins = catalog::pins(conn, sources).await?;
        let Some(identity) = identity(conn, sources, classes, &pins, rules).await? else {
            return Ok(None);
        };
        let previous: Option<(Json<Revisions>, String, Vec<String>)> = sqlx::query_as(
            "SELECT c.revisions, c.as_of::text AS as_of, c.recheck
             FROM discovery.selection_checkpoint c
             JOIN discovery.queue q ON q.run = c.run
             JOIN discovery.run r ON r.id = c.run
             WHERE
                 c.identity = $1 AND q.base = $2 AND r.sink = $3
                 AND r.finished_at IS NOT NULL",
        )
        .bind(&identity)
        .bind(snapshot.commit().as_str())
        .bind(sink.name())
        .fetch_optional(&mut *conn)
        .await?;
        let roots = match previous {
            Some((previous, date, recheck)) if !rules.rebuild => {
                expand(conn, snapshot, sources, &previous, &date, rules, &recheck).await?
            }
            _ => None,
        };
        Ok(Some(Self {
            identity,
            roots,
            pins,
        }))
    }

    pub async fn validate(
        &self,
        conn: &mut PgConnection,
        snapshot: &Snapshot,
        sources: &[&str],
        rules: &RuleSet,
    ) -> Result<()> {
        let pins = catalog::pins(conn, sources).await?;
        let current = identity(conn, sources, &crate::run::classes(snapshot), &pins, rules).await?;
        ensure!(
            current.as_ref() == Some(&self.identity),
            "Projection changed during discovery; retry"
        );
        if pins == self.pins {
            return Ok(());
        }
        let Some(roots) = &self.roots else {
            anyhow::bail!("Projection advanced during full discovery; retry")
        };
        let fresh = expand(
            conn,
            snapshot,
            sources,
            self.pins.revisions(),
            &rules.as_of.to_string(),
            rules,
            &[],
        )
        .await?;
        ensure!(
            fresh.is_some_and(|new| !new.iter().any(|r| roots.binary_search(r).is_ok())),
            "Discovery inputs changed in the active group; retry"
        );
        Ok(())
    }

    pub async fn reconcile(
        &self,
        conn: &mut PgConnection,
        run: &str,
        selection: &mut Selection,
    ) -> Result<Digest> {
        let mut dirty = BTreeSet::new();
        if let Some(roots) = &self.roots {
            sqlx::query("UPDATE discovery.run SET affected = $1 WHERE id = $2")
                .bind(roots)
                .bind(run)
                .execute(&mut *conn)
                .await?;
            let removed: Vec<String> = sqlx::query_scalar(
                "DELETE FROM discovery.selected WHERE roots && $1 RETURNING bucket",
            )
            .bind(roots)
            .fetch_all(&mut *conn)
            .await?;
            dirty.extend(removed);
        } else {
            sqlx::query("DELETE FROM discovery.selection_summary")
                .execute(&mut *conn)
                .await?;
            sqlx::query("DELETE FROM discovery.selected")
                .execute(&mut *conn)
                .await?;
        }
        for batch in selection.mappings.chunks(2048) {
            let rows = batch
                .iter()
                .map(|m| {
                    dirty.insert(m.id.hex()[..3].to_owned());
                    let (a, b) = (m.left.namespace(), m.right.namespace());
                    let label = if m.rule == "address" {
                        String::new()
                    } else {
                        format!("{} {} \u{2194} {}", m.rule, a.min(b), a.max(b))
                    };
                    serde_json::json!({
                        "id": m.id, "bundle": format!("{run}:{}", m.group), "label": label,
                        "roots": endpoints(m).collect::<BTreeSet<_>>(),
                        "statement": m.text, "tier": m.tier,
                    })
                })
                .collect::<Vec<_>>();
            sqlx::query(
                "INSERT INTO discovery.selected (id, bundle, label, roots, tier, statement)
                 SELECT id, bundle, label, roots, tier, statement
                 FROM jsonb_populate_recordset(NULL::discovery.selected, $1)",
            )
            .bind(Json(rows))
            .execute(&mut *conn)
            .await?;
        }
        summary(conn, dirty, selection, self.roots.is_some()).await
    }

    pub async fn checkpoint(
        &self,
        conn: &mut PgConnection,
        run: &str,
        rules: &RuleSet,
        selection: &Selection,
        recheck: &[String],
    ) -> Result<()> {
        if recheck.len() > MAX_ROOTS
            || selection.unavailable.len() > 0
            || !selection.verified.address_conflicts.is_empty()
        {
            sqlx::query("DELETE FROM discovery.selection_checkpoint")
                .execute(conn)
                .await?;
            return Ok(());
        }
        sqlx::query(
            "INSERT INTO discovery.selection_checkpoint (
                 identity, revisions, as_of, run, recheck
             ) VALUES ($1, $2, $3::text::date, $4, $5)
             ON CONFLICT (singleton) DO UPDATE SET
                 identity = excluded.identity, revisions = excluded.revisions,
                 as_of = excluded.as_of, run = excluded.run, recheck = excluded.recheck",
        )
        .bind(&self.identity)
        .bind(Json(self.pins.revisions()))
        .bind(rules.as_of.to_string())
        .bind(run)
        .bind(recheck)
        .execute(conn)
        .await?;
        Ok(())
    }
}

async fn summary(
    conn: &mut PgConnection,
    dirty: BTreeSet<String>,
    selection: &mut Selection,
    restore: bool,
) -> Result<Digest> {
    let buckets = dirty.into_iter().collect::<Vec<_>>();
    if !buckets.is_empty() {
        sqlx::query("DELETE FROM discovery.selection_summary WHERE bucket = ANY($1)")
            .bind(&buckets)
            .execute(&mut *conn)
            .await?;
        sqlx::query(
            r#"
INSERT INTO discovery.selection_summary (bucket, label, total, digest)
SELECT
    bucket, label, count(*) AS total,
    encode(
        sha256(
            convert_to(
                string_agg(id || tier, ',' ORDER BY id), 'UTF8'
            )
        ),
        'hex'
    ) AS digest
FROM discovery.selected WHERE bucket = any($1) GROUP BY bucket, label
"#,
        )
        .bind(&buckets)
        .execute(&mut *conn)
        .await?;
    }
    let rows: Vec<(String, String, i64, String)> = sqlx::query_as(
        "SELECT bucket, label, total, digest FROM discovery.selection_summary
         ORDER BY bucket, label",
    )
    .fetch_all(&mut *conn)
    .await?;
    if restore {
        selection.accepted.clear();
        for (_, label, total, _) in &rows {
            if !label.is_empty() {
                selection.accepted.entry(label.clone()).or_default().count +=
                    usize::try_from(*total)?;
            }
        }
        let labels = selection.accepted.keys().collect::<Vec<_>>();
        let samples: Vec<(String, String)> = sqlx::query_as(
            r#"
SELECT labels.label, sample.statement
FROM unnest($1::text[]) AS labels (label)
CROSS JOIN
    LATERAL (
        SELECT id, statement FROM discovery.selected
        WHERE label = labels.label ORDER BY id LIMIT 3
    ) AS sample
ORDER BY labels.label, sample.id
"#,
        )
        .bind(labels)
        .fetch_all(&mut *conn)
        .await?;
        for (label, sample) in samples {
            selection.accepted.entry(label).or_default().samples.push(
                trakkin_mappings_language::parse_record(&sample, Default::default())?
                    .authored_statement(),
            );
        }
    }
    Ok(trakkin_mappings_language::domain_digest(
        "trakkin:discovery-selection:v1",
        &serde_json::to_vec(&rows)?,
    ))
}

async fn expand(
    conn: &mut PgConnection,
    snapshot: &Snapshot,
    sources: &[&str],
    previous: &Revisions,
    date: &str,
    rules: &RuleSet,
    recheck: &[String],
) -> Result<Option<Vec<String>>> {
    let complete: bool = sqlx::query_scalar(
        "SELECT NOT EXISTS (
             SELECT 1 FROM ingestion.sources s
             WHERE s.source = any($1) AND NOT coalesce(
                 ($2::jsonb ->> s.source)::bigint BETWEEN s.history_floor AND s.revision,
                 false
             )
         ) AS complete",
    )
    .bind(sources)
    .bind(Json(previous))
    .fetch_one(&mut *conn)
    .await?;
    if !complete {
        return Ok(None);
    }
    let limit = MAX_ROOTS as i64 + 1;
    let seeds: Vec<String> = sqlx::query_scalar(
        r#"
WITH prior AS (
    SELECT key AS source, value::bigint AS revision FROM jsonb_each_text($1)
),

changed AS (
    SELECT unnest($5::text[]) AS reference
    UNION ALL
    SELECT p.reference FROM ingestion.native_projection p
    JOIN prior s ON p.source = s.source AND p.revision > s.revision
    UNION ALL
    SELECT p.reference FROM ingestion.native_projection p
    JOIN prior s ON p.source = s.source
    WHERE p.state = 'invalid'
    UNION ALL
    SELECT r.reference FROM ingestion.removed_identifier r
    JOIN prior s ON r.source = s.source AND r.revision > s.revision
    UNION ALL
    SELECT i.reference FROM ingestion.item i
    JOIN prior s ON i.source = s.source
    WHERE
        $2::text <> $3::text AND i.first_date BETWEEN
        least($2::text::date, $3::text::date)
        + 4 AND greatest($2::text::date, $3::text::date)
        + 3
    UNION ALL
    SELECT p.reference FROM ingestion.record_versions v
    JOIN prior s ON v.source = s.source AND v.revision > s.revision
    JOIN
        ingestion.native_projection p
        ON p.source = v.source AND p.key = v.metadata ->> 'parent'
)

SELECT DISTINCT reference FROM changed LIMIT $4
"#,
    )
    .bind(Json(previous))
    .bind(date)
    .bind(rules.as_of.to_string())
    .bind(limit)
    .bind(recheck)
    .fetch_all(&mut *conn)
    .await?;
    let tags = rules
        .date_match_tags
        .iter()
        .map(|t| t.as_str())
        .collect::<Vec<_>>();
    let mut pending = seeds;
    let mut seen = BTreeSet::new();
    for _ in 0..MAX_WAVES {
        if pending.is_empty() {
            return Ok(Some(seen.into_iter().collect()));
        }
        if pending.len() + seen.len() > MAX_ROOTS {
            return Ok(None);
        }
        seen.extend(pending.iter().cloned());
        let neighbors: Vec<String> = sqlx::query_scalar(include_str!("workset.sql"))
            .bind(&pending)
            .bind(sources)
            .bind(Json(previous))
            .bind(&tags)
            .bind(limit)
            .fetch_all(&mut *conn)
            .await?;
        if neighbors.len() > MAX_ROOTS {
            return Ok(None);
        }
        let mut next = neighbors.into_iter().collect::<BTreeSet<_>>();
        for root in pending {
            let reference: NativeRef = root.parse()?;
            for (_, row) in snapshot.by_reference(&reference, None, usize::MAX) {
                next.extend(
                    row.record
                        .statement()
                        .selections()
                        .map(|s| s.root.to_string()),
                );
                if next.len() > MAX_ROOTS {
                    return Ok(None);
                }
            }
        }
        pending = next.difference(&seen).cloned().collect();
    }
    Ok(None)
}
