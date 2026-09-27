use serde_json::{Value, json};

use crate::storage::{Batch, Commit, PostgresStore, Record, Update, index_native};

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

pub fn publish_source(url: &str, source: &str, domains: &[&str], records: &[(&str, Value, Value)]) {
    let mut store = PostgresStore::connect(url, source, domains).unwrap();
    store.begin().unwrap();
    publish(&mut store, records);
    store.finish().unwrap();
    index_native(url, source).unwrap();
}
