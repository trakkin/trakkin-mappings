use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sqlx::{Row as _, types::Json};

use super::{Batch, session::Session};
use crate::Content;

pub struct PostgresStore {
    pub(super) client: Session,
    pub(super) source: String,
    pub(super) domains: Vec<String>,
    scope: String,
    locked: bool,
}

impl PostgresStore {
    pub fn connect(url: &str, source: &str, domains: &[&str]) -> Result<Self> {
        ensure!(!source.is_empty(), "Source must not be empty");
        ensure!(
            !domains.is_empty(),
            "Select at least one acquisition domain"
        );
        let mut domains: Vec<String> = domains.iter().map(|domain| (*domain).into()).collect();
        domains.sort();
        domains.dedup();
        for domain in &domains {
            ensure!(
                !domain.is_empty()
                    && domain.bytes().all(|byte| byte.is_ascii_lowercase()
                        || byte.is_ascii_digit()
                        || byte == b'_'),
                "Invalid acquisition domain"
            );
        }
        let mut client = Session::connect(url)?;
        let mut transaction = client.transaction()?;
        transaction
            .execute(
                "INSERT INTO ingestion.sources(source) VALUES ($1) ON CONFLICT DO NOTHING",
                &[&source],
            )
            .context("Register ingestion source")?;
        transaction
            .commit()
            .context("Commit ingestion schema initialization")?;
        Ok(Self {
            client,
            source: source.into(),
            scope: domains.join(","),
            domains,
            locked: false,
        })
    }

    fn lock(&mut self) -> Result<()> {
        if !self.locked {
            self.locked = self
                .client
                .query_one(
                    "SELECT pg_try_advisory_lock(hashtextextended('trakkin-ingestion:' || $1, 0))",
                    &[&self.source],
                )
                .context("Acquire ingestion source writer lock")?
                .get(0);
        }
        ensure!(
            self.locked,
            "Another ingestion writer is active for {}",
            self.source
        );
        Ok(())
    }

    pub fn begin(&mut self) -> Result<()> {
        let already_locked = self.locked;
        self.lock()?;
        let result = self.check_scope();
        if result.is_err() && !already_locked {
            self.finish()?;
        }
        result
    }

    fn check_scope(&mut self) -> Result<()> {
        ensure!(
            self.client
                .query_opt(
                    "SELECT 1 FROM ingestion.sync_state WHERE source=$1 AND scope<>$2
                AND string_to_array(scope, ',') && $3::text[] LIMIT 1",
                    &[&self.source, &self.scope, &self.domains],
                )
                .context("Check catalogue replication ownership")?
                .is_none(),
            "Another catalogue owns one or more selected domains"
        );
        Ok(())
    }

    pub fn finish(&mut self) -> Result<()> {
        if self.locked {
            self.client
                .query_one(
                    "SELECT pg_advisory_unlock(hashtextextended('trakkin-ingestion:' || $1, 0))",
                    &[&self.source],
                )
                .context("Release ingestion source writer lock")?;
            self.locked = false;
        }
        Ok(())
    }

    pub fn state(&mut self) -> Result<Value> {
        Ok(self
            .client
            .query_opt(
                "SELECT value FROM ingestion.sync_state WHERE source=$1 AND scope=$2",
                &[&self.source, &self.scope],
            )
            .context("Load ingestion synchronization checkpoint")?
            .map_or_else(|| json!({}), |row| row.get(0)))
    }

    pub fn commit(&mut self, state: &Value, batch: &Batch) -> Result<()> {
        ensure!(
            self.locked,
            "Acquire the source writer lock before committing"
        );
        batch.validate()?;
        for key in batch.updates.keys() {
            let (domain, native) = key.split_once(':').context("Unqualified record key")?;
            ensure!(
                self.domains.iter().any(|selected| selected == domain) && !native.is_empty(),
                "Record outside acquisition scope"
            );
        }
        let mut transaction = self
            .client
            .transaction()
            .context("Begin ingestion batch transaction")?;
        if !batch.updates.is_empty() {
            let updates = batch
                .updates
                .iter()
                .map(|(key, update)| {
                    json!({
                        "key": key,
                        "metadata": update.metadata,
                        "hash": update.content.as_ref().map(Content::hash),
                        "deleted": update.content.as_ref().map(Content::deleted),
                    })
                })
                .collect::<Vec<_>>();
            let (keys, payloads): (Vec<_>, Vec<_>) = batch
                .updates
                .iter()
                .filter_map(|(key, update)| Some((key, update.content.as_ref()?.payload())))
                .unzip();
            transaction.execute(
                "WITH next_revision AS (
                    SELECT revision + 1 AS revision FROM ingestion.sources WHERE source=$1 FOR UPDATE
                 ), incoming AS MATERIALIZED (
                    SELECT * FROM jsonb_to_recordset($2) AS input(
                        key text, hash text, deleted boolean, metadata jsonb
                    )
                 ), written AS (
                    INSERT INTO ingestion.records(source, key, revision, hash, payload, deleted, metadata)
                    SELECT $1, i.key, (SELECT revision FROM next_revision), coalesce(decode(i.hash,'hex'), r.hash),
                           coalesce(b.payload::json, r.payload), coalesce(i.deleted, r.deleted), i.metadata
                    FROM incoming i
                    LEFT JOIN unnest($3::text[], $4::text[]) AS b(key, payload) USING (key)
                    LEFT JOIN ingestion.records r ON i.hash IS NULL AND r.source=$1 AND r.key=i.key
                    ON CONFLICT (source, key) DO UPDATE SET
                        revision=excluded.revision, recorded_at=excluded.recorded_at,
                        hash=excluded.hash, payload=excluded.payload, deleted=excluded.deleted, metadata=excluded.metadata
                 )
                 UPDATE ingestion.sources SET revision=(SELECT revision FROM next_revision) WHERE source=$1",
                &[&self.source, &Json(updates), &keys, &payloads],
            ).with_context(|| format!("Write ingestion record batch ({} updates)", batch.updates.len()))?;
        }
        transaction
            .execute(
                "INSERT INTO ingestion.sync_state(source,scope,value) VALUES($1,$2,$3)
                 ON CONFLICT(source,scope) DO UPDATE SET value=EXCLUDED.value",
                &[&self.source, &self.scope, &state],
            )
            .context("Persist ingestion synchronization checkpoint")?;
        transaction
            .commit()
            .context("Commit ingestion record batch")?;
        Ok(())
    }

    pub fn revision(&mut self) -> Result<i64> {
        Ok(self
            .client
            .query_one(
                "SELECT revision FROM ingestion.sources WHERE source=$1",
                &[&self.source],
            )?
            .get(0))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::json;

    use super::*;
    use crate::{storage::Update, testing::Database};

    #[test]
    fn checkpoint_timeout_identifies_operation_and_rolls_back_batch() {
        let database = Database::start();
        let mut storage =
            PostgresStore::connect(database.url.as_str(), "example.c", &["anime"]).unwrap();
        storage.begin().unwrap();
        storage.client.batch_execute(
            "CREATE FUNCTION ingestion.delay_checkpoint() RETURNS trigger LANGUAGE plpgsql AS $$
             BEGIN PERFORM pg_sleep(1); RETURN NEW; END $$;
             CREATE TRIGGER delay_checkpoint BEFORE INSERT ON ingestion.sync_state
             FOR EACH ROW EXECUTE FUNCTION ingestion.delay_checkpoint();
             SET statement_timeout = '100ms';",
        ).unwrap();
        let batch = Batch {
            updates: BTreeMap::from([(
                "anime:1".into(),
                Update::record(&json!({"id":1}), json!({})).unwrap(),
            )]),
        };
        let checkpoint = json!({"private_checkpoint":"not-for-diagnostics"});
        let error = storage.commit(&checkpoint, &batch).unwrap_err();
        assert_eq!(
            error.to_string(),
            "Persist ingestion synchronization checkpoint"
        );
        assert_eq!(
            error
                .downcast_ref::<sqlx::Error>()
                .unwrap()
                .as_database_error()
                .unwrap()
                .code()
                .as_deref(),
            Some("57014")
        );
        assert!(!format!("{error:#}").contains("not-for-diagnostics"));
        storage.client.batch_execute("SET statement_timeout = '120s'; DROP TRIGGER delay_checkpoint ON ingestion.sync_state").unwrap();
        assert_eq!(storage.revision().unwrap(), 0);
        assert!(storage.inspect("", 10, true).unwrap().is_empty());
        assert_eq!(storage.state().unwrap(), json!({}));
        storage.commit(&checkpoint, &batch).unwrap();
        assert_eq!(storage.revision().unwrap(), 1);
        assert!(storage.get("anime:1").unwrap().is_some());
        assert_eq!(storage.state().unwrap(), checkpoint);
    }
}
