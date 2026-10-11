use std::collections::BTreeMap;

use anyhow::{Result, ensure};
use serde_json::Value;

use crate::{AcquisitionRequest, FetchRequest, Source, TaskRequest};

pub trait FetchPayloads: Source {
    fn fetch_payloads(&mut self, requests: &[FetchRequest]) -> Result<Vec<Option<Value>>> {
        Ok(self
            .fetch(requests)?
            .into_iter()
            .map(|record| record.map(|record| record.payload))
            .collect())
    }
}

impl<T: Source> FetchPayloads for T {}

pub fn fetch(provider: &mut impl Source, key: &str) -> Result<Option<Value>> {
    if provider.acquisition().is_some() {
        let mut tasks = vec![TaskRequest {
            key: key.into(),
            descriptor: Default::default(),
        }];
        let mut pieces = Vec::new();
        while let Some(task) = tasks.pop() {
            for acquired in provider.acquire(&[AcquisitionRequest::new(key, task)])? {
                let acquired = acquired?;
                tasks.extend(acquired.tasks.clone());
                pieces.push(acquired);
            }
        }
        return Ok(provider
            .assemble(key, &pieces, &mut Default::default())?
            .into_iter()
            .find(|record| record.key == key)
            .and_then(|record| record.value));
    }
    Ok(fetch_many(provider, &[key.to_owned()])?
        .remove(key)
        .unwrap())
}

pub fn fetch_many(
    provider: &mut impl Source,
    keys: &[String],
) -> Result<BTreeMap<String, Option<Value>>> {
    let requests: Vec<_> = keys
        .iter()
        .map(|key| FetchRequest {
            key: key.clone(),
            descriptor: serde_json::json!({}),
        })
        .collect();
    let records = provider.fetch_payloads(&requests)?;
    ensure!(records.len() == keys.len(), "Incomplete provider response");
    Ok(keys.iter().cloned().zip(records).collect())
}
