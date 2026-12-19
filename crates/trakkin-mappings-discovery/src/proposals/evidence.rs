use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use serde_json::{Value, json};
use sqlx::PgConnection;
use trakkin_mappings_language::{NativeRef, domain_digest};

use crate::{consistency::endpoints, select::Discovered};

pub(crate) async fn stage(
    conn: &mut PgConnection,
    mappings: &[&Discovered],
    pins: &BTreeMap<String, i64>,
) -> Result<Vec<Value>> {
    let mut rows = Vec::with_capacity(mappings.len());
    for batch in mappings.chunks(4096) {
        let refs = batch
            .iter()
            .flat_map(|m| endpoints(m).map(NativeRef::as_str))
            .collect::<Vec<_>>();
        let items: Vec<(String, String, i64, Option<String>)> = sqlx::query_as(
            "SELECT p.source, p.reference, p.revision, i.digest
             FROM ingestion.native_projection p
             LEFT JOIN ingestion.item i USING (source, key)
             WHERE p.reference = ANY($1)",
        )
        .bind(refs)
        .fetch_all(&mut *conn)
        .await?;
        let digests = items
            .into_iter()
            .filter(|(source, _, revision, _)| pins.get(source).is_some_and(|pin| revision <= pin))
            .map(|(_, root, revision, digest)| (root, (revision, digest)))
            .collect::<BTreeMap<_, _>>();
        let digest = |root: &NativeRef| {
            digests
                .get(root.as_str())
                .and_then(|r| r.1.as_deref())
                .unwrap_or_default()
        };
        for mapping in batch {
            let dependencies = endpoints(mapping).collect::<BTreeSet<_>>().into_iter().map(|root| {
                json!({"reference":root,"revision":digests.get(root.as_str()).map(|r| r.0)})
            }).collect::<Vec<_>>();
            let mut row = json!({
                "id": mapping.id, "meaning": mapping.meaning,
                "root": mapping.left, "counterpart": mapping.right,
                "statement": mapping.text, "rule": mapping.rule,
                "priority": mapping.priority, "tier": mapping.tier, "confidence": mapping.confidence,
                "root_digest":digest(&mapping.left),
                "counterpart_digest":digest(&mapping.right),
                "dependencies":dependencies,
            });
            let version = domain_digest("trakkin:proposal:v1", &serde_json::to_vec(&row)?);
            row["version"] = json!(version);
            rows.push(row);
        }
    }
    Ok(rows)
}
