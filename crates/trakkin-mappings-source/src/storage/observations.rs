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
    session::{Parameter, Session},
};

pub const OBSERVATION_CONNECTIONS: NonZeroUsize = NonZeroUsize::new(8).unwrap();

pub struct ObservationReader<'a> {
    connection: &'a mut sqlx::PgConnection,
    runtime: &'a tokio::runtime::Runtime,
    remaining: usize,
    remaining_bytes: i64,
}

pub fn with_observations<T>(
    url: &str,
    read: impl FnOnce(&mut ObservationReader<'_>) -> Result<T>,
) -> Result<T> {
    read_snapshot(&mut Session::read_only(url)?, read)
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
                    let result = connect(&mut client, url)
                        .and_then(|client| read_snapshot(client, |reader| read(reader, batch)));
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
    read: impl FnOnce(&mut ObservationReader<'_>) -> Result<T>,
) -> Result<T> {
    let mut transaction = client.snapshot(true)?;
    let (connection, runtime) = transaction.parts();
    let mut reader = ObservationReader::new(connection, runtime);
    let result = read(&mut reader)?;
    transaction.commit()?;
    Ok(result)
}

impl ObservationReader<'_> {
    fn new<'a>(
        connection: &'a mut sqlx::PgConnection,
        runtime: &'a tokio::runtime::Runtime,
    ) -> ObservationReader<'a> {
        ObservationReader {
            connection,
            runtime,
            remaining: 4096,
            remaining_bytes: 128 * 1024 * 1024,
        }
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

    pub fn revision(&mut self, source: &str) -> Result<i64> {
        self.query(
            "SELECT revision FROM ingestion.sources WHERE source = $1",
            &[&source],
        )?
        .first()
        .map(|row| Ok(row.try_get(0)?))
        .unwrap_or(Ok(0))
    }

    pub fn get(&mut self, source: &str, key: &str) -> Result<Option<Record>> {
        Ok(self.get_many(source, &[key])?.pop())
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
                SELECT r.key, r.revision, r.hash, r.deleted, r.payload, r.metadata,
                    (sum(octet_length(r.payload::text)::bigint + octet_length(r.metadata::text)) OVER ())::bigint AS bytes
                FROM ingestion.records r
                WHERE r.source = $1 AND r.key = ANY($2)
             ) SELECT key, revision, hash, deleted,
                CASE WHEN bytes <= $3 THEN payload END AS payload,
                CASE WHEN bytes <= $3 THEN metadata END AS metadata, bytes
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
        rows.iter().map(Record::read).collect()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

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
        with_observations(url, |reader| {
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
        with_observations(url, |reader| {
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
    fn pins_reject_later_changes_to_a_record() {
        use crate::projection::Checker;
        let database = Database::start();
        let url = database.url.as_str();
        crate::testing::fixture::install();
        let source = "example.left";
        let mut writer = PostgresStore::connect(url, source, &["item", "part"]).unwrap();
        writer.begin().unwrap();
        let show = |title: &str| json!({"id":1,"kind":"show","title":title,"episodes":2});
        publish(&mut writer, &[("item:1", show("Show"), json!({}))]);
        index_native(url, source).unwrap();
        let record = trakkin_mappings_language::parse_record(
            "example.left://item/1 :: episode(episode=1..2) <=> \
             example.left://item/1 :: episode(episode=1..2)",
            Default::default(),
        )
        .unwrap();
        let pins = super::super::Pins::new(BTreeMap::from([(
            source.to_owned(),
            writer.revision().unwrap(),
        )]));
        let check = || {
            with_observations(url, |reader| {
                let mut checker = Checker::new(reader).pinned(&pins);
                checker.prefetch([&record])?;
                Ok(checker.check(&record))
            })
            .unwrap()
        };
        assert!(check().is_empty());
        publish(&mut writer, &[("item:1", show("Renamed"), json!({}))]);
        index_native(url, source).unwrap();
        let findings = check();
        assert!(!findings.is_empty());
        assert!(findings.iter().all(|finding| finding.unavailable()
            && finding.target.as_ref().map(|target| target.as_str()) == Some("episode")));
        writer.finish().unwrap();
    }
}
