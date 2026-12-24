use anyhow::{Result, ensure};
use sqlx::{Row, postgres::PgRow};

use super::{Changes, Cursor, MAX_BATCH_BYTES, PostgresStore, Record, session::Transaction};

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
                 SELECT p.key, p.revision, p.hash, p.deleted, p.metadata, v.payload, v.raw_size, v.dictionary_id,
                        row_number() OVER page = 1 OR
                        sum(v.raw_size::bigint + octet_length(p.metadata::text)) OVER page <= $3::bigint AS fits
                 FROM picked p JOIN ingestion.payloads v USING (source, hash)
                 WINDOW page AS (ORDER BY ", $order, ")
             )
             SELECT key, revision, hash, deleted, raw_size, dictionary_id,
                    CASE WHEN fits THEN payload END AS payload,
                    CASE WHEN fits THEN metadata END AS metadata
             FROM sized ORDER BY ", $order
        )
    };
}

impl Page {
    fn decode(
        rows: Vec<PgRow>,
        limit: usize,
        mut decode: impl FnMut(PgRow) -> Result<Record>,
    ) -> Result<Self> {
        let fetched = rows.len();
        let mut records = Vec::with_capacity(fetched.min(limit));
        for row in rows.into_iter().take(limit) {
            if row.try_get::<Option<&[u8]>, _>("payload")?.is_none() {
                break;
            }
            records.push(decode(row)?);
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
        domains: &[&str],
        after_revision: i64,
        after_key: Option<&str>,
        through: i64,
        limit: usize,
    ) -> Result<Page> {
        let rows = self.query(
            page_query!(
                "SELECT source, key, revision, hash, deleted, metadata FROM ingestion.current_records
                 WHERE source=$1 AND revision BETWEEN $4 AND $6
                   AND (revision>$4 OR ($5::text IS NOT NULL AND key>$5)) AND domain=ANY($7)",
                "revision, key"
            ),
            &[
                &source,
                &(limit as i64),
                &PAGE_BYTES,
                &after_revision,
                &after_key,
                &through,
                &domains,
            ],
        )?;
        Page::decode(rows, limit, |row| self.record(row))
    }
}

impl PostgresStore {
    pub fn get(&mut self, key: &str) -> Result<Option<Record>> {
        let statement = "SELECT record.key,record.revision,record.hash,record.deleted,body.payload,record.metadata,body.raw_size,body.dictionary_id
             FROM ingestion.current_records record JOIN ingestion.payloads body USING(source,hash)
             WHERE record.source=$1 AND record.key=$2 AND record.domain=ANY($3)";
        self.client
            .query_opt(statement, &[&self.source, &key, &self.domains])?
            .map(|row| self.client.record(row))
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
                "SELECT source, key, revision, hash, deleted, metadata FROM ingestion.current_records
                 WHERE source=$1 AND domain=ANY($4) AND key>$5 AND ($6 OR NOT deleted)",
                "key"
            ),
            &[&self.source, &(limit as i64), &PAGE_BYTES, &self.domains, &after, &include_deleted],
        )?;
        Ok(Page::decode(rows, limit, |row| self.client.record(row))?.records)
    }

    pub fn changes(
        &mut self,
        after: &Cursor,
        through: Option<i64>,
        limit: usize,
    ) -> Result<Changes> {
        ensure!(
            (1..=1000).contains(&limit),
            "Limit must be between 1 and 1000"
        );
        let mut transaction = self.client.snapshot(true)?;
        let head = transaction.query_one(
            "SELECT revision,history_floor FROM ingestion.sources WHERE source=$1",
            &[&self.source],
        )?;
        let head_revision: i64 = head.get(0);
        let floor: i64 = head.get(1);
        let through = through.unwrap_or(head_revision);
        ensure!(
            after.revision > floor || after.revision == floor && after.key.is_none(),
            "Change cursor expired; rebuild from current records"
        );
        ensure!(
            after.revision >= 0 && through >= after.revision && through <= head_revision,
            "Invalid change revision window"
        );
        let rows = transaction.query(
            page_query!(
                "SELECT source, key, revision, hash, deleted,
                        metadata || coalesce(c.fields, '{}'::jsonb) AS metadata
                 FROM ingestion.record_versions v
                 LEFT JOIN ingestion.record_contexts c ON c.id=v.context_id
                 WHERE source=$1 AND revision BETWEEN $4 AND $6
                   AND (revision>$4 OR ($5::text IS NOT NULL AND key>$5))
                   AND split_part(key,':',1)=ANY($7)",
                "revision, key"
            ),
            &[
                &self.source,
                &(limit as i64),
                &PAGE_BYTES,
                &after.revision,
                &after.key,
                &through,
                &self.domains,
            ],
        )?;
        let Page { records, complete } = Page::decode(rows, limit, |row| transaction.record(row))?;
        let cursor = if complete {
            Cursor {
                revision: through,
                key: None,
            }
        } else {
            let record = records.last().unwrap();
            Cursor {
                revision: record.revision,
                key: Some(record.key.clone()),
            }
        };
        transaction.commit()?;
        Ok(Changes {
            records,
            cursor,
            through,
            complete,
        })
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
    fn compressed_pages_resume_within_a_revision_at_the_decoded_byte_limit() {
        let db = Database::start();
        let source = "test.pages";
        let mut store = PostgresStore::connect(db.url.as_str(), source, &["entry"]).unwrap();
        store.begin().unwrap();
        let payload = json!({"data":"x".repeat(MAX_BATCH_BYTES / 512)});
        publish(&mut store, &[("entry:000", payload, json!({}))]);
        store
            .client
            .execute(
                "INSERT INTO ingestion.records (source, key, revision, hash, deleted, metadata)
             SELECT source, 'entry:' || lpad(i::text, 3, '0'), revision, hash, deleted, metadata
             FROM ingestion.records CROSS JOIN generate_series(1, 511) i WHERE source=$1",
                &[&source],
            )
            .unwrap();
        assert_eq!(store.inspect("", 1000, true).unwrap().len(), 511);
        let first = store.changes(&Cursor::default(), None, 1000).unwrap();
        assert!(!first.complete);
        assert_eq!(first.records.len(), 511);
        assert_eq!(first.cursor.key.as_deref(), Some("entry:510"));
        let last = store
            .changes(&first.cursor, Some(first.through), 1000)
            .unwrap();
        assert!(last.complete);
        assert_eq!(last.records.len(), 1);
        assert_eq!(last.records[0].key, "entry:511");
        assert_eq!(last.cursor.revision, 1);
        assert!(last.cursor.key.is_none());
    }
}
