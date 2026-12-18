use std::collections::BTreeMap;

use anyhow::Result;
use sqlx::{Connection, PgConnection, types::Json};
use trakkin_mappings_language::Digest;
use trakkin_mappings_source::storage::Pins;

use crate::{
    Progress, Stage, catalog,
    rules::{Rule, RuleSet, engine},
};

const QUERY: &str = include_str!("../generic/identifier.sql");
pub(crate) const CACHED: &str =
    "SELECT left_ref, right_ref, fields, 'commit' AS tier FROM discovery.identifier_pair
     WHERE $1::text[] IS NULL OR (left_ref = ANY($1) AND right_ref = ANY($1))";

pub(crate) struct Checkpoint {
    identity: String,
    revisions: Pins,
    pub refreshed: u64,
    pub rebuilt: bool,
}

pub(crate) fn builtin(rule: &Rule) -> bool {
    rule.query() == Some(QUERY.trim()) && rule.score.is_none()
}

async fn identity(
    conn: &mut PgConnection,
    sources: &[&str],
    classes: &[String],
) -> Result<Option<String>> {
    let projections: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT source, generation::text, fingerprint FROM ingestion.projection_cursor
         WHERE source = ANY($1) AND NOT rebuilding AND key IS NULL ORDER BY source",
    )
    .bind(sources)
    .fetch_all(conn)
    .await?;
    if projections.len() != sources.len() {
        return Ok(None);
    }
    let bytes = serde_json::to_vec(&(projections, classes, QUERY, engine::SCOPE))?;
    Ok(Some(Digest::of_bytes(&bytes).to_string()))
}

impl Checkpoint {
    pub async fn valid(&self, conn: &mut PgConnection, catalog: &catalog::Catalog) -> Result<bool> {
        let sources = self
            .revisions
            .revisions()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>();
        Ok(self.revisions == catalog.pins
            && identity(conn, &sources, &catalog.classes).await?.as_ref() == Some(&self.identity))
    }
}

pub(crate) async fn refresh(
    conn: &mut PgConnection,
    sources: &[&str],
    classes: &[String],
    rules: &RuleSet,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<Option<Checkpoint>> {
    let Some(rule) = rules.rules.iter().find(|r| builtin(r)) else {
        return Ok(None);
    };
    let mut tx = conn.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
        .execute(&mut *tx)
        .await?;
    let Some(identity) = identity(&mut tx, sources, classes).await? else {
        tx.commit().await?;
        return Ok(None);
    };
    let revisions = catalog::pins(&mut tx, sources).await?;
    let previous: Option<Json<BTreeMap<String, i64>>> = sqlx::query_scalar(
        "SELECT revisions FROM discovery.identifier_checkpoint c
         WHERE identity = $1 AND NOT EXISTS (
             SELECT
                 1 FROM ingestion.sources s WHERE s.source = ANY($2) AND
             (
                 (c.revisions ->> s.source)::bigint < s.history_floor OR
                 (c.revisions ->> s.source)::bigint
                 > ($3::jsonb ->> s.source)::bigint
             )
         )",
    )
    .bind(&identity)
    .bind(sources)
    .bind(Json(revisions.revisions()))
    .fetch_optional(&mut *tx)
    .await?;
    let previous = previous.filter(|_| !rules.rebuild);
    let rebuilt = previous.is_none();
    let mut refreshed = 0;
    if previous.as_deref() != Some(revisions.revisions()) {
        progress(Progress {
            stage: Stage::Refreshing,
            rule: Some(rule.name.clone()),
            done: 0,
            total: None,
        });
        engine::set_timeout(&mut tx, rule).await?;
        engine::set_scope(&mut tx, &revisions, classes).await?;
        refreshed = refresh_buckets(&mut tx, previous).await?;
        if refreshed > engine::MAX_ROWS as u64 {
            tx.rollback().await?;
            return Ok(None);
        }
        sqlx::query(
            "INSERT INTO discovery.identifier_checkpoint (identity, revisions) VALUES (
                 $1, $2
             )
             ON CONFLICT (singleton) DO UPDATE
                 SET identity = excluded.identity, revisions = excluded.revisions",
        )
        .bind(&identity)
        .bind(Json(revisions.revisions()))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(Some(Checkpoint {
        identity,
        revisions,
        refreshed,
        rebuilt,
    }))
}

async fn refresh_buckets(
    conn: &mut PgConnection,
    previous: Option<Json<BTreeMap<String, i64>>>,
) -> Result<u64> {
    let mut query = QUERY.to_owned();
    if let Some(previous) = previous {
        sqlx::query(
            "CREATE TEMP TABLE dirty_identifiers ON COMMIT DROP AS
                 WITH pins AS (
                     SELECT key AS source, value::bigint AS revision FROM jsonb_each_text($1)
                 ),

                 changed AS (
                     SELECT i.source, i.key, i.reference FROM ingestion.item i
                     JOIN pins p ON p.source = i.source AND i.revision > p.revision
                 )

                 SELECT reference FROM changed
                 UNION
                 SELECT l.reference
                 FROM ingestion.item_link l
                 JOIN changed USING (source, key)
                 UNION
                 SELECT r.reference FROM ingestion.removed_identifier r
                 JOIN pins p ON p.source = r.source AND r.revision > p.revision",
        )
        .bind(previous)
        .execute(&mut *conn)
        .await?;
        sqlx::query("ANALYZE dirty_identifiers")
            .execute(&mut *conn)
            .await?;
        sqlx::query(
            "DELETE FROM discovery.identifier_pair p USING dirty_identifiers d
                 WHERE p.bucket = d.reference",
        )
        .execute(&mut *conn)
        .await?;
        query = format!(
            "WITH scoped_link AS NOT MATERIALIZED (
                     SELECT l.* FROM all_links l
                     JOIN dirty_identifiers d ON d.reference = l.reference
                 ) {QUERY}"
        );
    } else {
        // A full run can start before autovacuum sees a freshly projected catalog.
        sqlx::query(
            "ANALYZE ingestion.item, ingestion.item_link,
             ingestion.item_title, ingestion.item_target",
        )
        .execute(&mut *conn)
        .await?;
        sqlx::query("DELETE FROM discovery.identifier_pair")
            .execute(&mut *conn)
            .await?;
    }
    let insert = format!(
        "WITH {}, all_links AS NOT MATERIALIZED (SELECT * FROM scoped_link)
             INSERT INTO discovery.identifier_pair (bucket, left_ref, right_ref, fields)
             SELECT bucket, left_ref, right_ref, fields FROM ({query}) evidence LIMIT $2",
        engine::SCOPE
    );
    Ok(sqlx::query(sqlx::AssertSqlSafe(insert))
        .bind(None::<&[String]>)
        .bind(engine::MAX_ROWS as i64 + 1)
        .execute(conn)
        .await?
        .rows_affected())
}
