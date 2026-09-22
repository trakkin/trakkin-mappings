use anyhow::Result;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, Serialize)]
pub struct Content {
    payload: String,
    hash: String,
    deleted: bool,
}

impl Content {
    pub fn new(value: &Value, deleted: bool) -> Result<Self> {
        let payload = canonical_json(value)?;
        Ok(Self {
            hash: payload_hash(&payload),
            payload,
            deleted,
        })
    }

    pub fn payload(&self) -> &str {
        &self.payload
    }

    pub fn hash(&self) -> &str {
        &self.hash
    }

    pub fn deleted(&self) -> bool {
        self.deleted
    }
}

pub fn canonical_json(record: &Value) -> Result<String> {
    let mut record = record.clone();
    record.sort_all_objects();
    Ok(serde_json::to_string(&record)?)
}

pub fn content_hash(record: &Value) -> Result<String> {
    Ok(payload_hash(&canonical_json(record)?))
}

pub(crate) fn payload_hash(payload: &str) -> String {
    hex::encode(Sha256::digest(payload.as_bytes()))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn hashes_ignore_object_order_but_preserve_array_order() {
        assert_eq!(
            content_hash(&json!({"b":{"y":2,"x":1},"a":0})).unwrap(),
            content_hash(&json!({"a":0,"b":{"x":1,"y":2}})).unwrap()
        );
        assert_ne!(
            content_hash(&json!([1, 2])).unwrap(),
            content_hash(&json!([2, 1])).unwrap()
        );
    }
}
