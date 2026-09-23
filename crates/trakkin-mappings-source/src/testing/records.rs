use serde_json::{Value, json};

use crate::storage::{Batch, Commit, PostgresStore, Update};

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
