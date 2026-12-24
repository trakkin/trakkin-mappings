mod evidence;

pub use evidence::review_scope;
pub(crate) use evidence::stage;

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use sqlx::{FromRow, PgConnection, PgPool, Postgres, QueryBuilder, Transaction, types::Json};
use trakkin_mappings_language::{Digest, NativeRef};
use trakkin_mappings_source::storage::{
    filters::{Field, Kind, Operator},
    search::Search,
};

use crate::{Tier, semantics::DISCOVERY_REVISION};

// Keep the projection compatibility check outside the per-proposal scan.
const CURRENT: &str = "
SELECT
    proposal.id, proposal.version, proposal.root, proposal.counterpart, proposal.statement,
    proposal.rule, proposal.priority, proposal.tier, proposal.confidence,
    (
        (queue.base = queue.revision OR (proposal.scope_hashes IS NOT NULL AND EXISTS (
            SELECT 1 FROM corpus.state s
            JOIN corpus.revision base
                ON base.generation = s.generation AND base.commit_id = queue.base
            WHERE s.visible = queue.revision AND NOT EXISTS (
                SELECT 1 FROM corpus.reference_change changed
                WHERE changed.generation = s.generation AND changed.ordinal > base.ordinal
                    AND changed.reference_hash = ANY(proposal.scope_hashes)
            )
        )))
        AND queue.compatible
        AND root_item.digest IS NOT NULL
        AND counterpart_item.digest IS NOT NULL
        AND NOT EXISTS (
            SELECT 1
            FROM jsonb_to_recordset(proposal.dependencies) dep(reference text, revision bigint)
            LEFT JOIN ingestion.native_projection p ON p.reference = dep.reference
                AND p.source = split_part(dep.reference, '://', 1)
            LEFT JOIN ingestion.records r ON r.source = p.source AND r.key = p.key
            WHERE dep.revision IS NULL OR p.revision IS DISTINCT FROM dep.revision
                OR r.revision IS DISTINCT FROM dep.revision OR r.deleted
                OR EXISTS (
                    SELECT 1 FROM ingestion.acquisitions a
                    WHERE a.source = p.source AND a.root = r.key AND a.pending
                )
        )
    ) IS TRUE AS current
FROM (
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

const PROPOSALS: &str = ")) AS active(revision, discovery_revision, projections)
) queue
CROSS JOIN discovery.proposal
LEFT JOIN ingestion.item AS root_item
    ON proposal.root = root_item.reference AND proposal.root_digest = root_item.digest
LEFT JOIN ingestion.item AS counterpart_item
    ON proposal.counterpart = counterpart_item.reference
    AND proposal.counterpart_digest = counterpart_item.digest
WHERE ";

pub type Visibility<'a> = dyn Fn(&mut QueryBuilder<Postgres>) + Sync + 'a;

#[derive(Default)]
pub struct Queue<'a> {
    pub search: Search<'a>,
    pub visibility: Option<&'a Visibility<'a>>,
    pub review_only: bool,
}

#[derive(Default)]
pub struct Page {
    pub pairs: Vec<Pair>,
    pub total: i64,
    pub next: Option<u32>,
}

pub struct Pair {
    pub root: NativeRef,
    pub counterpart: NativeRef,
    pub proposals: Vec<Proposal>,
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

#[derive(FromRow)]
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

impl Queue<'_> {
    fn push(&self, sql: &mut QueryBuilder<Postgres>) {
        if self.review_only {
            sql.push(" AND proposal.tier = 'propose'");
        }
        if let Some(visible) = self.visibility {
            visible(sql);
        }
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
        'proposal', v.proposal - 'scope_hashes',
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

    pub async fn find(
        &self,
        revision: &str,
        versions: &[Digest],
        review_only: bool,
    ) -> Result<Vec<Proposal>> {
        let Some(mut tx) = self.snapshot().await? else {
            return Ok(Vec::new());
        };
        let queue = Queue {
            review_only,
            ..Queue::default()
        };
        proposals(&mut tx, revision, &queue, |sql| {
            sql.push("proposal.version = ANY(")
                .push_bind(versions.iter().map(ToString::to_string).collect::<Vec<_>>())
                .push(")");
        })
        .await
    }

    /// Lists the pairs of entries with suggestions, or nothing before the first discovery run.
    pub async fn pairs(
        &self,
        revision: &str,
        queue: &Queue<'_>,
        start: u32,
        size: u32,
    ) -> Result<Option<Page>> {
        let Some(mut tx) = self.snapshot().await? else {
            return Ok(None);
        };
        let mut sql = QueryBuilder::new(
            "SELECT proposal.root, proposal.counterpart, count(*) OVER () AS total
             FROM discovery.proposal WHERE TRUE",
        );
        queue.push(&mut sql);
        queue
            .search
            .push_pair(&mut sql, ["proposal.root", "proposal.counterpart"]);
        sql.push(
            " GROUP BY proposal.root, proposal.counterpart
             ORDER BY max(proposal.priority) DESC, max(proposal.confidence) DESC NULLS LAST,
                 proposal.root, proposal.counterpart
             LIMIT ",
        )
        .push(size)
        .push(" OFFSET ")
        .push(start);
        let rows: Vec<(String, String, i64)> = sql
            .build_query_as()
            .persistent(false)
            .fetch_all(&mut *tx)
            .await
            .context("Listing suggestions")?;
        let total = rows.first().map_or(0, |row| row.2);
        let (roots, counterparts): (Vec<_>, Vec<_>) = rows
            .into_iter()
            .map(|(root, counterpart, _)| (root, counterpart))
            .unzip();
        let mut found = BTreeMap::<_, Vec<_>>::new();
        for proposal in proposals(&mut tx, revision, queue, |sql| {
            sql.push("(proposal.root, proposal.counterpart) IN (SELECT * FROM unnest(")
                .push_bind(&roots)
                .push(", ")
                .push_bind(&counterparts)
                .push("))");
        })
        .await?
        {
            let pair = (proposal.root.to_string(), proposal.counterpart.to_string());
            found.entry(pair).or_default().push(proposal);
        }
        let end = start + roots.len() as u32;
        Ok(Some(Page {
            pairs: roots
                .into_iter()
                .zip(counterparts)
                .filter_map(|pair| {
                    let proposals = found.remove(&pair)?;
                    Some(Pair {
                        root: proposals[0].root.clone(),
                        counterpart: proposals[0].counterpart.clone(),
                        proposals,
                    })
                })
                .collect(),
            total,
            next: (i64::from(end) < total).then_some(end),
        }))
    }

    async fn snapshot(&self) -> Result<Option<Transaction<'_, Postgres>>> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await?;
        sqlx::query("SET LOCAL statement_timeout = '15s'")
            .execute(&mut *tx)
            .await?;
        let installed: bool =
            sqlx::query_scalar("SELECT to_regclass('discovery.queue') IS NOT NULL")
                .fetch_one(&mut *tx)
                .await?;
        Ok(installed.then_some(tx))
    }
}

pub fn fields(review_only: bool) -> Vec<Field> {
    let field = |name, label, kind, operators, column| {
        Field::row(name, "Suggestion", label, kind, operators, column)
    };
    let mut fields = vec![
        field(
            "confidence",
            "Confidence (%)",
            Kind::Integer,
            Operator::NUMBER,
            "proposal.confidence",
        ),
        field(
            "rule",
            "Discovery rule",
            Kind::Text,
            Operator::TEXT,
            "proposal.rule",
        ),
        field(
            "priority",
            "Priority",
            Kind::Integer,
            Operator::NUMBER,
            "proposal.priority",
        ),
    ];
    if !review_only {
        fields.push(
            field(
                "tier",
                "Publication tier",
                Kind::Text,
                Operator::CHOICE,
                "proposal.tier",
            )
            .choices(&[("commit", "Eligible"), ("propose", "Manual review")]),
        );
    }
    fields
}

async fn proposals(
    connection: &mut PgConnection,
    revision: &str,
    queue: &Queue<'_>,
    select: impl FnOnce(&mut QueryBuilder<Postgres>),
) -> Result<Vec<Proposal>> {
    let projections = trakkin_mappings_source::registry::registered()
        .iter()
        .map(|source| (source.namespace, source.fingerprint()))
        .collect::<BTreeMap<_, _>>();
    let mut sql = QueryBuilder::new(CURRENT);
    sql.push_bind(revision)
        .push(", ")
        .push_bind(DISCOVERY_REVISION)
        .push(", ")
        .push_bind(Json(projections))
        .push(PROPOSALS);
    select(&mut sql);
    queue.push(&mut sql);
    sql.push(" ORDER BY proposal.priority DESC, proposal.confidence DESC NULLS LAST, proposal.id");
    sql.build_query_as::<Row>()
        .persistent(false)
        .fetch_all(connection)
        .await
        .context("Loading suggestions")?
        .into_iter()
        .map(Proposal::try_from)
        .collect()
}

pub(crate) async fn store(
    conn: &mut PgConnection,
    base: &str,
    run: &str,
    staged: &[serde_json::Value],
) -> Result<()> {
    let affected: Option<Vec<String>> =
        sqlx::query_scalar("SELECT affected FROM discovery.run WHERE id = $1")
            .bind(run)
            .fetch_one(&mut *conn)
            .await?;
    if affected.as_ref().is_none_or(|roots| !roots.is_empty()) {
        replace(conn, base, run, staged, affected.as_deref()).await?;
    } else {
        anyhow::ensure!(staged.is_empty(), "Proposals outside discovery workset");
    }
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
    affected: Option<&[String]>,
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
                 priority, tier, confidence, scope_hashes, dependencies, version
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
                 row.priority, row.tier, row.confidence, row.scope_hashes,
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
                     scope_hashes text[],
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
             WHERE (
                 $2::text[] IS NULL OR p.root = ANY($2)
                 OR p.counterpart = ANY($2)) AND NOT EXISTS (
                 SELECT 1
                 FROM next_proposals n
                 WHERE n.id = p.id AND n.version = p.version
             ) RETURNING p.*
         )

         INSERT INTO discovery.proposal_history (id, retired_by, previous)
         SELECT id, $1 AS retired_by, TO_JSONB(retired) AS previous FROM retired",
    )
    .bind(run)
    .bind(affected)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "INSERT INTO discovery.proposal AS p
         SELECT n.* FROM next_proposals n
         LEFT JOIN discovery.proposal old ON old.id = n.id
         WHERE old.id IS NULL OR n.scope_hashes IS DISTINCT FROM old.scope_hashes
         ON CONFLICT (id) DO UPDATE SET scope_hashes = excluded.scope_hashes",
    )
    .execute(&mut *conn)
    .await?;
    if affected.is_none() {
        sqlx::query("ANALYZE discovery.proposal")
            .execute(conn)
            .await?;
    }
    Ok(())
}
