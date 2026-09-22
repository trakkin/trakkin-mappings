use anyhow::{Result, ensure};
use sqlx::{Row, postgres::PgRow};

use super::{MAX_BATCH_BYTES, PostgresStore, Record};

const PAGE_BYTES: i64 = MAX_BATCH_BYTES as i64;

impl Record {
    pub(super) fn read(row: &PgRow) -> Result<Self> {
        Ok(Self {
            key: row.try_get("key")?,
            revision: row.try_get("revision")?,
            hash: hex::encode(row.try_get::<&[u8], _>("hash")?),
            deleted: row.try_get("deleted")?,
            payload: row.try_get("payload")?,
            metadata: row.try_get("metadata")?,
        })
    }
}

impl PostgresStore {
    pub fn get(&mut self, key: &str) -> Result<Option<Record>> {
        let statement = "SELECT key,revision,hash,deleted,payload,metadata FROM ingestion.records
             WHERE source=$1 AND key=$2 AND domain=ANY($3)";
        self.client
            .query_opt(statement, &[&self.source, &key, &self.domains])?
            .map(|row| Record::read(&row))
            .transpose()
    }

    pub fn inspect(
        &mut self,
        after: &str,
        limit: usize,
        include_deleted: bool,
    ) -> Result<Vec<Record>> {
        ensure!(
            (1..=1000).contains(&limit),
            "Limit must be between 1 and 1000"
        );
        let rows = self.client.query(
            "WITH picked AS (
                 SELECT key, revision, hash, deleted, payload, metadata FROM ingestion.records
                 WHERE source=$1 AND domain=ANY($4) AND key>$5 AND ($6 OR NOT deleted)
                 ORDER BY key LIMIT $2
             ), sized AS (
                 SELECT p.*, row_number() OVER page = 1 OR
                        sum(octet_length(p.payload::text)::bigint + octet_length(p.metadata::text)) OVER page <= $3::bigint AS fits
                 FROM picked p
                 WINDOW page AS (ORDER BY key)
             )
             SELECT key, revision, hash, deleted, payload, metadata FROM sized WHERE fits ORDER BY key",
            &[
                &self.source,
                &(limit as i64),
                &PAGE_BYTES,
                &self.domains,
                &after,
                &include_deleted,
            ],
        )?;
        rows.iter().map(Record::read).collect()
    }

    pub fn validate(&mut self) -> Result<u64> {
        let mut after = String::new();
        let mut count = 0;
        loop {
            let records = self.inspect(&after, 1000, true)?;
            if records.is_empty() {
                break;
            }
            for record in records {
                ensure!(
                    crate::content_hash(&record.payload)? == record.hash,
                    "Payload hash mismatch for {}",
                    record.key
                );
                after = record.key;
                count += 1;
            }
        }
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::testing::{Database, publish};

    #[test]
    fn pages_stop_at_the_byte_limit() {
        let db = Database::start();
        let source = "test.pages";
        let mut store = PostgresStore::connect(db.url.as_str(), source, &["entry"]).unwrap();
        store.begin().unwrap();
        let payload = json!({"data":"x".repeat(MAX_BATCH_BYTES / 512)});
        publish(&mut store, &[("entry:000", payload)]);
        store
            .client
            .query(
                "INSERT INTO ingestion.records (source, key, revision, hash, payload, deleted, metadata)
             SELECT source, 'entry:' || lpad(i::text, 3, '0'), revision, hash, payload, deleted, metadata
             FROM ingestion.records CROSS JOIN generate_series(1, 511) i WHERE source=$1",
                &[&source],
            )
            .unwrap();
        assert_eq!(store.inspect("", 1000, true).unwrap().len(), 511);
        assert_eq!(store.inspect("entry:510", 1000, true).unwrap().len(), 1);
    }
}
