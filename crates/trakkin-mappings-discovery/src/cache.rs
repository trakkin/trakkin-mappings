use std::collections::HashMap;

use anyhow::Result;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use sqlx::{PgPool, types::Json};
use tokio::runtime::Handle;
use trakkin_mappings_language::Digest;
use trakkin_mappings_source::storage::{Input, Pins};

const RETENTION: &str = "30 days";
const FLUSH: usize = 2048;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    Verification,
    Alignment,
}

#[derive(Serialize)]
pub(crate) struct Entry {
    #[serde(skip)]
    pub kind: Kind,
    pub key: String,
    pub inputs: Vec<Input>,
    pub value: Value,
}

pub(crate) struct Cache {
    pool: PgPool,
    handle: Handle,
    engine: Digest,
    pins: Pins,
}

impl Kind {
    const ALL: [Self; 2] = [Self::Verification, Self::Alignment];

    fn name(self) -> &'static str {
        match self {
            Self::Verification => "verification",
            Self::Alignment => "alignment",
        }
    }
}

impl Cache {
    pub async fn open(pool: &PgPool, pins: Pins, engine: Digest) -> Result<Self> {
        let kinds = Kind::ALL.map(Kind::name);
        sqlx::query(
            "DELETE FROM discovery.cache
             WHERE engine <> $1 OR kind <> all($2) OR used_at < now() - $3::interval",
        )
        .bind(engine.to_string())
        .bind(&kinds[..])
        .bind(RETENTION)
        .execute(pool)
        .await?;
        Ok(Self {
            pool: pool.clone(),
            handle: Handle::current(),
            engine,
            pins,
        })
    }

    pub fn lookup<T: DeserializeOwned>(
        &self,
        kind: Kind,
        keys: impl IntoIterator<Item = String>,
    ) -> Result<HashMap<String, T>> {
        let keys = keys.into_iter().collect::<Vec<_>>();
        if keys.is_empty() {
            return Ok(HashMap::new());
        }
        let rows: Vec<(String, Json<Value>)> = self.handle.block_on(
            sqlx::query_as(
                "WITH hit AS (
                     SELECT entry.key, entry.value, entry.used_at
                     FROM discovery.cache AS entry
                     WHERE
                         entry.kind = $1
                         AND entry.engine = $2
                         AND entry.key = any($3)
                         AND NOT EXISTS (
                             SELECT 1
                             FROM
                                 jsonb_to_recordset(entry.inputs)
                                     AS input (source text, key text, revision bigint)
                             LEFT JOIN ingestion.records AS record
                                 ON input.source = record.source AND input.key = record.key
                             LEFT JOIN unnest($4::text[], $5::bigint[]) AS pin (source, revision)
                                 ON input.source = pin.source
                             WHERE
                                 input.revision IS DISTINCT FROM record.revision
                                 OR input.revision > pin.revision
                         )
                 ),

                 touched AS (
                     UPDATE discovery.cache AS entry SET used_at = now()
                     FROM hit
                     WHERE
                         entry.kind = $1
                         AND entry.key = hit.key
                         AND hit.used_at < now() - interval '1 day'
                 )

                 SELECT hit.key, hit.value FROM hit",
            )
            .bind(kind.name())
            .bind(self.engine.to_string())
            .bind(&keys)
            .bind(self.pins.revisions().keys().collect::<Vec<_>>())
            .bind(self.pins.revisions().values().collect::<Vec<_>>())
            .fetch_all(&self.pool),
        )?;
        rows.into_iter()
            .map(|(key, value)| Ok((key, serde_json::from_value(value.0)?)))
            .collect()
    }

    pub fn store(&self, pending: &mut Vec<Entry>, force: bool) -> Result<()> {
        if pending.is_empty() || (!force && pending.len() < FLUSH) {
            return Ok(());
        }
        let entries = std::mem::take(pending);
        for kind in Kind::ALL {
            let rows = latest(&entries, kind);
            if rows.is_empty() {
                continue;
            }
            self.handle.block_on(
                sqlx::query(
                    "INSERT INTO discovery.cache (kind, key, engine, inputs, value)
                     SELECT $1 AS kind, entry.key, $2 AS engine, entry.inputs, entry.value
                     FROM
                         jsonb_to_recordset($3)
                             AS entry (key text, inputs jsonb, value jsonb)
                     ON CONFLICT (kind, key) DO UPDATE SET
                         engine = excluded.engine,
                         inputs = excluded.inputs,
                         value = excluded.value,
                         used_at = now()",
                )
                .bind(kind.name())
                .bind(self.engine.to_string())
                .bind(Json(&rows))
                .execute(&self.pool),
            )?;
        }
        Ok(())
    }
}

fn latest(entries: &[Entry], kind: Kind) -> Vec<&Entry> {
    let mut rows = std::collections::BTreeMap::new();
    for entry in entries.iter().filter(|entry| entry.kind == kind) {
        rows.insert(entry.key.as_str(), entry);
    }
    rows.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_evidence_is_reused_only_with_compatible_semantics() {
        use trakkin_mappings_source::testing::{Database, fixture};

        use crate::semantics::Engine;

        fixture::install();
        let database = Database::start();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let pool = runtime.block_on(async {
            let pool = PgPool::connect(database.url.as_str()).await.unwrap();
            trakkin_mappings_source::storage::install(&pool)
                .await
                .unwrap();
            crate::install(&pool).await.unwrap();
            pool
        });
        let open = |source: &str| {
            let pins = Pins::new([(source.to_owned(), 1)].into());
            let engine = Engine::for_pins(&pins);
            runtime
                .block_on(Cache::open(&pool, pins, engine.fingerprint))
                .unwrap()
        };
        let lookup = |cache: &Cache| {
            cache
                .lookup::<bool>(Kind::Verification, ["candidate".into()])
                .unwrap()
        };
        let mut pending = vec![Entry {
            kind: Kind::Verification,
            key: "candidate".into(),
            value: true.into(),
            inputs: Vec::new(),
        }];
        open("example.left").store(&mut pending, true).unwrap();
        assert!(lookup(&open("example.left"))["candidate"]);
        assert!(lookup(&open("example.right")).is_empty());
    }

    #[test]
    fn a_flush_writes_each_key_once_with_its_latest_value() {
        let entry = |kind, key: &str, value| Entry {
            kind,
            key: key.into(),
            inputs: Vec::new(),
            value: serde_json::json!(value),
        };
        let entries = [
            entry(Kind::Verification, "a", 1),
            entry(Kind::Alignment, "a", 2),
            entry(Kind::Verification, "b", 3),
            entry(Kind::Verification, "a", 4),
        ];
        assert_eq!(
            latest(&entries, Kind::Verification)
                .iter()
                .map(|entry| (entry.key.as_str(), entry.value.clone()))
                .collect::<Vec<_>>(),
            [("a", serde_json::json!(4)), ("b", serde_json::json!(3))]
        );
    }
}
