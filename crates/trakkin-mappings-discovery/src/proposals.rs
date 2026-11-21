mod evidence;

pub(crate) use evidence::stage;

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use sqlx::{PgConnection, PgPool, Postgres, QueryBuilder, types::Json};
use trakkin_mappings_language::{Digest, NativeRef};

use crate::{Tier, semantics::DISCOVERY_REVISION};

// Separate the record and parent keys so PostgreSQL can hash pending acquisitions once per page.
const CURRENT: &str = "
        AND queue.compatible
        AND root_item.digest IS NOT NULL
        AND counterpart_item.digest IS NOT NULL
        AND NOT EXISTS (
            SELECT 1 FROM jsonb_to_recordset(proposal.dependencies) dep(reference text, revision bigint)
            LEFT JOIN ingestion.native_projection p ON p.reference = dep.reference
                AND p.source = split_part(dep.reference, '://', 1)
            LEFT JOIN ingestion.records r ON r.source=p.source AND r.key=p.key
            CROSS JOIN LATERAL (VALUES (r.key), (r.metadata ->> 'parent')) AS dependency(root)
            WHERE dep.revision IS NULL OR p.revision IS DISTINCT FROM dep.revision
                OR r.revision IS DISTINCT FROM dep.revision OR r.deleted
                OR EXISTS (
                    SELECT 1 FROM ingestion.acquisitions a
                    WHERE a.source=p.source AND a.root=dependency.root AND a.pending
                )
        )
    ) IS TRUE AS current
FROM (";

// Keep the projection compatibility check outside the per-proposal scan.
const QUEUE: &str = ") proposal
LEFT JOIN ingestion.item AS root_item
    ON proposal.root = root_item.reference AND proposal.root_digest = root_item.digest
LEFT JOIN ingestion.item AS counterpart_item
    ON proposal.counterpart = counterpart_item.reference AND proposal.counterpart_digest = counterpart_item.digest
CROSS JOIN (
    SELECT q.base, active.revision, run.discovery_revision = active.discovery_revision AND NOT EXISTS (
        SELECT 1
        FROM jsonb_each_text(run.projections) AS expected(source, fingerprint)
        LEFT JOIN ingestion.projection_cursor AS cursor ON cursor.source = expected.source
        WHERE cursor.rebuilding
            OR cursor.fingerprint IS DISTINCT FROM expected.fingerprint
            OR (active.projections ? expected.source AND
                active.projections ->> expected.source <> expected.fingerprint)
    ) AS compatible
    FROM discovery.queue q
    JOIN discovery.run AS run ON run.id = q.run AND run.finished_at IS NOT NULL
    CROSS JOIN (VALUES (";

pub type Visibility<'a> = dyn Fn(&mut QueryBuilder<Postgres>) + Sync + 'a;

#[derive(Default)]
pub struct Filter<'a> {
    pub versions: &'a [Digest],
    pub visibility: Option<&'a Visibility<'a>>,
    pub review_only: bool,
    pub after: Option<&'a Digest>,
}

pub struct Proposal {
    pub id: Digest,
    pub version: Digest,
    pub root: NativeRef,
    pub counterpart: NativeRef,
    pub statement: String,
    pub rule: String,
    pub priority: i64,
    pub tier: Tier,
    pub confidence: Option<i64>,
    pub current: bool,
}

#[derive(sqlx::FromRow)]
struct Row {
    id: String,
    version: String,
    root: String,
    counterpart: String,
    statement: String,
    rule: String,
    priority: i64,
    tier: String,
    confidence: Option<i64>,
    current: bool,
}

#[derive(Clone)]
pub struct Store {
    pool: PgPool,
}

impl TryFrom<Row> for Proposal {
    type Error = anyhow::Error;

    fn try_from(row: Row) -> Result<Self, Self::Error> {
        Ok(Self {
            id: row.id.try_into()?,
            version: row.version.try_into()?,
            root: row.root.try_into()?,
            counterpart: row.counterpart.try_into()?,
            statement: row.statement,
            rule: row.rule,
            priority: row.priority,
            tier: row.tier.parse()?,
            confidence: row.confidence,
            current: row.current,
        })
    }
}

impl Store {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn history(&self, id: &Digest, limit: u32) -> Result<Vec<serde_json::Value>> {
        let versions: Vec<Json<serde_json::Value>> = sqlx::query_scalar(
            r#"
WITH versions AS (
    SELECT to_jsonb(p) AS proposal, NULL::text AS retired_by
    FROM discovery.proposal p WHERE p.id = $1
    UNION ALL
    SELECT previous AS proposal, retired_by
    FROM discovery.proposal_history WHERE id = $1
)

SELECT
    jsonb_build_object(
        'proposal', v.proposal,
        'introduced_at', run.finished_at,
        'ruleset', run.ruleset,
        'retired_by', v.retired_by
    ) AS version
FROM versions v
JOIN discovery.run run ON run.id = v.proposal ->> 'run'
ORDER BY run.started_at DESC, run.id
LIMIT $2
"#,
        )
        .bind(id.to_string())
        .bind(i64::from(limit))
        .fetch_all(&self.pool)
        .await?;
        Ok(versions.into_iter().map(|row| row.0).collect())
    }

    pub async fn list(
        &self,
        revision: &str,
        filter: Filter<'_>,
        sources: &[String],
        limit: u32,
    ) -> Result<Option<Vec<Proposal>>> {
        let installed: bool =
            sqlx::query_scalar("SELECT to_regclass('discovery.queue') IS NOT NULL AS installed")
                .fetch_one(&self.pool)
                .await?;
        if !installed {
            return Ok(None);
        }
        if sources.is_empty() || limit == 0 {
            return Ok(Some(Vec::new()));
        }
        let projections = trakkin_mappings_source::registry::registered()
            .iter()
            .map(|source| (source.namespace, source.fingerprint()))
            .collect::<BTreeMap<_, _>>();
        let mut query = QueryBuilder::new("SELECT proposal.*, (queue.base = queue.revision");
        query.push(CURRENT);
        filter.push_selection(&mut query, sources);
        let rows = query
            .push(QUEUE)
            .push_bind(revision)
            .push(", ")
            .push_bind(DISCOVERY_REVISION)
            .push(", ")
            .push_bind(Json(&projections))
            .push(
                ")) AS active(revision, discovery_revision, projections) LIMIT 1) queue
ORDER BY proposal.id LIMIT ",
            )
            .push_bind(i64::from(limit))
            .build_query_as::<Row>()
            .fetch_all(&self.pool)
            .await
            .context("Listing mapping suggestions")?;
        Ok(Some(
            rows.into_iter()
                .map(Proposal::try_from)
                .collect::<Result<_, _>>()?,
        ))
    }
}

impl Filter<'_> {
    fn push_selection(&self, query: &mut QueryBuilder<Postgres>, sources: &[String]) {
        query
            .push("SELECT * FROM discovery.proposal WHERE root_source = ANY(")
            .push_bind(sources)
            .push(") AND counterpart_source = ANY(")
            .push_bind(sources)
            .push(")");
        if self.review_only {
            query.push(" AND tier = 'propose'");
        }
        if let Some(after) = self.after {
            query.push(" AND id > ").push_bind(after.to_string());
        }
        if !self.versions.is_empty() {
            let versions = self
                .versions
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>();
            query
                .push(" AND version = ANY(")
                .push_bind(versions)
                .push(")");
        }
        if let Some(visible) = self.visibility {
            visible(query);
        }
    }
}

pub(crate) async fn store(
    conn: &mut PgConnection,
    base: &str,
    run: &str,
    staged: &[serde_json::Value],
) -> Result<()> {
    replace(conn, base, run, staged).await?;
    sqlx::query(
        "INSERT INTO discovery.queue (base, run) VALUES ($1, $2)
         ON CONFLICT (singleton) DO UPDATE SET base = excluded.base, run = excluded.run",
    )
    .bind(base)
    .bind(run)
    .execute(conn)
    .await?;
    Ok(())
}

async fn replace(
    conn: &mut PgConnection,
    base: &str,
    run: &str,
    staged: &[serde_json::Value],
) -> Result<()> {
    sqlx::query(
        "CREATE TEMPORARY TABLE next_proposals (
             LIKE discovery.proposal INCLUDING DEFAULTS, PRIMARY KEY (id)
         ) ON COMMIT DROP",
    )
    .execute(&mut *conn)
    .await?;
    for rows in staged.chunks(4096) {
        sqlx::query(
            "INSERT INTO next_proposals (
                 base, run, id, meaning, root, counterpart, root_source,
                 counterpart_source, root_digest, counterpart_digest, statement, rule,
                 priority, tier, confidence, dependencies, version
             )
             SELECT
                 $1 AS base,
                 $2 AS run,
                 row.id,
                 row.meaning,
                 row.root,
                 row.counterpart,
                 split_part(row.root, '://', 1) AS root_source,
                 split_part(row.counterpart, '://', 1) AS counterpart_source,
                 row.root_digest,
                 row.counterpart_digest,
                 row.statement,
                 row.rule,
                 row.priority, row.tier, row.confidence,
                 row.dependencies, row.version
             FROM
                 jsonb_to_recordset($3) AS row (
                     id text,
                     meaning text,
                     root text,
                     counterpart text,
                     statement text,
                     rule text,
                     priority bigint,
                     tier text,
                     confidence bigint,
                     root_digest text,
                     counterpart_digest text,
                     dependencies jsonb,
                     version text
                 )",
        )
        .bind(base)
        .bind(run)
        .bind(Json(rows))
        .execute(&mut *conn)
        .await?;
    }
    sqlx::query("ANALYZE next_proposals")
        .execute(&mut *conn)
        .await?;
    sqlx::query(
        "WITH retired AS (
             DELETE FROM discovery.proposal p
             WHERE NOT EXISTS (
                 SELECT 1
                 FROM next_proposals n
                 WHERE n.id = p.id AND n.version = p.version
             ) RETURNING p.*
         )

         INSERT INTO discovery.proposal_history (id, retired_by, previous)
         SELECT id, $1 AS retired_by, TO_JSONB(retired) AS previous FROM retired",
    )
    .bind(run)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "INSERT INTO discovery.proposal SELECT * FROM next_proposals
         ON CONFLICT (id) DO NOTHING",
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query("ANALYZE discovery.proposal")
        .execute(conn)
        .await?;
    Ok(())
}
