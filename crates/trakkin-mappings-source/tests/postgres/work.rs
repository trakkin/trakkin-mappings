use std::{collections::BTreeMap, sync::atomic::AtomicBool};

use anyhow::{Result, bail};
use serde_json::{Map, Value, json};
use trakkin_mappings_source::{
    Acquired, Discovered, FetchRequest, Mode, ObservedRecord, Page, Snapshot, Source, SyncOptions,
    TaskDescriptor, TaskRequest, storage::Update,
};

use super::{commit, database};

struct ScopedSource {
    source: String,
}

struct LifecycleSource {
    source: String,
    fail_once: AtomicBool,
    discovered: usize,
}

impl Source for ScopedSource {
    fn source(&self) -> &str {
        &self.source
    }

    fn record_domain<'a>(&self, key: &'a str) -> Option<&'a str> {
        key.split_once(':').map(|(domain, _)| domain)
    }

    fn discover(&mut self, _: Mode, _: Option<i64>, _: &Value, _: i64) -> Result<Page> {
        Ok(Page {
            changes: vec![Discovered::fetch("media:1".into())],
            ..Page::default()
        })
    }

    fn fetch(&mut self, _: &[FetchRequest]) -> Result<Vec<Option<ObservedRecord>>> {
        unreachable!("queued fixture acquires durable tasks")
    }

    fn membership_scope(&self, task: &TaskRequest) -> Result<Option<Map<String, Value>>> {
        Ok(task
            .descriptor
            .stage
            .as_ref()
            .and_then(|stage| stage["members"].as_object())
            .cloned())
    }

    fn acquisition(&self) -> Option<trakkin_mappings_source::Acquisition<'_>> {
        Some(trakkin_mappings_source::Acquisition::new(
            1,
            |request| {
                let task = &request.task;
                match task.key.as_str() {
                    "media:1" => Ok(Acquired {
                        tasks: vec![
                            TaskRequest {
                                key: "media:2".into(),
                                descriptor: TaskDescriptor {
                                    metadata: Map::from_iter([("route".into(), json!("fresh"))]),
                                    ..TaskDescriptor::default()
                                },
                            },
                            TaskRequest {
                                key: "episode:10".into(),
                                descriptor: TaskDescriptor {
                                    stage: Some(json!({"members":{"segment":1}})),
                                    ..TaskDescriptor::default()
                                },
                            },
                        ],
                        ..Acquired::default()
                    }),
                    "media:2" => {
                        assert_eq!(task.descriptor.metadata["route"], "fresh");
                        assert_eq!(request.stored.as_ref().unwrap()["route"], "previous");
                        assert_eq!(request.root, "media:1");
                        Ok(Acquired {
                            records: vec![Snapshot {
                                key: task.key.clone(),
                                value: Some(
                                    json!({"id":2,"route":task.descriptor.metadata["route"]}),
                                ),
                                descriptor: TaskDescriptor {
                                    parent: Some("media:1".into()),
                                    ..TaskDescriptor::default()
                                },
                            }],
                            ..Acquired::default()
                        })
                    }
                    "episode:10" => {
                        assert_eq!(request.members.as_deref().unwrap(), ["episode:1"]);
                        Ok(Acquired::default())
                    }
                    _ => unreachable!(),
                }
            },
            |_| false,
        ))
    }
}

impl Source for LifecycleSource {
    fn source(&self) -> &str {
        &self.source
    }

    fn record_domain<'a>(&self, key: &'a str) -> Option<&'a str> {
        key.split_once(':').map(|(domain, _)| domain)
    }

    fn discover(&mut self, _: Mode, _: Option<i64>, _: &Value, _: i64) -> Result<Page> {
        self.discovered += 1;
        Ok(Page {
            changes: vec![
                Discovered::absent(
                    "media:restored".into(),
                    json!({"reason":"earlier_deletion"}),
                ),
                Discovered::fetch("media:restored".into()),
                Discovered::fetch("media:removed".into()),
                Discovered::absent("media:removed".into(), json!({"reason":"current_deletion"})),
            ],
            ..Page::default()
        })
    }

    fn fetch(&mut self, _: &[FetchRequest]) -> Result<Vec<Option<ObservedRecord>>> {
        unreachable!("queued fixture acquires durable tasks")
    }

    fn acquisition(&self) -> Option<trakkin_mappings_source::Acquisition<'_>> {
        Some(trakkin_mappings_source::Acquisition::new(
            1,
            |request| {
                if self
                    .fail_once
                    .swap(false, std::sync::atomic::Ordering::SeqCst)
                {
                    bail!("fixture interrupted acquisition");
                }
                let task = &request.task;
                Ok(Acquired {
                    records: vec![Snapshot {
                        key: task.key.clone(),
                        value: task
                            .descriptor
                            .observation
                            .deletion
                            .is_none()
                            .then(|| json!({"id":task.key,"status":"current"})),
                        descriptor: task.descriptor.clone(),
                    }],
                    ..Acquired::default()
                })
            },
            |_| true,
        ))
    }
}

#[test]
fn queued_followups_receive_saved_metadata_and_only_matching_live_members() {
    let (_database, source, mut store) = database("scoped_followups");
    store.begin().unwrap();
    let mut updates = BTreeMap::from([(
        "media:2".into(),
        Update::record(&json!({"id":2}), json!({"route":"previous"})).unwrap(),
    )]);
    for (key, parent, segment, deleted) in [
        ("episode:1", "media:1", 1, false),
        ("episode:2", "media:1", 1, true),
        ("episode:3", "media:1", 2, false),
        ("episode:4", "media:9", 1, false),
    ] {
        let make = if deleted {
            Update::deletion
        } else {
            Update::record
        };
        let update = make(
            &json!({"id":key}),
            json!({"parent":parent,"segment":segment}),
        )
        .unwrap();
        updates.insert(key.into(), update);
    }
    commit(&mut store, updates).unwrap();
    store.finish().unwrap();
    let run = trakkin_mappings_source::sync(
        &mut ScopedSource { source },
        &mut store,
        SyncOptions::default(),
        200,
        |_, _| {},
    )
    .unwrap();
    assert!(run.report.complete);
    assert_eq!(run.report.fetched, 3);
    assert_eq!(
        store.get("media:2").unwrap().unwrap().payload["route"],
        "fresh"
    );
    assert!(!store.get("episode:3").unwrap().unwrap().deleted);
}

#[test]
fn queued_sync_resumes_the_latest_lifecycle_event_for_each_record() {
    let (_database, source, mut store) = database("lifecycle_events");
    store.begin().unwrap();
    commit(&mut store, BTreeMap::new()).unwrap();
    store.finish().unwrap();
    let mut provider = LifecycleSource {
        source,
        fail_once: AtomicBool::new(true),
        discovered: 0,
    };
    let first = trakkin_mappings_source::sync(
        &mut provider,
        &mut store,
        SyncOptions::default(),
        200,
        |_, _| {},
    );
    assert!(first.is_err());
    let run_id = store.state().unwrap()["run"]["id"].clone();
    let resumed = trakkin_mappings_source::sync(
        &mut provider,
        &mut store,
        SyncOptions::default(),
        300,
        |_, _| {},
    )
    .unwrap();
    assert!(resumed.report.complete);
    assert_eq!(resumed.id, run_id);
    let restored = store.get("media:restored").unwrap().unwrap();
    assert!(!restored.deleted);
    assert_eq!(
        restored.payload,
        json!({"id":"media:restored","status":"current"})
    );
    let removed = store.get("media:removed").unwrap().unwrap();
    assert!(removed.deleted);
    assert_eq!(removed.payload, json!({"reason":"current_deletion"}));
    assert_eq!(resumed.report.discovered, 2);
    assert_eq!(resumed.report.fetched, 2);
    assert_eq!(provider.discovered, 1);
}
