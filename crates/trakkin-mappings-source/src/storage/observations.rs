use std::{
    collections::BTreeMap,
    num::NonZeroUsize,
    sync::{Mutex, mpsc},
    thread,
};

use anyhow::{Context, Result, ensure};
use sqlx::Row as _;

use super::{
    Record,
    session::{Session, Transaction},
};

pub const OBSERVATION_CONNECTIONS: NonZeroUsize = NonZeroUsize::new(8).unwrap();

pub struct ObservationReader<'a> {
    transaction: Transaction<'a>,
    remaining: usize,
    remaining_bytes: i64,
    inputs: Option<Vec<super::Input>>,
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
        let workers = batches
            .size_hint()
            .1
            .map_or(connections.get(), |max| max.min(connections.get()));
        for _ in 0..workers {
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
            let limit = workers * 2;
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
    let mut reader = ObservationReader {
        transaction: client.snapshot()?,
        remaining: 4096,
        remaining_bytes: 128 * 1024 * 1024,
        inputs: None,
    };
    let result = read(&mut reader)?;
    reader.transaction.commit()?;
    Ok(result)
}

impl ObservationReader<'_> {
    pub fn recording<T>(&mut self, read: impl FnOnce(&mut Self) -> T) -> (T, Vec<super::Input>) {
        let outer = self.inputs.replace(Vec::new());
        let value = read(self);
        let inputs = std::mem::replace(&mut self.inputs, outer).unwrap_or_default();
        if let Some(outer) = &mut self.inputs {
            outer.extend(inputs.iter().cloned());
        }
        (value, inputs)
    }

    pub fn revisions(&mut self, source: &str) -> Result<(i64, i64)> {
        self.transaction
            .query_opt(
                "SELECT revision, history_floor FROM ingestion.sources WHERE source = $1",
                &[&source],
            )?
            .map(|row| Ok((row.try_get(0)?, row.try_get(1)?)))
            .unwrap_or(Ok((0, 0)))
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
        let rows = self.transaction.query(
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
            .map(|row| self.transaction.record(row))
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
mod tests;
