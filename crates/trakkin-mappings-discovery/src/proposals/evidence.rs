use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use serde_json::{Value, json};
use sqlx::PgConnection;
use trakkin_mappings_corpus::{Edit, Patch, Snapshot};
use trakkin_mappings_language::{Digest, NativeRef, domain_digest, parse_record};

use crate::{
    consistency::{additions, component, endpoints},
    patch::{Action, Decisions},
    select::Discovered,
};

pub fn review_scope(snapshot: &Snapshot, patch: &Patch) -> Result<Option<Digest>> {
    let mut roots = BTreeSet::new();
    for edit in &patch.edits {
        if let Edit::Replace { id, .. } | Edit::Remove { id, .. } = edit {
            let Some(previous) = snapshot.get(id) else {
                return Ok(None);
            };
            roots.extend(
                previous
                    .record
                    .statement()
                    .selections()
                    .map(|s| s.root.clone()),
            );
        }
        if let Edit::Add { text } | Edit::Replace { text, .. } = edit {
            let record = parse_record(text, Default::default())?;
            roots.extend(record.statement().selections().map(|s| s.root.clone()));
        }
    }
    let mut versions = BTreeMap::new();
    let scope = component(snapshot, &BTreeMap::new(), roots.iter(), |id, _| {
        let record = &snapshot.get(id).expect("indexed assertion").record;
        versions.insert(id.clone(), record.revision().clone());
    });
    if scope.is_none() {
        return Ok(None);
    }
    let digest = domain_digest(
        "trakkin:review-scope:v1",
        &serde_json::to_vec(&(&roots, versions))?,
    );
    Ok(Some(digest))
}

pub(crate) async fn stage(
    conn: &mut PgConnection,
    decisions: &Decisions<'_>,
    snapshot: &Snapshot,
    selected: &[Discovered],
    pins: &BTreeMap<String, i64>,
    commit: bool,
) -> Result<Vec<Value>> {
    let mappings = &decisions.proposals;
    let additions = if commit && !mappings.is_empty() {
        let added = decisions
            .changes
            .iter()
            .filter(|c| c.action == Action::Add)
            .map(|c| &c.id)
            .collect::<BTreeSet<_>>();
        additions(selected.iter().filter(|m| added.contains(&m.id)))
    } else {
        BTreeMap::new()
    };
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
            let scope =
                component(snapshot, &additions, endpoints(mapping), |_, _| {}).map(|roots| {
                    roots
                        .into_iter()
                        .map(|root| Digest::of_bytes(root.as_str().as_bytes()))
                        .collect::<Vec<_>>()
                });
            row["scope_hashes"] = json!(scope);
            rows.push(row);
        }
    }
    Ok(rows)
}
