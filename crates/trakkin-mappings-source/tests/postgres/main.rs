mod acquisition;
mod catalog;
mod changes;
mod queue;
mod reconciliation;
mod recovery;
mod sync;
mod transactions;
mod work;

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
    sync::Mutex,
};

use anyhow::{Result, bail};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use trakkin_mappings_source::{
    Acquired, Discovered, FetchRequest, Membership, Mode, ObservedRecord, Page, RefreshPolicy,
    Report, Resume, Snapshot, Source, SyncOptions, TaskDescriptor,
    storage::{Batch, Commit, PostgresStore, Update},
    testing::Database,
};

const TEST_REFRESH: RefreshPolicy = RefreshPolicy::Rolling {
    interval_seconds: NonZeroU32::new(3 * 86_400).unwrap(),
};

struct Fixture {
    source: String,
    batch_size: usize,
    queued: bool,
    max_incremental_age: Option<i64>,
    verification_domains: Vec<String>,
    refresh_policies: BTreeMap<String, RefreshPolicy>,
    pages: Vec<Vec<String>>,
    records: BTreeMap<String, Value>,
    metadata: BTreeMap<String, Value>,
    fail_key: Option<String>,
    fail_page: Option<usize>,
    fetched: Mutex<Vec<String>>,
    requests: Mutex<Vec<FetchRequest>>,
    incomplete: bool,
    membership: Option<(String, BTreeSet<String>)>,
    membership_pages: Vec<Option<(String, BTreeSet<String>)>>,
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
            queued: false,
            max_incremental_age: None,
            verification_domains: Vec::new(),
            refresh_policies: BTreeMap::new(),
            pages: vec![keys.iter().map(|key| (*key).into()).collect()],
            records: keys
                .iter()
                .map(|key| ((*key).into(), json!({"id":key})))
                .collect(),
            metadata: BTreeMap::new(),
            fail_key: None,
            fail_page: None,
            fetched: Mutex::new(vec![]),
            requests: Mutex::new(vec![]),
            incomplete: false,
            membership: None,
            membership_pages: vec![],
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
    fn max_incremental_age(&self) -> Option<i64> {
        self.max_incremental_age
    }

    fn record_domain<'a>(&self, key: &'a str) -> Option<&'a str> {
        key.split_once(':').map(|(domain, _)| domain)
    }

    fn verification_domains(&self) -> Vec<&str> {
        self.verification_domains
            .iter()
            .map(String::as_str)
            .collect()
    }

    fn refresh_policy(&self, domain: &str) -> RefreshPolicy {
        self.refresh_policies
            .get(domain)
            .copied()
            .unwrap_or_default()
    }

    fn fetch_batch_size(&self) -> usize {
        self.batch_size
    }

    fn source(&self) -> &str {
        &self.source
    }

    fn acquisition(&self) -> Option<trakkin_mappings_source::Acquisition<'_>> {
        self.queued.then(|| {
            trakkin_mappings_source::Acquisition::new(
                1,
                |request| {
                    let key = &request.task.key;
                    self.requests.lock().unwrap().push(FetchRequest {
                        key: key.clone(),
                        descriptor: Value::Object(request.task.descriptor.metadata.clone()),
                    });
                    if self.fail_key.as_ref() == Some(key) {
                        bail!("Interrupted fetch");
                    }
                    self.fetched.lock().unwrap().push(key.clone());
                    Ok(Acquired {
                        records: vec![Snapshot {
                            key: key.clone(),
                            value: self.records.get(key).cloned(),
                            descriptor: request.task.descriptor.clone(),
                        }],
                        ..Acquired::default()
                    })
                },
                |_| true,
            )
        })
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
        let memberships = self
            .membership_pages
            .get(page)
            .and_then(Option::as_ref)
            .or(self.membership.as_ref())
            .map(|(parent, members)| Membership {
                parent: parent.clone(),
                members: members.clone(),
            })
            .into_iter()
            .collect();
        Ok(Page {
            changes: self.pages[page]
                .iter()
                .map(|key| {
                    let metadata = self
                        .metadata
                        .get(key)
                        .and_then(Value::as_object)
                        .cloned()
                        .unwrap_or_default();
                    Discovered::acquire(
                        key.clone(),
                        TaskDescriptor {
                            metadata,
                            ..TaskDescriptor::default()
                        },
                    )
                })
                .collect(),
            next: (page + 1 < self.pages.len()).then(|| json!(page + 1)),
            memberships,
            ..Page::default()
        })
    }

    fn fetch(&mut self, requests: &[FetchRequest]) -> Result<Vec<Option<ObservedRecord>>> {
        self.requests.get_mut().unwrap().extend_from_slice(requests);
        let mut records = requests
            .iter()
            .map(|request| {
                if self.fail_key.as_deref() == Some(request.key.as_str()) {
                    bail!("Interrupted fetch");
                }
                self.fetched.get_mut().unwrap().push(request.key.clone());
                Ok(self.records.get(&request.key).cloned().map(Into::into))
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
