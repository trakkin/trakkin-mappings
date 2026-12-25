use std::collections::BTreeMap;

use anyhow::Result;
use serde_json::{Value, json};
use sqlx::{PgConnection, types::Json};
use trakkin_mappings_corpus::Snapshot;
use trakkin_mappings_language::{Digest, domain_digest};

use super::{
    Tier,
    scope::{Additions, component},
};
use crate::{catalog::Catalog, discover::Found};

const BATCH: usize = 4096;

/// Prepares suggestions together with what they depend on, so that outdated ones are noticed.
pub(crate) async fn stage(
    conn: &mut PgConnection,
    snapshot: &Snapshot,
    catalog: &Catalog,
    added: &[&Found],
    proposals: &[(&Found, Tier)],
) -> Result<Vec<Value>> {
    let references = |found: &Found| found.entries.map(|entry| &catalog.get(entry).reference);
    let mut additions = Additions::new();
    for [one, other] in added.iter().map(|found| references(found)) {
        additions.entry(one).or_default().push(other);
        additions.entry(other).or_default().push(one);
    }
    let mut rows = Vec::with_capacity(proposals.len());
    for batch in proposals.chunks(BATCH) {
        let roots = batch
            .iter()
            .flat_map(|(found, _)| references(found))
            .map(|root| root.as_str())
            .collect::<Vec<_>>();
        let versions: Vec<(String, i64, Option<String>)> = sqlx::query_as(
            "SELECT p.reference, p.revision, i.digest
             FROM ingestion.native_projection p
             LEFT JOIN ingestion.item i USING (source, key)
             WHERE p.reference = ANY($1)",
        )
        .bind(roots)
        .fetch_all(&mut *conn)
        .await?;
        let versions = versions
            .into_iter()
            .map(|(root, revision, digest)| (root, (revision, digest.unwrap_or_default())))
            .collect::<BTreeMap<_, _>>();
        for (found, tier) in batch {
            let pair = references(found);
            let [root, counterpart] = pair.map(|root| versions.get(root.as_str()));
            let depends = |root: Option<&(i64, String)>| root.map(|(revision, _)| *revision);
            let digest = |root: Option<&(i64, String)>| root.map(|(_, digest)| digest.clone());
            let mut row = json!({
                "id": found.id,
                "root": pair[0],
                "counterpart": pair[1],
                "root_digest": digest(root).unwrap_or_default(),
                "counterpart_digest": digest(counterpart).unwrap_or_default(),
                "statement": found.text,
                "tier": tier,
                "confidence": found.confidence,
                "dependencies": [
                    {"reference": pair[0], "revision": depends(root)},
                    {"reference": pair[1], "revision": depends(counterpart)},
                ],
            });
            let version = domain_digest("trakkin:proposal:v1", &serde_json::to_vec(&row)?);
            row["version"] = json!(version);
            let scope = component(snapshot, &additions, pair.into_iter()).map(|(roots, _)| {
                let hashes = roots
                    .iter()
                    .map(|root| Digest::of_bytes(root.as_str().as_bytes()));
                hashes.collect::<Vec<_>>()
            });
            row["scope_hashes"] = json!(scope);
            rows.push(row);
        }
    }
    Ok(rows)
}

/// Replaces the suggestions of the run before. Those that didn't change keep their version.
pub(crate) async fn store(
    conn: &mut PgConnection,
    base: &str,
    run: &str,
    staged: &[Value],
) -> Result<()> {
    sqlx::query(
        "CREATE TEMPORARY TABLE next_proposals (
             LIKE discovery.proposal INCLUDING DEFAULTS, PRIMARY KEY (id)
         ) ON COMMIT DROP",
    )
    .execute(&mut *conn)
    .await?;
    for rows in staged.chunks(BATCH) {
        sqlx::query(
            "INSERT INTO next_proposals (
                 run, id, version, root, counterpart, root_digest, counterpart_digest,
                 statement, tier, confidence, scope_hashes, dependencies
             )
             SELECT
                 $1 AS run, row.id, row.version, row.root, row.counterpart, row.root_digest,
                 row.counterpart_digest, row.statement, row.tier, row.confidence,
                 row.scope_hashes, row.dependencies
             FROM
                 jsonb_to_recordset($2) AS row (
                     id text,
                     version text,
                     root text,
                     counterpart text,
                     root_digest text,
                     counterpart_digest text,
                     statement text,
                     tier text,
                     confidence bigint,
                     scope_hashes text[],
                     dependencies jsonb
                 )",
        )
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
        "INSERT INTO discovery.proposal AS p
         SELECT n.* FROM next_proposals n
         LEFT JOIN discovery.proposal old ON old.id = n.id
         WHERE old.id IS NULL OR n.scope_hashes IS DISTINCT FROM old.scope_hashes
         ON CONFLICT (id) DO UPDATE SET scope_hashes = excluded.scope_hashes",
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query("ANALYZE discovery.proposal")
        .execute(&mut *conn)
        .await?;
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
