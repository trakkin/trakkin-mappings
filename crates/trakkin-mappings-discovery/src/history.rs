use anyhow::Result;
use serde::Serialize;
use sqlx::{Connection, FromRow, PgConnection, PgPool, types::Json};

use crate::{Report, RuleSet, Sink, semantics::DISCOVERY_REVISION};

#[derive(Debug, Serialize, FromRow)]
pub struct RunSummary {
    pub id: String,
    pub sink: String,
    pub ruleset: String,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub commit: Option<String>,
    pub add: Option<i64>,
    pub replace: Option<i64>,
    pub withdraw: Option<i64>,
}

pub async fn history(pool: &PgPool, limit: u32) -> Result<Vec<RunSummary>> {
    Ok(sqlx::query_as(
        "SELECT
             id,
             sink,
             ruleset,
             started_at::text AS started_at,
             finished_at::text AS finished_at,
             report ->> 'commit' AS commit,
             (report ->> 'add')::bigint AS add,
             (report ->> 'replace')::bigint AS replace,
             (report ->> 'withdraw')::bigint AS withdraw
         FROM discovery.run
         ORDER BY started_at DESC
         LIMIT $1",
    )
    .bind(i64::from(limit))
    .fetch_all(pool)
    .await?)
}

pub(crate) async fn begin(
    conn: &mut PgConnection,
    sink: Sink<'_>,
    ruleset: &RuleSet,
) -> Result<String> {
    let digest = ruleset.digest();
    sqlx::query(
        "INSERT INTO discovery.ruleset (digest, files) VALUES ($1, $2)
         ON CONFLICT (digest) DO NOTHING",
    )
    .bind(digest.to_string())
    .bind(Json(&ruleset.files))
    .execute(&mut *conn)
    .await?;
    Ok(sqlx::query_scalar(
        "INSERT INTO discovery.run (id, sink, ruleset, discovery_revision)
         VALUES (gen_random_uuid()::text, $1, $2, $3)
         RETURNING id",
    )
    .bind(sink.name())
    .bind(digest.to_string())
    .bind(DISCOVERY_REVISION)
    .fetch_one(&mut *conn)
    .await?)
}

pub(crate) async fn finish(
    conn: &mut PgConnection,
    report: &Report,
    rows: &[serde_json::Value],
) -> Result<()> {
    let mut tx = conn.begin().await?;
    crate::proposals::store(&mut tx, report.revision(), &report.run, rows).await?;
    let updated = sqlx::query(
        "UPDATE discovery.run
                 SET finished_at = now(), report = $2
                 WHERE id = $1 AND finished_at IS NULL",
    )
    .bind(&report.run)
    .bind(Json(report))
    .execute(&mut *tx)
    .await?;
    anyhow::ensure!(
        updated.rows_affected() == 1,
        "Discovery run already settled"
    );
    tx.commit().await?;
    Ok(())
}
