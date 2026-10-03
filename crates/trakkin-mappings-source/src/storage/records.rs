use anyhow::{Result, ensure};
use sqlx::{Row, postgres::PgRow};

use super::{MAX_BATCH_BYTES, PostgresStore, Record, session::Transaction};

const PAGE_BYTES: i64 = MAX_BATCH_BYTES as i64;

pub(super) struct Page {
    pub records: Vec<Record>,
    pub complete: bool,
}

macro_rules! page_query {
    ($records:literal, $order:literal) => {
        concat!(
            "WITH picked AS (", $records, " ORDER BY ", $order, " LIMIT $2::bigint + 1
             ), sized AS (
                 SELECT p.key, p.revision, p.hash, p.deleted, p.metadata, p.payload,
                        row_number() OVER page = 1 OR
                        sum(octet_length(p.payload::text)::bigint + octet_length(p.metadata::text)) OVER page <= $3::bigint AS fits
                 FROM picked p
                 WINDOW page AS (ORDER BY ", $order, ")
             )
             SELECT key, revision, hash, deleted, fits,
                    CASE WHEN fits THEN payload END AS payload,
                    CASE WHEN fits THEN metadata END AS metadata
             FROM sized ORDER BY ", $order
        )
    };
}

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

impl Page {
    fn decode(rows: Vec<PgRow>, limit: usize) -> Result<Self> {
        let fetched = rows.len();
        let mut records = Vec::with_capacity(fetched.min(limit));
        for row in rows.iter().take(limit) {
            if !row.try_get::<bool, _>("fits")? {
                break;
            }
            records.push(Record::read(row)?);
        }
        Ok(Self {
            complete: records.len() == fetched,
            records,
        })
    }
}

impl Transaction<'_> {
    pub(super) fn projection_page(
        &mut self,
        source: &str,
        after_revision: i64,
        after_key: Option<&str>,
        through: i64,
        limit: usize,
    ) -> Result<Page> {
        let rows = self.query(
            page_query!(
                "SELECT key, revision, hash, deleted, payload, metadata FROM ingestion.records
                 WHERE source=$1 AND revision BETWEEN $4 AND $6
                   AND (revision>$4 OR ($5::text IS NOT NULL AND key>$5))",
                "revision, key"
            ),
            &[
                &source,
                &(limit as i64),
                &PAGE_BYTES,
                &after_revision,
                &after_key,
                &through,
            ],
        )?;
        Page::decode(rows, limit)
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
            page_query!(
                "SELECT key, revision, hash, deleted, payload, metadata FROM ingestion.records
                 WHERE source=$1 AND domain=ANY($4) AND key>$5 AND ($6 OR NOT deleted)",
                "key"
            ),
            &[
                &self.source,
                &(limit as i64),
                &PAGE_BYTES,
                &self.domains,
                &after,
                &include_deleted,
            ],
        )?;
        Ok(Page::decode(rows, limit)?.records)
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
        publish(&mut store, &[("entry:000", payload, json!({}))]);
        store
            .client
            .execute(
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
