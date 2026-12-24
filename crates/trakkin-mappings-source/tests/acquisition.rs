use std::{
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Result, bail};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use trakkin_mappings_source::{
    Acquired, Acquisition, Discovered, FetchRequest, Mode, ObservedRecord, Page, Phase, Snapshot,
    Source, SyncOptions, TaskDescriptor, WorkRequest, storage::PostgresStore, sync,
    testing::Database,
};

#[derive(Default)]
struct Progress {
    reached_later_page: bool,
    saved_fast_records: bool,
    replacement_ready: bool,
}

struct Fixture {
    source: String,
    count: usize,
    discoveries: AtomicUsize,
    fetched: Vec<AtomicUsize>,
    active: AtomicUsize,
    peak: AtomicUsize,
    failing: usize,
    panic_once: AtomicBool,
    replace_inflight: bool,
    gate: Option<Arc<(Mutex<Progress>, Condvar)>>,
}

impl Fixture {
    fn new(source: &str, count: usize) -> Self {
        Self {
            source: source.into(),
            count,
            discoveries: AtomicUsize::new(0),
            fetched: (0..count).map(|_| AtomicUsize::new(0)).collect(),
            active: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
            failing: 0,
            panic_once: AtomicBool::new(false),
            replace_inflight: false,
            gate: None,
        }
    }
}

impl Source for Fixture {
    fn source(&self) -> &str {
        &self.source
    }

    fn record_domain<'a>(&self, key: &'a str) -> Option<&'a str> {
        key.split_once(':').map(|(domain, _)| domain)
    }

    fn discover(&mut self, _: Mode, _: Option<i64>, _: &Value, _: i64) -> Result<Page> {
        self.discoveries.fetch_add(1, Ordering::SeqCst);
        Ok(Page {
            changes: (0..self.count)
                .map(|id| Discovered::fetch(format!("media:{id:03}")))
                .collect(),
            next: None,
            ..Page::default()
        })
    }

    fn fetch(&mut self, _: &[FetchRequest]) -> Result<Vec<Option<ObservedRecord>>> {
        unreachable!("fixture uses queued acquisition")
    }

    fn acquisition(&self) -> Option<Acquisition<'_>> {
        Some(Acquisition::new(
            2,
            |request| {
                let id: usize = request.task.key[6..].parse()?;
                let version = self.fetched[id].fetch_add(1, Ordering::SeqCst) + 1;
                if id == 0 && self.panic_once.swap(false, Ordering::SeqCst) {
                    panic!("fixture worker interrupted");
                }
                if id < self.failing {
                    bail!("fixture temporary failure");
                }
                let active = self.active.fetch_add(1, Ordering::SeqCst) + 1;
                self.peak.fetch_max(active, Ordering::SeqCst);
                if let Some(gate) = &self.gate {
                    let (state, wake) = &**gate;
                    if id == 0 {
                        let start = Instant::now();
                        let mut progress = state.lock().unwrap();
                        if self.replace_inflight && version > 1 {
                            progress.replacement_ready = true;
                            wake.notify_all();
                        }
                        while if self.replace_inflight {
                            !progress.replacement_ready
                        } else {
                            !progress.reached_later_page || !progress.saved_fast_records
                        } {
                            let remaining = Duration::from_secs(5).saturating_sub(start.elapsed());
                            if remaining.is_zero() {
                                bail!("fast work did not advance past the slow request");
                            }
                            progress = wake.wait_timeout(progress, remaining).unwrap().0;
                        }
                    } else if id == 80 {
                        state.lock().unwrap().reached_later_page = true;
                        wake.notify_all();
                    }
                }
                self.active.fetch_sub(1, Ordering::SeqCst);
                Ok(Acquired {
                    records: vec![Snapshot {
                        key: request.task.key.clone(),
                        value: Some(json!({"id":id,"version":version})),
                        descriptor: TaskDescriptor::default(),
                    }],
                    related: if self.replace_inflight && id == 1 {
                        vec![WorkRequest {
                            root: "media:000".into(),
                            descriptor: TaskDescriptor {
                                requirements: trakkin_mappings_source::AcquisitionRequirements {
                                    intents: [trakkin_mappings_source::AcquisitionIntent::Full]
                                        .into(),
                                    ..Default::default()
                                },
                                trigger: trakkin_mappings_source::TaskTrigger {
                                    parent_move: Some("media:001:media:000".into()),
                                    ..Default::default()
                                },
                                ..TaskDescriptor::default()
                            },
                        }]
                    } else {
                        Vec::new()
                    },
                    ..Acquired::default()
                })
            },
            |_| false,
        ))
    }
}

fn store(database: &Database, source: &str) -> PostgresStore {
    PostgresStore::connect(database.url.as_str(), source, &["media"]).unwrap()
}

#[test]
fn fast_requests_cross_pages_and_commit_while_a_slow_request_is_in_flight() {
    let database = Database::start();
    let mut source = Fixture::new("test.rolling", 96);
    let gate = Arc::new((Mutex::new(Progress::default()), Condvar::new()));
    source.gate = Some(gate.clone());
    let mut storage = store(&database, source.source());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut reader = runtime
        .block_on(PgConnection::connect(database.url.as_str()))
        .unwrap();
    let result = sync(
        &mut source,
        &mut storage,
        SyncOptions::default(),
        100,
        |phase, report| {
            if phase == Phase::Fetching && report.changed >= 64 {
                let saved: i64 = runtime
                    .block_on(
                        sqlx::query_scalar(
                            "SELECT count(*) FROM ingestion.records WHERE source = 'test.rolling'",
                        )
                        .fetch_one(&mut reader),
                    )
                    .unwrap();
                if saved >= 64 {
                    gate.0.lock().unwrap().saved_fast_records = true;
                    gate.1.notify_all();
                }
            }
        },
    )
    .unwrap();
    assert!(result.report.complete);
    assert_eq!(result.report.fetched, 96);
    assert_eq!(result.report.changed, 96);
    assert_eq!(source.peak.load(Ordering::SeqCst), 2);
    assert!(
        source
            .fetched
            .iter()
            .all(|count| count.load(Ordering::SeqCst) == 1)
    );
    assert_eq!(storage.pending_work().unwrap(), 0);
}

#[test]
fn a_failed_request_waits_for_the_next_sync_after_its_siblings_are_saved() {
    let database = Database::start();
    let mut source = Fixture::new("test.rolling_retry", 96);
    source.failing = 1;
    let mut storage = store(&database, source.source());
    let first = sync(
        &mut source,
        &mut storage,
        SyncOptions::default(),
        100,
        |_, _| {},
    )
    .unwrap();
    assert!(first.report.complete);
    assert_eq!(
        first.report.failures,
        [("media:000".into(), "fixture temporary failure".into())].into()
    );
    assert_eq!(storage.inspect("", 100, false).unwrap().len(), 95);
    assert_eq!(storage.pending_work().unwrap(), 1);
    source.failing = 0;
    source.count = 0;
    let result = sync(
        &mut source,
        &mut storage,
        SyncOptions::default(),
        200,
        |_, _| {},
    )
    .unwrap();
    assert!(result.report.complete);
    assert!(result.report.failures.is_empty());
    assert_eq!(source.fetched[0].load(Ordering::SeqCst), 2);
    assert!(
        source.fetched[1..]
            .iter()
            .all(|count| count.load(Ordering::SeqCst) == 1)
    );
    assert_eq!(result.report.fetched, 1);
    assert_eq!(result.report.changed, 1);
    assert_eq!(storage.pending_work().unwrap(), 0);
}

#[test]
fn a_sync_with_many_failed_requests_fails_and_resumes() {
    let database = Database::start();
    let mut source = Fixture::new("test.rolling_outage", 128);
    source.failing = 101;
    let mut storage = store(&database, source.source());
    let first = sync(
        &mut source,
        &mut storage,
        SyncOptions::default(),
        100,
        |_, _| {},
    );
    assert!(
        first
            .unwrap_err()
            .to_string()
            .contains("fixture temporary failure")
    );
    assert_eq!(storage.inspect("", 200, false).unwrap().len(), 27);
    source.failing = 0;
    let result = sync(
        &mut source,
        &mut storage,
        SyncOptions::default(),
        200,
        |_, _| {},
    )
    .unwrap();
    assert!(result.report.complete);
    assert_eq!(source.discoveries.load(Ordering::SeqCst), 1);
    assert_eq!(result.report.fetched, 128);
    assert_eq!(result.report.changed, 128);
}

#[test]
fn a_worker_interruption_leaves_a_resumable_queue() {
    let database = Database::start();
    let mut source = Fixture::new("test.rolling_interruption", 96);
    source.panic_once.store(true, Ordering::SeqCst);
    let mut storage = store(&database, source.source());
    let first = sync(
        &mut source,
        &mut storage,
        SyncOptions::default(),
        100,
        |_, _| {},
    );
    assert!(first.unwrap_err().to_string().contains("worker panicked"));
    let result = sync(
        &mut source,
        &mut storage,
        SyncOptions::default(),
        200,
        |_, _| {},
    )
    .unwrap();
    assert!(result.report.complete);
    assert_eq!(source.discoveries.load(Ordering::SeqCst), 1);
    assert_eq!(result.report.fetched, 96);
    assert_eq!(storage.inspect("", 100, false).unwrap().len(), 96);
}

#[test]
fn a_parent_refresh_can_replace_an_inflight_generation() {
    let database = Database::start();
    let mut source = Fixture::new("test.rolling_generation", 2);
    source.replace_inflight = true;
    source.gate = Some(Arc::new((Mutex::new(Progress::default()), Condvar::new())));
    let mut storage = store(&database, source.source());
    let result = sync(
        &mut source,
        &mut storage,
        SyncOptions::default(),
        100,
        |_, _| {},
    )
    .unwrap();
    assert!(result.report.complete);
    assert_eq!(result.report.fetched, 2);
    assert_eq!(source.fetched[0].load(Ordering::SeqCst), 2);
    assert_eq!(source.fetched[1].load(Ordering::SeqCst), 1);
    assert_eq!(
        storage.get("media:000").unwrap().unwrap().payload["version"],
        2
    );
    assert_eq!(storage.pending_work().unwrap(), 0);
}
