mod transactions;

use std::collections::BTreeMap;

use anyhow::Result;
use serde_json::json;
use trakkin_mappings_source::{
    storage::{Batch, PostgresStore, Update},
    testing::Database,
};

fn database(name: &str) -> (Database, String, PostgresStore) {
    let database = Database::start();
    let source = format!("test.{name}");
    let store =
        PostgresStore::connect(database.url.as_str(), &source, &["media", "episode"]).unwrap();
    (database, source, store)
}

fn reopen(database: &Database, source: &str, domains: &[&str]) -> PostgresStore {
    PostgresStore::connect(database.url.as_str(), source, domains).unwrap()
}

fn commit(store: &mut PostgresStore, updates: BTreeMap<String, Update>) -> Result<()> {
    store.commit(&json!({"version":1,"watermark":100}), &Batch { updates })
}
