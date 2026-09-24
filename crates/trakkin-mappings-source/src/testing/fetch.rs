use std::collections::BTreeMap;

use anyhow::{Result, ensure};
use serde_json::Value;

use crate::Source;

pub fn fetch(provider: &mut impl Source, key: &str) -> Result<Option<Value>> {
    Ok(fetch_many(provider, &[key.to_owned()])?
        .remove(key)
        .unwrap())
}

pub fn fetch_many(
    provider: &mut impl Source,
    keys: &[String],
) -> Result<BTreeMap<String, Option<Value>>> {
    let records = provider.fetch(keys)?;
    ensure!(records.len() == keys.len(), "Incomplete provider response");
    Ok(keys.iter().cloned().zip(records).collect())
}
