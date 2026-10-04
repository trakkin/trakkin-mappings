use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sqlx::{Row as _, types::Json};

use super::{
    Commit, Entry,
    session::{Session, Transaction},
};
use crate::Content;

pub(super) const SAVE_STATE: &str =
    "INSERT INTO ingestion.sync_state(source,scope,value) VALUES($1,$2,$3)
     ON CONFLICT(source,scope) DO UPDATE SET value=EXCLUDED.value";

pub struct PostgresStore {
    pub(super) client: Session,
    pub(super) source: String,
    pub(super) domains: Vec<String>,
    pub(super) scope: String,
    pub(super) locked: bool,
}

fn stage_rows(
    tx: &mut Transaction<'_>,
    source: &str,
    scope: &str,
    run: &str,
    position: i64,
    payloads: &[String],
) -> Result<()> {
    tx.execute(
        "INSERT INTO ingestion.pending_discovery (source, scope, run, position, payload)
         SELECT $1, $2, $3, $4 + ordinal, payload
         FROM unnest($5::text[]) WITH ORDINALITY AS observations (payload, ordinal)",
        &[&source, &scope, &run, &position, &payloads],
    )?;
    Ok(())
}

pub(super) fn ingestion_client(url: &str) -> Result<Session> {
    Session::connect(url)
}

impl PostgresStore {
    pub fn for_catalogue(url: &str, owner: crate::registry::CatalogueOwner<'_>) -> Result<Self> {
        Self::connect(url, owner.namespace(), owner.catalogue().domains)
    }

    pub(crate) fn matches_catalogue(&self, catalogue: crate::registry::Catalogue) -> bool {
        catalogue.domains.len() == self.domains.len()
            && self
                .domains
                .iter()
                .all(|domain| catalogue.domains.contains(&domain.as_str()))
    }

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
        let mut client = ingestion_client(url)?;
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

    pub fn source(&self) -> &str {
        &self.source
    }

    pub(crate) fn ingestion_bytes(&mut self) -> Result<i64> {
        self.client
            .query_one(
                "SELECT COALESCE(sum(pg_total_relation_size(oid)), 0)::bigint
             FROM pg_class WHERE relnamespace='ingestion'::regnamespace AND relkind='r'",
                &[],
            )?
            .try_get(0)
            .map_err(Into::into)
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
                AND string_to_array(scope, ',') && $3::text[]
             UNION ALL SELECT 1 FROM ingestion.acquisitions WHERE source=$1 AND scope<>$2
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

    pub(crate) fn with_writer<T>(&mut self, run: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let already_locked = self.locked;
        self.begin()?;
        let result = run(self);
        if already_locked {
            return result;
        }
        let release = self.finish();
        result.and_then(|value| release.map(|()| value))
    }

    pub fn entries(&mut self, keys: &[String]) -> Result<BTreeMap<String, Entry>> {
        ensure!(keys.len() <= 1000, "Record lookup exceeds 1000 keys");
        if keys.is_empty() {
            return Ok(BTreeMap::new());
        }
        let statement = "SELECT key,encode(hash,'hex'),deleted,metadata,seen_run,revision FROM ingestion.records WHERE source=$1 AND key=ANY($2) AND domain=ANY($3)";
        Ok(self
            .client
            .query(statement, &[&self.source, &keys, &self.domains])
            .context("Read ingestion batch entries")?
            .into_iter()
            .map(|row| {
                (
                    row.get(0),
                    Entry {
                        hash: row.get(1),
                        deleted: row.get(2),
                        metadata: row.get(3),
                        seen_run: row.get(4),
                        revision: row.get(5),
                    },
                )
            })
            .collect())
    }

    pub fn parents(&mut self, keys: &[String]) -> Result<BTreeMap<String, String>> {
        ensure!(keys.len() <= 1000, "Parent lookup exceeds 1000 keys");
        if keys.is_empty() {
            return Ok(BTreeMap::new());
        }
        let statement = "SELECT key, parent FROM ingestion.parents
             WHERE source=$1 AND key=ANY($2) AND domain=ANY($3)";
        Ok(self
            .client
            .query(statement, &[&self.source, &keys, &self.domains])?
            .into_iter()
            .map(|row| (row.get(0), row.get(1)))
            .collect())
    }

    pub fn children(&mut self, parent: &str, after: &str) -> Result<Vec<String>> {
        let statement = "SELECT key FROM ingestion.parents WHERE source=$1 AND parent=$2
             AND key>$3 AND domain=ANY($4) ORDER BY key LIMIT 1000";
        Ok(self
            .client
            .query(statement, &[&self.source, &parent, &after, &self.domains])
            .context("Read ingestion parent membership")?
            .into_iter()
            .map(|row| row.get(0))
            .collect())
    }

    pub fn unseen(&mut self, run_id: &str, after: &str) -> Result<Vec<String>> {
        let statement =
            "SELECT key FROM ingestion.records WHERE source=$1 AND domain=ANY($2) AND NOT deleted
             AND seen_run IS DISTINCT FROM $3 AND key>$4 ORDER BY key LIMIT 1000";
        Ok(self
            .client
            .query(statement, &[&self.source, &self.domains, &run_id, &after])
            .context("Read ingestion unseen records for reconciliation")?
            .into_iter()
            .map(|row| row.get(0))
            .collect())
    }

    pub fn state(&mut self) -> Result<Value> {
        Ok(self.read_state()?.unwrap_or_else(|| json!({})))
    }

    pub(crate) fn read_state<T: DeserializeOwned>(&mut self) -> Result<Option<T>> {
        self.client
            .query_opt(
                "SELECT value FROM ingestion.sync_state WHERE source=$1 AND scope=$2 AND value<>'{}'::jsonb",
                &[&self.source, &self.scope],
            )
            .context("Load ingestion synchronization checkpoint")?
            .map(|row| row.try_get::<Json<T>, _>(0).map(|value| value.0))
            .transpose()
            .context("Decode ingestion synchronization checkpoint")
    }

    pub fn states(&mut self) -> Result<Vec<(String, Value)>> {
        self.read_states()
    }

    pub(crate) fn read_states<T: DeserializeOwned>(&mut self) -> Result<Vec<(String, T)>> {
        self.client
            .query(
                "SELECT scope,value FROM ingestion.sync_state WHERE source=$1 ORDER BY scope",
                &[&self.source],
            )?
            .into_iter()
            .map(|row| Ok((row.try_get(0)?, row.try_get::<Json<T>, _>(1)?.0)))
            .collect()
    }

    pub(crate) fn stage_discovery(
        &mut self,
        run: &str,
        state: &impl Serialize,
        observations: impl Iterator<Item = crate::Discovered>,
    ) -> Result<()> {
        ensure!(
            self.locked,
            "Acquire the source writer lock before staging discovery"
        );
        let mut tx = self.client.transaction()?;
        tx.execute(
            "DELETE FROM ingestion.pending_discovery WHERE source = $1 AND scope = $2",
            &[&self.source, &self.scope],
        )?;
        tx.execute(SAVE_STATE, &[&self.source, &self.scope, &Json(state)])?;
        let mut position = 0i64;
        let mut payloads = Vec::with_capacity(64);
        for observation in observations {
            payloads.push(serde_json::to_string(&observation)?);
            if payloads.len() == 64 {
                stage_rows(&mut tx, &self.source, &self.scope, run, position, &payloads)?;
                position += payloads.len() as i64;
                payloads.clear();
            }
        }
        if !payloads.is_empty() {
            stage_rows(&mut tx, &self.source, &self.scope, run, position, &payloads)?;
        }
        tx.commit()
    }

    pub(crate) fn pending_discovery(
        &mut self,
        run: &str,
        limit: usize,
    ) -> Result<Option<(i64, Vec<crate::Discovered>)>> {
        ensure!((1..=1000).contains(&limit), "Invalid discovery batch size");
        let rows = self.client.query(
            "SELECT position, payload FROM ingestion.pending_discovery
             WHERE source = $1 AND scope = $2 AND run = $3 ORDER BY position LIMIT $4",
            &[&self.source, &self.scope, &run, &(limit as i64)],
        )?;
        let Some(last) = rows.last() else {
            return Ok(None);
        };
        let through = last.try_get(0)?;
        let observations = rows
            .into_iter()
            .map(|row| {
                let payload: &str = row.try_get(1)?;
                serde_json::from_str(payload).context("Decode staged discovery observation")
            })
            .collect::<Result<_>>()?;
        Ok(Some((through, observations)))
    }

    pub fn commit(&mut self, commit: Commit<'_, impl Serialize>) -> Result<()> {
        self.commit_batch(commit, None)
    }

    pub(crate) fn commit_batch(
        &mut self,
        commit: Commit<'_, impl Serialize>,
        consumed: Option<(i64, u64)>,
    ) -> Result<()> {
        ensure!(
            self.locked,
            "Acquire the source writer lock before committing"
        );
        commit.batch.validate()?;
        ensure!(
            commit.seen.len() <= 1000,
            "Observation batch exceeds 1000 records"
        );
        for key in commit.batch.updates.keys().chain(commit.seen) {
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
        if !commit.batch.updates.is_empty() {
            let updates = commit
                .batch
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
            let (hashes, payloads): (Vec<_>, Vec<_>) = commit
                .batch
                .updates
                .values()
                .filter_map(|update| update.content.as_ref())
                .map(|content| (content.hash(), content.payload()))
                .unzip();
            transaction.execute(
                "WITH next_revision AS (
                    SELECT revision + 1 AS revision FROM ingestion.sources WHERE source=$1 FOR UPDATE
                 ), incoming AS MATERIALIZED (
                    SELECT * FROM jsonb_to_recordset($2) AS input(
                        key text, hash text, deleted boolean, metadata jsonb
                    )
                 ), bodies AS (
                    INSERT INTO ingestion.payloads(source, hash, payload)
                    SELECT $1, decode(hash,'hex'), payload::json
                    FROM unnest($3::text[], $4::text[]) AS b(hash, payload)
                    ON CONFLICT DO NOTHING
                 ), written AS (
                    INSERT INTO ingestion.records(source, key, revision, hash, deleted, metadata, seen_run)
                    SELECT $1, i.key, (SELECT revision FROM next_revision), coalesce(decode(i.hash,'hex'), r.hash),
                           coalesce(i.deleted, r.deleted), i.metadata,
                           CASE WHEN i.key = ANY($5) THEN $6 END
                    FROM incoming i
                    LEFT JOIN ingestion.records r ON i.hash IS NULL AND r.source=$1 AND r.key=i.key
                    ON CONFLICT (source, key) DO UPDATE SET
                        revision=excluded.revision, recorded_at=excluded.recorded_at,
                        hash=excluded.hash, deleted=excluded.deleted, metadata=excluded.metadata,
                        seen_run=coalesce(excluded.seen_run, ingestion.records.seen_run)
                    RETURNING old.source, old.key, old.revision, old.recorded_at, old.hash,
                              old.deleted, old.metadata, new.deleted AS now_deleted
                 ), archived AS (
                    INSERT INTO ingestion.record_history(
                        source, key, revision, recorded_at, hash, deleted, metadata
                    )
                    SELECT source, key, revision, recorded_at, hash, deleted, metadata
                    FROM written WHERE revision IS NOT NULL
                 )
                 UPDATE ingestion.sources SET revision=(SELECT revision FROM next_revision), item_count=item_count + (
                     SELECT count(*) FILTER (WHERE NOT now_deleted) - count(*) FILTER (WHERE NOT deleted)
                     FROM written
                 ) WHERE source=$1",
                &[&self.source, &Json(updates), &hashes, &payloads, &commit.seen, &commit.run_id],
            ).with_context(|| format!("Write ingestion record batch ({} updates)", commit.batch.updates.len()))?;
        }
        let seen = commit
            .seen
            .iter()
            .filter(|key| !commit.batch.updates.contains_key(*key))
            .collect::<Vec<_>>();
        if !seen.is_empty() {
            transaction
                .execute(
                    "UPDATE ingestion.records SET seen_run=$3 WHERE source=$1 AND key=ANY($2)
                     AND seen_run IS DISTINCT FROM $3",
                    &[&self.source, &seen, &commit.run_id],
                )
                .with_context(|| {
                    format!(
                        "Mark ingestion batch observed ({} records)",
                        commit.seen.len()
                    )
                })?;
        }
        if let Some((through, expected)) = consumed {
            let deleted = transaction.execute(
                "DELETE FROM ingestion.pending_discovery
                 WHERE source = $1 AND scope = $2 AND run = $3 AND position <= $4",
                &[&self.source, &self.scope, &commit.run_id, &through],
            )?;
            ensure!(
                deleted == expected,
                "The pending discovery batch changed before commit"
            );
        }
        transaction
            .execute(
                SAVE_STATE,
                &[&self.source, &self.scope, &Json(commit.state)],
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
    use serde_json::json;

    use super::*;
    use crate::{storage::Update, testing::Database};

    #[test]
    fn acquired_results_preserve_native_payloads_when_resuming_work() {
        let database = Database::start();
        let source = "test.saved_results";
        let mut storage =
            PostgresStore::connect(database.url.as_str(), source, &["media"]).unwrap();
        storage.begin().unwrap();
        let checkpoint = json!({"version":1,"watermark":172800});
        let acquired = crate::Acquired {
            part: Some(
                json!({"record":{"id":u64::MAX,"name":"Already acquired 日本語 \u{1f3ac}","literal":"\\u0000"}}),
            ),
            tasks: vec![crate::TaskRequest {
                key: "@page:2".into(),
                descriptor: crate::TaskDescriptor {
                    stage: Some(json!({"page":2,"scope":"fixture"})),
                    ..Default::default()
                },
            }],
            ..Default::default()
        };
        storage
            .capture(
                &checkpoint,
                "saved",
                &[crate::WorkRequest {
                    root: "media:1".into(),
                    descriptor: crate::TaskDescriptor::default(),
                }],
            )
            .unwrap();
        let task = storage.tasks(10).unwrap().remove(0);
        let generation = task.generation;
        storage.finish_task(&task, acquired.clone()).unwrap();
        drop(storage);

        let mut storage =
            PostgresStore::connect(database.url.as_str(), source, &["media"]).unwrap();
        storage.begin().unwrap();
        assert_eq!(storage.state().unwrap(), checkpoint);
        let tasks = storage.tasks(10).unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].key, "@page:2");
        assert_eq!(tasks[0].descriptor, acquired.tasks[0].descriptor);
        assert_eq!(tasks[0].generation, generation);
        let next = crate::Acquired {
            part: Some(json!({"page":2,"results":[{"id":2,"name":"Before\u{0000}After"}]})),
            ..Default::default()
        };
        storage.finish_task(&tasks[0], next.clone()).unwrap();
        drop(storage);

        let mut storage =
            PostgresStore::connect(database.url.as_str(), source, &["media"]).unwrap();
        storage.begin().unwrap();
        let pieces = storage.pieces("media:1", generation).unwrap();
        assert_eq!(pieces.len(), 2);
        assert!(pieces.iter().any(|piece| piece.part == acquired.part));
        assert!(pieces.iter().any(|piece| piece.part == next.part));
        assert_eq!(
            storage.ready_roots().unwrap(),
            vec![super::super::work::ReadyRoot {
                key: "media:1".into(),
                generation
            }]
        );
        assert!(storage.complete_root("media:1", generation).unwrap());
        assert_eq!(storage.pending_work().unwrap(), 0);
        assert_eq!(storage.state().unwrap(), checkpoint);
    }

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
        let batch = super::super::Batch {
            updates: BTreeMap::from([(
                "anime:1".into(),
                Update::record(&json!({"id":1}), json!({})).unwrap(),
            )]),
        };
        let checkpoint = json!({"private_checkpoint":"not-for-diagnostics"});
        let commit = Commit {
            state: &checkpoint,
            batch: &batch,
            seen: &["anime:1".into()],
            run_id: "fixture",
        };
        let error = storage.commit(commit).unwrap_err();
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
        storage
            .commit(Commit {
                state: &checkpoint,
                batch: &batch,
                seen: &["anime:1".into()],
                run_id: "fixture",
            })
            .unwrap();
        assert_eq!(storage.revision().unwrap(), 1);
        assert!(storage.get("anime:1").unwrap().is_some());
        assert_eq!(storage.state().unwrap(), checkpoint);
    }
}
