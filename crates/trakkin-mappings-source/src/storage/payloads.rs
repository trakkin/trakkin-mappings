use std::collections::{HashMap, hash_map::Entry};

use anyhow::{Context, Result, ensure};
use sqlx::{PgConnection, Row, postgres::PgRow};
use tokio::runtime::Runtime;
use zstd::bulk::{Compressor, Decompressor};

use super::{Record, session::Transaction};

const SAMPLE_BYTES: usize = 512 * 1024;
const DICTIONARY_BYTES: usize = 32 * 1024;

#[derive(Default)]
pub(super) struct Encoders(HashMap<String, Encoder>);

struct Encoder {
    compressor: Compressor<'static>,
    dictionary: Option<i32>,
    samples: Vec<u8>,
    lengths: Vec<usize>,
}

#[derive(Default)]
pub(super) struct Decoders(HashMap<Option<i32>, Decompressor<'static>>);

impl Encoders {
    pub fn encode(
        &mut self,
        tx: &mut Transaction<'_>,
        source: &str,
        domain: &str,
        payload: &str,
    ) -> Result<(Vec<u8>, Option<i32>)> {
        let encoder = match self.0.get_mut(domain) {
            Some(encoder) => encoder,
            None => {
                let saved = tx.query_opt(
                    "SELECT id, dictionary FROM ingestion.payload_dictionaries WHERE source=$1 AND domain=$2",
                    &[&source, &domain],
                )?;
                let mut compressor = Compressor::new(1)?;
                let dictionary = if let Some(row) = saved {
                    compressor.set_dictionary(1, row.try_get(1)?)?;
                    Some(row.try_get(0)?)
                } else {
                    None
                };
                self.0.entry(domain.into()).or_insert(Encoder {
                    compressor,
                    dictionary,
                    samples: Vec::new(),
                    lengths: Vec::new(),
                })
            }
        };
        let bytes = payload.as_bytes();
        if encoder.dictionary.is_none() {
            let sample = &bytes[..bytes.len().min(4096)];
            encoder.samples.extend_from_slice(sample);
            encoder.lengths.push(sample.len());
            if encoder.samples.len() >= SAMPLE_BYTES || encoder.lengths.len() >= 4096 {
                let dictionary = zstd::dict::from_continuous(
                    &encoder.samples,
                    &encoder.lengths,
                    DICTIONARY_BYTES.min(encoder.samples.len() / 8),
                )
                .unwrap_or_else(|_| {
                    encoder.samples[..DICTIONARY_BYTES.min(encoder.samples.len())].to_vec()
                });
                encoder.compressor.set_dictionary(1, &dictionary)?;
                encoder.dictionary = Some(
                    tx.query_one(
                        "INSERT INTO ingestion.payload_dictionaries (source, domain, dictionary)
                         VALUES ($1, $2, $3) RETURNING id",
                        &[&source, &domain, &dictionary],
                    )?
                    .try_get(0)?,
                );
                encoder.samples = Vec::new();
                encoder.lengths = Vec::new();
            }
        }
        let compressed = encoder.compressor.compress(bytes)?;
        Ok(if compressed.len() < bytes.len() {
            (compressed, encoder.dictionary)
        } else {
            (bytes.to_vec(), None)
        })
    }
}

impl Decoders {
    pub fn record(
        &mut self,
        row: PgRow,
        connection: &mut PgConnection,
        runtime: &Runtime,
    ) -> Result<Record> {
        let bytes: &[u8] = row.try_get("payload")?;
        let size = usize::try_from(row.try_get::<i32, _>("raw_size")?)?;
        let decoded;
        let raw = if bytes.len() == size {
            bytes
        } else {
            let id: Option<i32> = row.try_get("dictionary_id")?;
            let decoder = match self.0.entry(id) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    let mut decoder = Decompressor::new()?;
                    if let Some(id) = id {
                        let dictionary: Vec<u8> = runtime.block_on(
                            sqlx::query_scalar(
                                "SELECT dictionary FROM ingestion.payload_dictionaries WHERE id = $1",
                            )
                            .bind(id)
                            .fetch_one(connection),
                        )?;
                        decoder.set_dictionary(&dictionary)?;
                    }
                    entry.insert(decoder)
                }
            };
            decoded = decoder
                .decompress(bytes, size)
                .context("Decompress source payload")?;
            ensure!(decoded.len() == size, "Source payload size mismatch");
            &decoded
        };
        Ok(Record {
            key: row.try_get("key")?,
            revision: row.try_get("revision")?,
            hash: hex::encode(row.try_get::<&[u8], _>("hash")?),
            deleted: row.try_get("deleted")?,
            payload: serde_json::from_slice(raw)?,
            metadata: row.try_get("metadata")?,
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use sqlx::Row;

    use crate::{
        storage::{Cursor, PostgresStore, with_observations},
        testing::{Database, publish},
    };

    #[test]
    fn payload_dictionaries_survive_reopen_and_changes_in_shape() {
        let database = Database::start();
        let url = database.url.as_str();
        let source = "test.flexible";
        let domains = ["entry", "fragment"];
        let mut writer = PostgresStore::connect(url, source, &domains).unwrap();
        writer.begin().unwrap();
        let keys = (0..320)
            .map(|i| format!("{}:{i}", domains[i % 2]))
            .collect::<Vec<_>>();
        let metadata = json!({
            "source":source, "run_id":"initial", "mode":"bootstrap", "materialized_at":1024,
            "content_changed_at":null, "outside":{"variants":[null,3.5,true]}, "parent":"entry:root"
        });
        let inputs = keys
            .iter()
            .enumerate()
            .map(|(i, key)| {
                let text = "abcdef日本語".repeat(320);
                let payload = if i % 2 == 0 {
                    json!({"nested":[i, {"text":text,"largest":u64::MAX}], "other":null})
                } else {
                    json!([i, false, null, text, {"unknown":"a\u{0}b"}])
                };
                let mut fields = metadata.clone();
                if i == 319 {
                    fields["materialized_at"] = json!(1025);
                }
                (key.as_str(), payload, fields)
            })
            .collect::<Vec<_>>();
        publish(&mut writer, &inputs);
        let counts = writer
            .client
            .query_one(
                "SELECT (SELECT count(*) FROM ingestion.payload_dictionaries),
                    (SELECT count(*) FROM ingestion.record_contexts),
                    (SELECT count(*) FROM ingestion.record_history),
                    count(DISTINCT dictionary_id), sum(raw_size), sum(octet_length(payload))
             FROM ingestion.payloads",
                &[],
            )
            .unwrap();
        assert_eq!(counts.get::<i64, _>(0), 2);
        assert_eq!(counts.get::<i64, _>(1), 2);
        assert_eq!(counts.get::<i64, _>(2), 0);
        assert_eq!(counts.get::<i64, _>(3), 2);
        assert!(counts.get::<i64, _>(5) < counts.get::<i64, _>(4) / 2);
        drop(writer);

        let mut writer = PostgresStore::connect(url, source, &domains).unwrap();
        for (key, payload, fields) in &inputs[318..] {
            let record = writer.get(key).unwrap().unwrap();
            assert_eq!(&record.payload, payload);
            assert_eq!(&record.metadata, fields);
            assert_eq!(record.hash, crate::content_hash(payload).unwrap());
        }
        writer.begin().unwrap();
        publish(
            &mut writer,
            &[
                ("entry:318", json!(true), json!({"parent":"entry:new"})),
                (
                    "fragment:319",
                    json!({"entirely":"different".repeat(512)}),
                    json!({}),
                ),
                (
                    "entry:extra",
                    json!(null),
                    json!({"mode":{"provider":"specific"}}),
                ),
            ],
        );
        let history = writer.changes(&Cursor::default(), Some(1), 1000).unwrap();
        assert_eq!(history.records.len(), inputs.len());
        let old = history
            .records
            .iter()
            .find(|r| r.key == "entry:318")
            .unwrap();
        assert_eq!(old.metadata, metadata);
        assert_eq!(old.payload, inputs[318].1);
        assert_eq!(writer.validate().unwrap(), 321);
        with_observations(url, |reader| {
            assert_eq!(
                reader.get(source, "entry:318")?.unwrap().payload,
                json!(true)
            );
            assert_eq!(
                reader.get(source, "fragment:317")?.unwrap().payload,
                inputs[317].1
            );
            assert_eq!(
                reader.get(source, "entry:extra")?.unwrap().metadata,
                json!({"mode":{"provider":"specific"}})
            );
            Ok(())
        })
        .unwrap();
        writer.finish().unwrap();
        assert_eq!(writer.prune_history(2).unwrap().versions_removed, 2);
        let contexts = writer
            .client
            .query("SELECT fields FROM ingestion.record_contexts", &[])
            .unwrap();
        assert_eq!(contexts.len(), 1);
        assert_eq!(
            contexts[0].get::<serde_json::Value, _>(0)["materialized_at"],
            1024
        );
        assert_eq!(writer.validate().unwrap(), 321);
    }
}
