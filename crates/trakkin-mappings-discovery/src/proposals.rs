mod evidence;

pub use evidence::review_scope;
pub(crate) use evidence::stage;

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use sift_query::{FilterOnly, SearchEntity};
use sqlx::{PgConnection, PgPool, Postgres, QueryBuilder, types::Json};
use trakkin_mappings_language::{Digest, NativeRef};
use trakkin_mappings_source::storage::filters::{
    Field, Filters, SearchPath, SearchScope, push_text_match, search_term,
};

use crate::{Tier, semantics::DISCOVERY_REVISION};

const PAGE: u32 = 101;

const UNCHANGED_SCOPE: &str = "
    OR (proposal.scope_hashes IS NOT NULL AND EXISTS (
        SELECT 1 FROM corpus.state s
        JOIN corpus.revision base ON base.generation=s.generation AND base.commit_id=queue.base
        WHERE s.visible=queue.revision AND NOT EXISTS (
            SELECT 1 FROM corpus.reference_change changed
            WHERE changed.generation=s.generation AND changed.ordinal>base.ordinal
              AND changed.reference_hash=ANY(proposal.scope_hashes)
        )
    ))";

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
    pub query: &'a str,
    pub filters: Filters,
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

#[derive(sqlx::FromRow, SearchEntity)]
#[search_entity(from = "candidates", stable_order = "id:asc", max_page_size = 101)]
#[allow(dead_code)]
struct Row {
    #[search_field(sortable, filterable = false)]
    id: String,
    #[search_field(filterable = false)]
    version: String,
    #[search_field(filterable = false)]
    root: String,
    #[search_field(filterable = false)]
    counterpart: String,
    #[search_field(operators = [Eq, Ne, Contain, OrLike, InList, NotIn])]
    statement: String,
    #[search_field(operators = [Eq, Ne, Contain, OrLike, InList, NotIn])]
    rule: String,
    #[search_field(operators = [Eq, Ne, Ge, Le, Between])]
    priority: i64,
    #[search_field(operators = [Eq, Ne])]
    tier: String,
    #[search_field(operators = [Eq, Ne, Ge, Le, Between, NotNull, IsNull])]
    confidence: Option<i64>,
    #[search_field(operators = [Eq, Ne])]
    current: bool,
    #[sqlx(skip)]
    #[search_field(name = "rootNamespace", operators = [Eq, Ne, Contain, OrLike, InList, NotIn])]
    root_source: FilterOnly<String>,
    #[sqlx(skip)]
    #[search_field(name = "counterpartNamespace", operators = [Eq, Ne, Contain, OrLike, InList, NotIn])]
    counterpart_source: FilterOnly<String>,
    #[sqlx(skip)]
    #[search_field(name = "reference", operators = [NotNull], custom_operators = ["tag_eq", "tag_ne", "tag_ct", "tag_ol", "tag_il", "tag_ni"])]
    endpoint_references: FilterOnly<Vec<String>>,
    #[sqlx(skip)]
    #[search_field(column = "endpoint_references", operators = [NotNull], custom_operators = [
        "present", "missing", "text_eq", "text_ne", "text_ct", "text_ol", "text_il", "text_ni",
        "number_eq", "number_ne", "number_ge", "number_le", "number_bt", "number_il", "number_ni"
    ])]
    attribute: FilterOnly<Vec<String>>,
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

    pub async fn list(
        &self,
        revision: &str,
        filter: Filter<'_>,
        sources: &[String],
        limit: u32,
    ) -> Result<Option<Vec<Proposal>>> {
        let (installed, scoped): (bool, bool) = sqlx::query_as(
            r#"
SELECT
    to_regclass('discovery.queue') IS NOT NULL AS installed,
    to_regclass('corpus.reference_change') IS NOT NULL AS scoped
"#,
        )
        .fetch_one(&self.pool)
        .await?;
        if !installed {
            return Ok(None);
        }
        if sources.is_empty() || limit == 0 {
            return Ok(Some(Vec::new()));
        }
        let term = search_term(filter.query).map_err(anyhow::Error::msg)?;
        let projections = trakkin_mappings_source::registry::registered()
            .iter()
            .map(|source| (source.namespace, source.fingerprint()))
            .collect::<BTreeMap<_, _>>();
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await?;
        let reference = term.parse::<NativeRef>().ok();
        let scope = if reference.is_some() || !filter.versions.is_empty() {
            SearchScope::Exact
        } else if term.is_empty() {
            SearchScope::Browse
        } else {
            SearchScope::Text
        };
        let page = filter
            .filters
            .endpoint_page::<Row>(limit.min(PAGE), false)
            .map_err(anyhow::Error::msg)?;
        let rows = page
            .fetch(&mut tx, scope, |query, path| {
                query.push(
                    "SELECT proposal.*,
                        ARRAY[proposal.root, proposal.counterpart] AS endpoint_references,
                        ((queue.base = queue.revision",
                );
                if scoped {
                    query.push(UNCHANGED_SCOPE);
                }
                query.push(")").push(CURRENT);
                filter.push_selection(query, sources, reference.as_ref());
                path.push_window(query);
                query
                    .push(QUEUE)
                    .push_bind(revision)
                    .push(", ")
                    .push_bind(DISCOVERY_REVISION)
                    .push(", ")
                    .push_bind(Json(&projections))
                    .push(
                        ")) AS active(revision, discovery_revision, projections) LIMIT 1) queue WHERE TRUE",
                    );
                if let SearchPath::Metadata(hits) = &path {
                    push_matches(query, |sql| hits.push(sql));
                }
                if reference.is_none() && !term.is_empty() {
                    push_title(query, term, &path);
                }
            })
            .await
            .context("Listing mapping suggestions")?;
        tx.commit().await?;
        Ok(Some(
            rows.into_iter()
                .map(Proposal::try_from)
                .collect::<Result<_, _>>()?,
        ))
    }
}

impl Filter<'_> {
    fn push_selection(
        &self,
        query: &mut QueryBuilder<Postgres>,
        sources: &[String],
        reference: Option<&NativeRef>,
    ) {
        query
            .push("SELECT * FROM discovery.proposal WHERE root_source = ANY(")
            .push_bind(sources)
            .push(") AND counterpart_source = ANY(")
            .push_bind(sources)
            .push(")");
        if self.review_only {
            query.push(" AND tier = 'propose'");
        }
        for source in self.filters.required_sources() {
            query
                .push(" AND (")
                .push_bind(source)
                .push(" IN (root_source, counterpart_source))");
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
        if let Some(reference) = reference {
            query
                .push(" AND (root = ")
                .push_bind(reference.as_str())
                .push(" OR counterpart = ")
                .push_bind(reference.as_str())
                .push(")");
        }
    }
}

pub fn fields(sources: &[String], review_only: bool) -> Vec<Field> {
    let mut fields = vec![
        Field::column(RowFields::CONFIDENCE, "Suggestion", "Confidence (%)"),
        Field::column(RowFields::RULE, "Suggestion", "Discovery rule"),
        Field::column(RowFields::PRIORITY, "Suggestion", "Priority"),
        Field::column(RowFields::CURRENT, "Suggestion", "Suggestion data")
            .choices(&[("true", "Up to date"), ("false", "Out of date")]),
        Field::column(RowFields::STATEMENT, "Suggestion", "Suggested statement"),
        Field::column(RowFields::ENDPOINT_REFERENCES, "Endpoints", "Reference"),
        Field::column(RowFields::ROOT_SOURCE, "Endpoints", "Root namespace").suggestions(sources),
        Field::column(
            RowFields::COUNTERPART_SOURCE,
            "Endpoints",
            "Counterpart namespace",
        )
        .suggestions(sources),
    ];
    if !review_only {
        fields.push(
            Field::column(RowFields::TIER, "Suggestion", "Publication tier")
                .choices(&[("commit", "Eligible"), ("propose", "Manual review")]),
        );
    }
    fields
}

fn push_title(query: &mut QueryBuilder<Postgres>, term: &str, path: &SearchPath<'_>) {
    let title = |sql: &mut QueryBuilder<Postgres>| push_text_match(sql, "search_terms", term);
    if matches!(path, SearchPath::TextIndex) {
        push_matches(query, |sql| {
            sql.push("SELECT reference FROM ingestion.current_native WHERE ");
            title(sql);
        });
    } else {
        query.push(
            " AND EXISTS (SELECT 1 FROM ingestion.current_native
            WHERE reference IN (proposal.root, proposal.counterpart) AND ",
        );
        title(query);
        query.push(" OFFSET 0)");
    }
}

fn push_matches(
    query: &mut QueryBuilder<Postgres>,
    hits: impl FnOnce(&mut QueryBuilder<Postgres>),
) {
    query.push(" AND proposal.id IN (WITH hits AS (");
    hits(query);
    query.push(
        ") SELECT p.id FROM hits h JOIN discovery.proposal p ON p.root=h.reference
        UNION SELECT p.id FROM hits h JOIN discovery.proposal p ON p.counterpart=h.reference)",
    );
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
