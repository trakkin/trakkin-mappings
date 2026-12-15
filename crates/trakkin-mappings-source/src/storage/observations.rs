use std::{
    collections::BTreeMap,
    num::NonZeroUsize,
    sync::{Mutex, mpsc},
    thread,
};

use anyhow::{Context, Result, ensure};
use sqlx::{Row as _, postgres::PgRow};

use super::{
    Record,
    payloads::Decoders,
    session::{Parameter, Session},
};

pub const OBSERVATION_CONNECTIONS: NonZeroUsize = NonZeroUsize::new(8).unwrap();

pub struct ObservationReader<'a> {
    connection: &'a mut sqlx::PgConnection,
    runtime: &'a tokio::runtime::Runtime,
    decoders: &'a mut Decoders,
    remaining: usize,
    remaining_bytes: i64,
    inputs: Option<Vec<super::Input>>,
}

pub fn with_observations<T>(
    url: &str,
    read: impl FnOnce(&mut ObservationReader<'_>) -> Result<T>,
) -> Result<T> {
    read_snapshot(&mut Session::read_only(url)?, 4096, read)
}

pub fn with_read_only_observations<T>(
    url: &str,
    read: impl FnOnce(&mut ObservationReader<'_>) -> Result<T>,
) -> Result<T> {
    read_snapshot(&mut Session::read_only(url)?, 96, read)
}

pub fn with_observation_batches<B: Send, R: Send>(
    url: &str,
    connections: NonZeroUsize,
    batches: impl IntoIterator<Item = B>,
    read: impl Fn(&mut ObservationReader<'_>, B) -> Result<R> + Sync,
    mut collect: impl FnMut(R) -> Result<()>,
) -> Result<()> {
    let mut batches = batches.into_iter().enumerate().peekable();
    if batches.peek().is_none() {
        return Ok(());
    }
    let (work, queue) = mpsc::channel::<(usize, B)>();
    let queue = Mutex::new(queue);
    let (finished, results) = mpsc::channel::<(usize, Result<R>)>();
    thread::scope(|scope| {
        for _ in 0..connections.get() {
            let (queue, finished, read) = (&queue, finished.clone(), &read);
            scope.spawn(crate::registry::inherit(move || {
                let mut client = None;
                while let Ok((index, batch)) = next_batch(queue) {
                    let result = connect(&mut client, url).and_then(|client| {
                        read_snapshot(client, 4096, |reader| read(reader, batch))
                    });
                    let failed = result.is_err();
                    if finished.send((index, result)).is_err() || failed {
                        break;
                    }
                }
            }));
        }
        drop(finished);
        let outcome = (|| {
            let limit = connections.get() * 2;
            let mut pending = BTreeMap::new();
            let (mut dispatched, mut delivered) = (0, 0);
            loop {
                while dispatched - delivered < limit
                    && let Some(batch) = batches.next()
                {
                    work.send(batch)
                        .map_err(|_| anyhow::anyhow!("Observation workers stopped"))?;
                    dispatched += 1;
                }
                if delivered == dispatched {
                    return Ok(());
                }
                let (index, result) = results.recv().context("Observation workers stopped")?;
                pending.insert(index, result);
                while let Some(result) = pending.remove(&delivered) {
                    collect(result?)?;
                    delivered += 1;
                }
            }
        })();
        drop(work);
        outcome
    })
}

fn connect<'a>(client: &'a mut Option<Session>, url: &str) -> Result<&'a mut Session> {
    if client.is_none() {
        *client = Some(Session::read_only(url)?);
    }
    Ok(client.as_mut().expect("connected session"))
}

fn next_batch<B>(queue: &Mutex<mpsc::Receiver<(usize, B)>>) -> Result<(usize, B), mpsc::RecvError> {
    queue.lock().map_err(|_| mpsc::RecvError)?.recv()
}

fn read_snapshot<T>(
    client: &mut Session,
    budget: usize,
    read: impl FnOnce(&mut ObservationReader<'_>) -> Result<T>,
) -> Result<T> {
    let mut transaction = client.snapshot(true)?;
    let (connection, runtime, decoders) = transaction.parts();
    let mut reader = ObservationReader::new(connection, runtime, decoders, budget);
    let result = read(&mut reader)?;
    transaction.commit()?;
    Ok(result)
}

impl ObservationReader<'_> {
    fn new<'a>(
        connection: &'a mut sqlx::PgConnection,
        runtime: &'a tokio::runtime::Runtime,
        decoders: &'a mut Decoders,
        limit: usize,
    ) -> ObservationReader<'a> {
        ObservationReader {
            connection,
            runtime,
            decoders,
            remaining: limit.min(4096),
            remaining_bytes: if limit <= 96 { 32 } else { 128 } * 1024 * 1024,
            inputs: None,
        }
    }

    pub fn recording<T>(&mut self, read: impl FnOnce(&mut Self) -> T) -> (T, Vec<super::Input>) {
        let outer = self.inputs.replace(Vec::new());
        let value = read(self);
        let inputs = std::mem::replace(&mut self.inputs, outer).unwrap_or_default();
        if let Some(outer) = &mut self.inputs {
            outer.extend(inputs.iter().cloned());
        }
        (value, inputs)
    }

    fn query<'q>(
        &mut self,
        query: &'static str,
        params: &[&'q dyn Parameter<'q>],
    ) -> Result<Vec<PgRow>> {
        self.runtime
            .block_on(
                sqlx::query_with(query, super::session::arguments(params)?)
                    .fetch_all(&mut *self.connection),
            )
            .map_err(Into::into)
    }

    pub fn revisions(&mut self, source: &str) -> Result<(i64, i64)> {
        self.query(
            "SELECT revision, history_floor FROM ingestion.sources WHERE source = $1",
            &[&source],
        )?
        .first()
        .map(|row| Ok((row.try_get(0)?, row.try_get(1)?)))
        .unwrap_or(Ok((0, 0)))
    }

    pub fn ensure_structure_ready(
        &mut self,
        source: &str,
        root: &str,
        parent: Option<&str>,
    ) -> Result<()> {
        self.ensure_no_pending(
            root,
            "SELECT EXISTS(SELECT 1 FROM ingestion.acquisitions WHERE source=$1
             AND pending AND root IN ($2,$3))",
            &[&source, &root, &parent],
        )
    }

    pub(crate) fn ensure_no_pending<'q>(
        &mut self,
        root: &str,
        blockers: &'static str,
        params: &[&'q dyn Parameter<'q>],
    ) -> Result<()> {
        let pending: bool = self
            .query(blockers, params)?
            .first()
            .context("Missing structure readiness result")?
            .try_get(0)?;
        if pending {
            return Err(super::PendingAcquisition(root.into()).into());
        }
        Ok(())
    }

    pub fn get(&mut self, source: &str, key: &str) -> Result<Option<Record>> {
        Ok(self.get_many(source, &[key])?.pop())
    }

    pub fn ensure_roots_ready(&mut self, source: &str, roots: &[&str]) -> Result<()> {
        if roots.is_empty() {
            return Ok(());
        }
        let blocked: Option<String> = self.query(
            "SELECT root FROM ingestion.acquisitions WHERE source = $1 AND pending AND root = ANY($2)
             ORDER BY root LIMIT 1",
            &[&source, &roots],
        )?.first().map(|row| row.try_get(0)).transpose()?;
        if let Some(root) = blocked {
            return Err(super::PendingAcquisition(root).into());
        }
        Ok(())
    }

    pub fn get_many(&mut self, source: &str, keys: &[&str]) -> Result<Vec<Record>> {
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        self.remaining = self
            .remaining
            .checked_sub(keys.len())
            .context("source observation read limit exceeded")?;
        let remaining_bytes = self.remaining_bytes;
        let rows = self.query(
            "WITH picked AS (
                SELECT r.key, r.revision, r.hash, r.deleted, v.payload, r.metadata, v.raw_size, v.dictionary_id,
                    (sum(v.raw_size::bigint + octet_length(r.metadata::text)) OVER ())::bigint AS bytes
                FROM ingestion.current_records r JOIN ingestion.payloads v USING (source, hash)
                WHERE r.source = $1 AND r.key = ANY($2)
             ) SELECT key, revision, hash, deleted,
                CASE WHEN bytes <= $3 THEN payload END AS payload,
                CASE WHEN bytes <= $3 THEN metadata END AS metadata, bytes, raw_size, dictionary_id
             FROM picked",
            &[&source, &keys, &remaining_bytes],
        )?;
        if let Some(row) = rows.first() {
            let bytes: i64 = row.try_get(6)?;
            ensure!(
                bytes <= self.remaining_bytes,
                "Aggregate source observation byte limit exceeded"
            );
            self.remaining_bytes -= bytes;
        }
        let records = rows
            .into_iter()
            .map(|row| self.decoders.record(row, self.connection, self.runtime))
            .collect::<Result<Vec<_>>>()?;
        if let Some(inputs) = &mut self.inputs {
            let found = records
                .iter()
                .map(|record| (record.key.as_str(), record))
                .collect::<BTreeMap<_, _>>();
            inputs.extend(keys.iter().map(|key| super::Input {
                source: source.into(),
                key: (*key).into(),
                revision: found.get(key).map(|record| record.revision),
            }));
        }
        Ok(records)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::{
        storage::{PostgresStore, index_native},
        testing::{Database, publish},
    };

    #[test]
    fn observation_batches_deliver_in_order_and_stop_at_the_first_failure() {
        let database = Database::start();
        let url = database.url.as_str();
        PostgresStore::connect(url, "example", &["media"]).unwrap();
        let connections = NonZeroUsize::new(4).unwrap();
        let mut delivered = Vec::new();
        with_observation_batches(
            url,
            connections,
            0..64u64,
            |reader, batch| {
                assert!(reader.get("example", "media:1")?.is_none());
                std::thread::sleep(std::time::Duration::from_millis((64 - batch) % 5));
                Ok(batch * 2)
            },
            |doubled| {
                delivered.push(doubled);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(
            delivered,
            (0..64).map(|batch| batch * 2).collect::<Vec<_>>()
        );

        let mut delivered = Vec::new();
        let failure = with_observation_batches(
            url,
            connections,
            0..64u64,
            |_, batch| {
                anyhow::ensure!(batch != 37, "batch {batch} failed");
                Ok(batch)
            },
            |batch| {
                delivered.push(batch);
                Ok(())
            },
        )
        .unwrap_err();
        assert_eq!(failure.to_string(), "batch 37 failed");
        assert_eq!(delivered, (0..37).collect::<Vec<_>>());

        let stopped = with_observation_batches(
            url,
            connections,
            0..64u64,
            |_, batch| Ok(batch),
            |batch| {
                anyhow::ensure!(batch != 5, "stopped at {batch}");
                Ok(())
            },
        )
        .unwrap_err();
        assert_eq!(stopped.to_string(), "stopped at 5");
    }

    #[test]
    fn observation_batches_keep_snapshot_budgets_and_missing_keys() {
        let database = Database::start();
        let url = database.url.as_str();
        let source = "example";
        let mut writer = PostgresStore::connect(url, source, &["media"]).unwrap();
        writer.begin().unwrap();
        publish(
            &mut writer,
            &[
                (
                    "media:1",
                    json!({"id": 1, "repeat": "x".repeat(8192)}),
                    json!({}),
                ),
                ("media:2", json!({"id": 2}), json!({})),
            ],
        );
        with_read_only_observations(url, |reader| {
            reader.remaining = 3;
            let mut rows = reader.get_many(source, &["media:2", "media:99", "media:1"])?;
            rows.sort_unstable_by(|a, b| a.key.cmp(&b.key));
            assert_eq!(
                rows.iter().map(|row| row.key.as_str()).collect::<Vec<_>>(),
                ["media:1", "media:2"]
            );
            assert!(reader.get(source, "media:1").is_err());
            Ok(())
        })
        .unwrap();
        with_read_only_observations(url, |reader| {
            let bytes = reader.remaining_bytes;
            reader.get(source, "media:1")?.unwrap();
            reader.remaining_bytes = bytes - reader.remaining_bytes;
            assert!(reader.remaining_bytes > 8192);
            assert!(
                reader
                    .get_many(source, &["media:1", "media:2"])
                    .unwrap_err()
                    .to_string()
                    .contains("byte limit")
            );
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn verification_inputs_cover_members_and_pins_reject_later_changes() {
        use crate::projection::Checker;
        let database = Database::start();
        let url = database.url.as_str();
        crate::testing::fixture::install();
        let source = "example.left";
        let mut writer = PostgresStore::connect(url, source, &["item", "part"]).unwrap();
        writer.begin().unwrap();
        let commit = |writer: &mut PostgresStore, updates: Vec<(&str, Value, Value)>| {
            publish(writer, &updates)
        };
        let show = |name: &str| json!({"id":1,"kind":"programme","title":name,"first_date":"2025-01-01","parts":[2]});
        let season = |second: &str| {
            json!({"id":2,"kind":"part","number":1,"episodes":[
                {"id":3,"number":1,"date":"2025-01-01"},
                {"id":4,"number":2,"date":second}]})
        };
        commit(
            &mut writer,
            vec![
                ("item:1", show("Show"), json!({})),
                ("part:2", season("2025-01-08"), json!({"parent":"item:1"})),
            ],
        );
        index_native(url, source).unwrap();
        let pinned = writer.revision().unwrap();
        let record = trakkin_mappings_language::parse_record(
            "example.left://item/1 :: episode(season=1, episode=1..2) <=> \
             example.left://item/1 :: episode(season=1, episode=1..2)",
            Default::default(),
        )
        .unwrap();
        let inputs = || {
            with_observations(url, |reader| {
                let mut checker = Checker::new(reader);
                checker.prefetch([&record])?;
                assert!(checker.check(&record).is_empty());
                Ok(checker
                    .inputs(&record)
                    .unwrap()
                    .into_iter()
                    .map(|input| (input.key, input.revision))
                    .collect::<Vec<_>>())
            })
            .unwrap()
        };
        let before = inputs();
        assert_eq!(
            before
                .iter()
                .map(|(key, _)| key.as_str())
                .collect::<Vec<_>>(),
            ["item:1", "part:2"]
        );

        commit(
            &mut writer,
            vec![("part:2", season("2025-01-15"), json!({"parent":"item:1"}))],
        );
        let after = inputs();
        assert_ne!(after[1], before[1]);
        assert_eq!(after[0], before[0]);

        commit(
            &mut writer,
            vec![("item:1", show("Show"), json!({"annotated": true}))],
        );
        let annotated = inputs();
        assert_eq!(annotated[1], after[1]);
        assert_ne!(annotated[0], after[0]);

        commit(&mut writer, vec![("item:1", show("Renamed"), json!({}))]);
        index_native(url, source).unwrap();
        let pins = super::super::Pins::new(BTreeMap::from([(source.to_owned(), pinned)]));
        let findings = with_observations(url, |reader| {
            let mut checker = Checker::new(reader).pinned(&pins);
            checker.prefetch([&record])?;
            Ok(checker.check(&record))
        })
        .unwrap();
        assert!(!findings.is_empty());
        assert!(findings.iter().all(|finding| finding.unavailable()));

        let settled = writer.revision().unwrap();
        let pins = super::super::Pins::new(BTreeMap::from([(source.to_owned(), settled)]));
        let check = |pins: &super::super::Pins| {
            with_observations(url, |reader| {
                let mut checker = Checker::new(reader).pinned(pins);
                checker.prefetch([&record])?;
                Ok(checker.check(&record))
            })
            .unwrap()
        };
        assert!(check(&pins).is_empty());
        commit(
            &mut writer,
            vec![("part:2", season("2025-01-22"), json!({"parent":"item:1"}))],
        );
        let findings = check(&pins);
        assert!(!findings.is_empty());
        assert!(findings.iter().all(|finding| finding.unavailable()
            && finding.target.as_ref().map(|target| target.as_str()) == Some("episode")));
        writer.finish().unwrap();
    }
}
