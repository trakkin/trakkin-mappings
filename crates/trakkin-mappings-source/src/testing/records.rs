use serde_json::{Value, json};

use crate::storage::{Batch, Commit, PostgresStore, Record, Update};

pub fn record(key: &str, payload: Value) -> Record {
    Record {
        key: key.into(),
        revision: 1,
        hash: "fixture".into(),
        deleted: false,
        payload,
        metadata: json!({}),
    }
}

pub fn publish(store: &mut PostgresStore, records: &[(&str, Value, Value)]) {
    let updates = records
        .iter()
        .map(|(key, payload, metadata)| {
            let metadata = if metadata.is_null() {
                json!({})
            } else {
                metadata.clone()
            };
            (
                (*key).to_owned(),
                Update::record(payload, metadata).unwrap(),
            )
        })
        .collect();
    store
        .commit(Commit {
            state: &json!({}),
            batch: &Batch { updates },
            seen: &[],
            run_id: "fixture",
        })
        .unwrap();
}
