mod postgres;
mod records;
mod session;

pub use postgres::PostgresStore;

use std::collections::BTreeMap;

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Content;

const MAX_BATCH_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Update {
    pub content: Option<Content>,
    pub metadata: Value,
}

#[derive(Debug, Default)]
pub struct Batch {
    pub updates: BTreeMap<String, Update>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Record {
    pub key: String,
    pub revision: i64,
    pub hash: String,
    pub deleted: bool,
    pub payload: Value,
    pub metadata: Value,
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
