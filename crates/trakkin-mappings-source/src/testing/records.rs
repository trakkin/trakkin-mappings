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

pub fn publish(store: &mut PostgresStore, records: &[(&str, Value)]) {
    let updates = records
        .iter()
        .map(|(key, payload)| {
            (
                (*key).to_owned(),
                Update::record(payload, json!({})).unwrap(),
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
