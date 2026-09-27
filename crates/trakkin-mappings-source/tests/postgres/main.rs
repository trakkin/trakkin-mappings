mod acquisition;
mod catalog;
mod reconciliation;
mod sync;
mod transactions;

use std::collections::BTreeMap;

use anyhow::{Result, bail};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use trakkin_mappings_source::{
    Discovered, Mode, Page, Report, Resume, Source, SyncOptions,
    storage::{Batch, Commit, PostgresStore, Update},
    testing::Database,
};

struct Fixture {
    source: String,
    batch_size: usize,
    pages: Vec<Vec<String>>,
    records: BTreeMap<String, Value>,
    metadata: BTreeMap<String, Value>,
    fail_key: Option<String>,
    fail_page: Option<usize>,
    fetched: Vec<String>,
    incomplete: bool,
    required_domains: Vec<String>,
    modes: Vec<Mode>,
    watermarks: Vec<Option<i64>>,
    provider_checkpoint: Value,
    restored: Value,
}

impl Fixture {
    fn new(source: &str, keys: &[&str]) -> Self {
        Self {
            source: source.to_owned(),
            batch_size: 1000,
            pages: vec![keys.iter().map(|key| (*key).into()).collect()],
            records: keys
                .iter()
                .map(|key| ((*key).into(), json!({"id":key})))
                .collect(),
            metadata: BTreeMap::new(),
            fail_key: None,
            fail_page: None,
            fetched: vec![],
            incomplete: false,
            required_domains: vec![],
            modes: vec![],
            watermarks: vec![],
            provider_checkpoint: Value::Null,
            restored: Value::Null,
        }
    }

    fn sync(
        &mut self,
        store: &mut PostgresStore,
        options: SyncOptions,
        now: i64,
    ) -> Result<Report> {
        trakkin_mappings_source::sync(self, store, options, now, |_, _| {}).map(|run| run.report)
    }
}

impl Source for Fixture {
    fn record_domain<'a>(&self, key: &'a str) -> Option<&'a str> {
        key.split_once(':').map(|(domain, _)| domain)
    }

    fn fetch_batch_size(&self) -> usize {
        self.batch_size
    }

    fn source(&self) -> &str {
        &self.source
    }

    fn resume(&self, _: Mode) -> Resume {
        Resume::Cursor
    }

    fn restore(&mut self, checkpoint: &Value) -> Result<()> {
        self.restored = checkpoint.clone();
        Ok(())
    }

    fn checkpoint(&self) -> Value {
        self.provider_checkpoint.clone()
    }

    fn discover(
        &mut self,
        mode: Mode,
        watermark: Option<i64>,
        cursor: &Value,
        _: i64,
    ) -> Result<Page> {
        self.modes.push(mode);
        self.watermarks.push(watermark);
        let page = cursor.as_u64().unwrap_or(0) as usize;
        if self.fail_page == Some(page) {
            bail!("Interrupted enumeration");
        }
        Ok(Page {
            changes: self.pages[page]
                .iter()
                .map(|key| Discovered::fetch(key.clone()))
                .collect(),
            next: (page + 1 < self.pages.len()).then(|| json!(page + 1)),
        })
    }

    fn record_metadata(&self, key: &str, _: &Value) -> Option<Value> {
        self.metadata.get(key).cloned()
    }

    fn fetch(&mut self, keys: &[String]) -> Result<Vec<Option<Value>>> {
        let mut records = keys
            .iter()
            .map(|key| {
                if self.fail_key.as_ref() == Some(key) {
                    bail!("Interrupted fetch");
                }
                self.fetched.push(key.clone());
                Ok(self.records.get(key).cloned())
            })
            .collect::<Result<Vec<_>>>()?;
        if self.incomplete {
            records.pop();
        }
        Ok(records)
    }

    fn required_catalogue_domains(&self) -> Vec<&str> {
        self.required_domains.iter().map(String::as_str).collect()
    }
}

fn database(name: &str) -> (Database, String, PostgresStore) {
    trakkin_mappings_source::registry::install(&[]);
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
    store.commit(Commit {
        state: &json!({"version":1,"watermark":100}),
        batch: &Batch { updates },
        seen: &[],
        run_id: "fixture",
    })
}

fn inspection_connection(database: &Database) -> (tokio::runtime::Runtime, PgConnection) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let connection = runtime
        .block_on(PgConnection::connect(database.url.as_str()))
        .unwrap();
    (runtime, connection)
}
