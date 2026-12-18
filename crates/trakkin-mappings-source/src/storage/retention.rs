use anyhow::{Result, bail, ensure};
use serde::Serialize;
use sqlx::Row;

use super::PostgresStore;

#[derive(Default, Serialize)]
pub struct Pruned {
    pub history_floor: i64,
    pub versions_removed: u64,
    pub payloads_removed: u64,
}

impl PostgresStore {
    pub fn prune_history(&mut self, through: i64) -> Result<Pruned> {
        ensure!(through >= 0, "Invalid history floor");
        let mut result = Pruned::default();
        self.client.execute(
            "CREATE TEMP TABLE IF NOT EXISTS pruned_versions (hash bytea NOT NULL, context_id bigint)
             ON COMMIT DELETE ROWS",
            &[],
        )?;
        loop {
            let mut tx = self.client.transaction()?;
            let source = &self.source;
            let locked: bool = tx.query_one(
                "SELECT pg_try_advisory_xact_lock(hashtextextended('trakkin-ingestion:' || $1, 0))",
                &[source],
            )?.get(0);
            if !locked {
                tx.commit()?;
                bail!("Another ingestion writer is active for {source}");
            }
            let row = tx.query_one(
                "SELECT revision, history_floor FROM ingestion.sources WHERE source=$1 FOR NO KEY UPDATE",
                &[source],
            )?;
            let head: i64 = row.get(0);
            let floor: i64 = row.get(1);
            if through > head {
                tx.commit()?;
                bail!("History floor exceeds source revision {head}");
            }
            if floor >= through {
                result.history_floor = floor;
                tx.commit()?;
                break;
            }
            if let Some(cursor) = tx.query_opt(
                "SELECT CASE WHEN rebuilding THEN 0 WHEN key IS NULL THEN revision ELSE revision - 1 END
                 FROM ingestion.projection_cursor WHERE source=$1 FOR SHARE",
                &[source],
            )? {
                let projected: i64 = cursor.get(0);
                if through > projected {
                    tx.commit()?;
                    bail!("Projection only complete through revision {projected}");
                }
            }
            let next = through.min(floor.saturating_add(16));
            let removed = tx.execute(
                "WITH retired AS (
                    DELETE FROM ingestion.record_history
                    WHERE source=$1 AND superseded<=$2
                    RETURNING hash, context_id
                 )
                 INSERT INTO pg_temp.pruned_versions SELECT hash, context_id FROM retired",
                &[source, &next],
            )?;
            result.versions_removed += removed;
            if removed > 0 {
                result.payloads_removed += tx.execute(
                    "DELETE FROM ingestion.payloads p
                     USING (SELECT DISTINCT hash FROM pg_temp.pruned_versions) retired
                     WHERE p.source=$1 AND p.hash=retired.hash
                     AND NOT EXISTS (SELECT 1 FROM ingestion.record_versions v
                                     WHERE v.source=p.source AND v.hash=p.hash)",
                    &[source],
                )?;
                tx.execute(
                    "DELETE FROM ingestion.record_contexts c
                     USING (SELECT DISTINCT context_id FROM pg_temp.pruned_versions
                            WHERE context_id IS NOT NULL) retired
                     WHERE c.id=retired.context_id
                     AND NOT EXISTS (SELECT 1 FROM ingestion.record_versions v WHERE v.context_id=c.id)",
                    &[],
                )?;
            }
            tx.execute(
                "DELETE FROM ingestion.retired_item WHERE source=$1 AND revision<=$2",
                &[source, &next],
            )?;
            tx.execute(
                "DELETE FROM ingestion.removed_identifier WHERE source=$1 AND revision<=$2",
                &[source, &next],
            )?;
            tx.execute(
                "UPDATE ingestion.sources SET history_floor=$2 WHERE source=$1",
                &[source, &next],
            )?;
            tx.commit()?;
            result.history_floor = next;
            if next == through {
                break;
            }
        }
        Ok(result)
    }
}
