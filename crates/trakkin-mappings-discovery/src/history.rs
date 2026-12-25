use std::collections::BTreeMap;

use anyhow::Result;
use serde::Serialize;
use sqlx::{Connection, FromRow, PgConnection, PgPool, types::Json};

use crate::{Report, Sink, Size};

#[derive(Debug, Serialize, FromRow)]
pub struct RunSummary {
    pub id: String,
    pub sink: String,
    pub started_at: String,
    pub finished_at: Option<String>,
    pub commit: Option<String>,
    pub added: Option<i64>,
    pub changed: Option<i64>,
    pub removed: Option<i64>,
}

pub async fn history(pool: &PgPool, limit: u32) -> Result<Vec<RunSummary>> {
    Ok(sqlx::query_as(
        "SELECT
             id,
             sink,
             started_at::text AS started_at,
             finished_at::text AS finished_at,
             report ->> 'commit' AS commit,
             (report ->> 'added')::bigint AS added,
             (report ->> 'changed')::bigint AS changed,
             (report ->> 'removed')::bigint AS removed
         FROM discovery.run
         ORDER BY started_at DESC
         LIMIT $1",
    )
    .bind(i64::from(limit))
    .fetch_all(pool)
    .await?)
}

/// How large the sources were when mappings were last published.
pub(crate) async fn previous(conn: &mut PgConnection) -> Result<BTreeMap<String, Size>> {
    let sources: Option<Json<BTreeMap<String, Size>>> = sqlx::query_scalar(
        "SELECT report -> 'sources' AS sources
         FROM discovery.run
         WHERE
             finished_at IS NOT NULL AND sink = 'commit'
             AND report ->> 'commit' IS NOT NULL
         ORDER BY finished_at DESC
         LIMIT 1",
    )
    .fetch_optional(&mut *conn)
    .await?;
    Ok(sources.map(|sources| sources.0).unwrap_or_default())
}

pub(crate) async fn begin(conn: &mut PgConnection, sink: Sink<'_>) -> Result<String> {
    Ok(sqlx::query_scalar(
        "INSERT INTO discovery.run (id, sink)
         VALUES (gen_random_uuid()::text, $1)
         RETURNING id",
    )
    .bind(sink.name())
    .fetch_one(&mut *conn)
    .await?)
}

pub(crate) async fn save_candidate(
    conn: &mut PgConnection,
    report: &Report,
    rows: &[serde_json::Value],
) -> Result<()> {
    sqlx::query("UPDATE discovery.run SET candidate = $2, report = $3 WHERE id = $1")
        .bind(&report.run)
        .bind(Json(rows))
        .bind(Json(report))
        .execute(conn)
        .await?;
    Ok(())
}

pub(crate) async fn recover(
    conn: &mut PgConnection,
    head: &str,
    tree: &str,
) -> Result<Option<(Report, Vec<serde_json::Value>)>> {
    let pending: Option<(Json<Report>, Json<Vec<serde_json::Value>>)> = sqlx::query_as(
        "SELECT report, candidate FROM discovery.run
         WHERE finished_at IS NULL AND candidate IS NOT NULL
         ORDER BY started_at DESC LIMIT 1",
    )
    .fetch_optional(&mut *conn)
    .await?;
    let Some((Json(report), Json(rows))) = pending else {
        return Ok(None);
    };
    if report.revision() != head || report.candidate_tree.as_deref() != Some(tree) {
        sqlx::query("UPDATE discovery.run SET candidate = NULL WHERE id = $1")
            .bind(&report.run)
            .execute(conn)
            .await?;
        return Ok(None);
    }
    Ok(Some((report, rows)))
}

pub(crate) async fn finish(
    conn: &mut PgConnection,
    report: &Report,
    rows: &[serde_json::Value],
) -> Result<()> {
    let mut tx = conn.begin().await?;
    if !report.awaiting_review {
        crate::proposals::store(&mut tx, report.revision(), &report.run, rows).await?;
    }
    let updated = sqlx::query(
        "UPDATE discovery.run
                 SET finished_at = now(), report = $2, candidate = NULL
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
