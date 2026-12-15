pub mod catalog;
mod documents;
pub mod filters;
mod indexer;
mod inventory;
#[cfg(any(test, feature = "testing"))]
mod items;
pub mod native_search;
mod observations;
mod payloads;
mod postgres;
mod projected_record;
mod records;
mod retention;
mod session;
mod work;

pub use indexer::{NativeIndexer, index_native, rebuild_native, refresh_native};
#[cfg(any(test, feature = "testing"))]
pub(crate) use items::read_items;
pub use observations::{
    OBSERVATION_CONNECTIONS, ObservationReader, with_observation_batches, with_observations,
    with_read_only_observations,
};
pub use postgres::PostgresStore;
pub use retention::Pruned;
pub use work::{RootCompletion, Task, TaskCompletion, Verification};

use std::collections::BTreeMap;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Content;

const MAX_BATCH_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug)]
pub struct PendingAcquisition(String);

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct Entry {
    pub revision: i64,
    pub hash: String,
    pub deleted: bool,
    pub metadata: Value,
    pub seen_run: Option<String>,
    pub refresh_after: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct Update {
    pub content: Option<Content>,
    pub metadata: Value,
}

#[derive(Debug, Default)]
pub struct Batch {
    pub updates: BTreeMap<String, Update>,
}

pub struct Commit<'a, State = Value> {
    pub state: &'a State,
    pub batch: &'a Batch,
    pub seen: &'a [String],
    pub run_id: &'a str,
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Deserialize, Serialize)]
pub struct Input {
    pub source: String,
    pub key: String,
    pub revision: Option<i64>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Pins(BTreeMap<String, i64>);

#[derive(Debug, Deserialize, Serialize)]
pub struct Record {
    pub key: String,
    pub revision: i64,
    pub hash: String,
    pub deleted: bool,
    pub payload: Value,
    pub metadata: Value,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Cursor {
    pub revision: i64,
    pub key: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Changes {
    pub records: Vec<Record>,
    pub cursor: Cursor,
    pub through: i64,
    pub complete: bool,
}

impl std::fmt::Display for PendingAcquisition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Structural observation is incomplete while acquisition is pending for {}",
            self.0
        )
    }
}

impl std::error::Error for PendingAcquisition {}

impl Entry {
    pub fn matches(&self, content: &Content) -> bool {
        self.hash == content.hash() && self.deleted == content.deleted()
    }
}

impl Update {
    pub fn record(value: &Value, metadata: Value) -> Result<Self> {
        Ok(Self {
            content: Some(Content::new(value, false)?),
            metadata,
        })
    }

    pub fn deletion(value: &Value, metadata: Value) -> Result<Self> {
        Ok(Self {
            content: Some(Content::new(value, true)?),
            metadata,
        })
    }
}

impl Batch {
    pub fn content_changes(&self) -> usize {
        self.updates
            .values()
            .filter(|update| update.content.is_some())
            .count()
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(self.updates.len() <= 1000, "Commit exceeds 1000 records");
        let mut remaining = MAX_BATCH_BYTES;
        for (key, update) in &self.updates {
            ensure!(
                !key.is_empty() && !key.starts_with('@'),
                "Invalid record key"
            );
            ensure!(
                update.metadata.is_object(),
                "Record metadata must be an object"
            );
            remaining = remaining
                .checked_sub(key.len())
                .and_then(|left| left.checked_sub(update.metadata.to_string().len()))
                .and_then(|left| {
                    left.checked_sub(
                        update
                            .content
                            .as_ref()
                            .map_or(0, |value| value.payload().len()),
                    )
                })
                .ok_or_else(|| {
                    anyhow::anyhow!("Acquisition commit exceeds its aggregate byte limit")
                })?;
        }
        Ok(())
    }
}

impl Pins {
    pub fn new(revisions: BTreeMap<String, i64>) -> Self {
        Self(revisions)
    }

    pub fn revision(&self, source: &str) -> Option<i64> {
        self.0.get(source).copied()
    }

    pub fn admits(&self, source: &str, revision: i64) -> bool {
        self.revision(source).is_none_or(|pin| revision <= pin)
    }

    pub fn admits_all(&self, inputs: &[Input]) -> bool {
        inputs.iter().all(|input| {
            input
                .revision
                .is_none_or(|revision| self.admits(&input.source, revision))
        })
    }

    pub fn revisions(&self) -> &BTreeMap<String, i64> {
        &self.0
    }
}

pub async fn install(pool: &sqlx::PgPool) -> Result<()> {
    sqlx::migrate!().run(pool).await?;
    Ok(())
}
