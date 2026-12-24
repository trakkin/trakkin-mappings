use serde_json::json;
use trakkin_mappings_source::{
    Acquired, AcquisitionIntent, ChangeWindow, SyncOptions, TaskDescriptor, TaskRequest,
    WorkRequest,
};

use super::{Fixture, database, reopen};

#[test]
fn durable_work_coalesces_and_fences_stale_task_completions() {
    let (_database, _, mut store) = database("durable_work");
    store.begin().unwrap();
    let work = [WorkRequest {
        root: "media:1".into(),
        descriptor: TaskDescriptor::default(),
    }];
    store
        .capture(&json!({"watermark":100}), "first", &work)
        .unwrap();
    let first = store.tasks(10).unwrap().remove(0);
    store
        .capture(&json!({"watermark":200}), "first", &work)
        .unwrap();
    assert_eq!(store.tasks(10).unwrap()[0].generation, first.generation);
    assert_eq!(store.state().unwrap()["watermark"], 200);
    store
        .capture(&json!({"watermark":300}), "newer", &work)
        .unwrap();
    assert!(!store.finish_task(&first, Acquired::default()).unwrap());
    let pending = store.tasks(10).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].key, "media:1");
    assert!(pending[0].generation > first.generation);
    assert!(
        store
            .finish_task(
                &pending[0],
                Acquired {
                    tasks: vec![TaskRequest {
                        key: "episode:2".into(),
                        descriptor: TaskDescriptor::default()
                    }],
                    ..Acquired::default()
                }
            )
            .unwrap()
    );
    assert_eq!(store.tasks(10).unwrap()[0].key, "episode:2");
    assert!(
        store
            .capture(
                &json!({"watermark":400}),
                "invalid",
                &[WorkRequest {
                    root: String::new(),
                    descriptor: TaskDescriptor::default()
                }]
            )
            .is_err()
    );
    assert_eq!(store.state().unwrap()["watermark"], 300);
}

#[test]
fn pending_and_successor_requirements_merge_without_overwriting_saved_results() {
    let (_database, _, mut store) = database("merged_work");
    store.begin().unwrap();
    let request = |intent, id: &str, from| {
        let mut descriptor = TaskDescriptor::default();
        descriptor.require(intent);
        descriptor.requirements.affected.insert(id.into());
        descriptor.requirements.windows.insert(ChangeWindow {
            from: Some(from),
            until: from + 10,
        });
        WorkRequest {
            root: "media:1".into(),
            descriptor,
        }
    };
    let initial = request(AcquisitionIntent::Metadata, "episode:101", 10);
    let membership = request(AcquisitionIntent::Membership, "episode:102", 30);
    store
        .capture(&json!({}), "first", std::slice::from_ref(&initial))
        .unwrap();
    let old = store.tasks(1).unwrap().remove(0);
    store
        .capture(&json!({}), "first", std::slice::from_ref(&membership))
        .unwrap();
    let task = store.tasks(1).unwrap().remove(0);
    assert_ne!(task.generation, old.generation);
    assert!(!store.finish_task(&old, Acquired::default()).unwrap());
    assert_eq!(
        task.descriptor.requirements.intents,
        [AcquisitionIntent::Metadata, AcquisitionIntent::Membership].into()
    );
    assert_eq!(
        task.descriptor.requirements.affected,
        ["episode:101".into(), "episode:102".into()].into()
    );
    assert_eq!(task.descriptor.requirements.windows.len(), 2);
    store
        .capture(&json!({}), "first", &[initial, membership])
        .unwrap();
    assert_eq!(store.tasks(1).unwrap()[0].generation, task.generation);

    store
        .finish_task(
            &task,
            Acquired {
                part: Some(json!({"saved":true})),
                tasks: vec![TaskRequest {
                    key: "child".into(),
                    descriptor: TaskDescriptor::default(),
                }],
                ..Acquired::default()
            },
        )
        .unwrap();
    let later = request(AcquisitionIntent::ExternalIdentifiers, "episode:103", 50);
    let order = request(AcquisitionIntent::Ordering, "episode:104", 70);
    store
        .capture(&json!({}), "second", std::slice::from_ref(&later))
        .unwrap();
    store
        .capture(&json!({}), "second", std::slice::from_ref(&order))
        .unwrap();
    store.capture(&json!({}), "second", &[later]).unwrap();
    let child = store.tasks(1).unwrap().remove(0);
    assert_eq!(
        (child.key.as_str(), child.generation),
        ("child", task.generation)
    );
    store.finish_task(&child, Acquired::default()).unwrap();
    assert!(
        store
            .pieces(&task.root, task.generation)
            .unwrap()
            .iter()
            .any(|piece| piece.part == Some(json!({"saved":true})))
    );
    assert!(store.complete_root(&task.root, task.generation).unwrap());
    let successor = store.tasks(1).unwrap().remove(0);
    assert_ne!(successor.generation, task.generation);
    assert_eq!(
        successor.descriptor.requirements.intents,
        [
            AcquisitionIntent::ExternalIdentifiers,
            AcquisitionIntent::Ordering
        ]
        .into()
    );
    assert_eq!(
        successor.descriptor.requirements.affected,
        ["episode:103".into(), "episode:104".into()].into()
    );
    assert_eq!(successor.descriptor.requirements.windows.len(), 2);
}

#[test]
fn restarted_roots_discard_saved_results_and_wait_for_the_next_retry() {
    let (_database, _, mut store) = database("restarted_work");
    store.begin().unwrap();
    let request = |intent| {
        let mut descriptor = TaskDescriptor::default();
        descriptor.require(intent);
        WorkRequest {
            root: "media:1".into(),
            descriptor,
        }
    };
    store
        .capture(&json!({}), "first", &[request(AcquisitionIntent::Metadata)])
        .unwrap();
    let root = store.tasks(1).unwrap().remove(0);
    store
        .finish_task(
            &root,
            Acquired {
                tasks: ["episode:1", "episode:2"]
                    .map(|key| TaskRequest {
                        key: key.into(),
                        descriptor: TaskDescriptor::default(),
                    })
                    .into(),
                ..Acquired::default()
            },
        )
        .unwrap();
    store
        .capture(
            &json!({}),
            "second",
            &[request(AcquisitionIntent::Membership)],
        )
        .unwrap();
    let children = store.tasks(10).unwrap();
    assert_eq!(children.len(), 2);

    store.restart_root(&children[0], "outdated").unwrap();
    store.restart_root(&children[1], "outdated").unwrap();
    assert!(
        !store
            .finish_task(&children[1], Acquired::default())
            .unwrap()
    );
    assert!(store.tasks(10).unwrap().is_empty());
    assert_eq!(store.pending_work().unwrap(), 1);

    store.retry_errors().unwrap();
    let restarted = store.tasks(10).unwrap();
    assert_eq!(restarted.len(), 1);
    assert_eq!(restarted[0].key, "media:1");
    assert!(restarted[0].generation > root.generation);
    assert_eq!(
        restarted[0].descriptor.requirements.intents,
        [AcquisitionIntent::Metadata, AcquisitionIntent::Membership].into()
    );
    store
        .finish_task(&restarted[0], Acquired::default())
        .unwrap();
    assert!(
        store
            .complete_root("media:1", restarted[0].generation)
            .unwrap()
    );
    assert_eq!(store.pending_work().unwrap(), 0);
}

#[test]
fn child_task_fanout_is_batched_and_conflicts_roll_back_completion() {
    let (_database, _, mut store) = database("fanout");
    store.begin().unwrap();
    store
        .capture(
            &json!({}),
            "first",
            &[WorkRequest {
                root: "media:1".into(),
                descriptor: TaskDescriptor::default(),
            }],
        )
        .unwrap();
    let root = store.tasks(1).unwrap().remove(0);
    let children: Vec<_> = (1000..2000)
        .map(|id| TaskRequest {
            key: format!("episode:{id}"),
            descriptor: TaskDescriptor {
                metadata: [("id".into(), json!(id))].into_iter().collect(),
                ..TaskDescriptor::default()
            },
        })
        .collect();
    store
        .finish_task(
            &root,
            Acquired {
                tasks: children,
                ..Acquired::default()
            },
        )
        .unwrap();
    let tasks = store.tasks(1000).unwrap();
    assert_eq!(tasks.len(), 1000);
    assert!(
        store
            .finish_task(
                &tasks[0],
                Acquired {
                    tasks: vec![TaskRequest {
                        key: tasks[1].key.clone(),
                        descriptor: TaskDescriptor::default()
                    }],
                    ..Acquired::default()
                }
            )
            .is_err()
    );
    assert_eq!(store.tasks(1000).unwrap().len(), 1000);
    store
        .finish_task(
            &tasks[0],
            Acquired {
                tasks: vec![TaskRequest {
                    key: tasks[1].key.clone(),
                    descriptor: tasks[1].descriptor.clone(),
                }],
                ..Acquired::default()
            },
        )
        .unwrap();
    assert_eq!(store.tasks(1000).unwrap().len(), 999);
}

#[test]
fn queued_acquisition_keeps_its_domain_scope_exclusive_after_completion() {
    let (database, source, mut store) = database("queued_scope");
    store.begin().unwrap();
    store
        .capture(
            &json!({"watermark":100}),
            "pending",
            &[WorkRequest {
                root: "media:1".into(),
                descriptor: TaskDescriptor::default(),
            }],
        )
        .unwrap();
    store.finish().unwrap();
    let mut overlap = reopen(&database, &source, &["media"]);
    assert!(
        overlap
            .begin()
            .unwrap_err()
            .to_string()
            .contains("Another catalogue owns")
    );
    store.begin().unwrap();
    let task = store.tasks(1).unwrap().remove(0);
    store.finish_task(&task, Acquired::default()).unwrap();
    store.complete_root(&task.root, task.generation).unwrap();
    store.finish().unwrap();
    assert!(
        overlap
            .begin()
            .unwrap_err()
            .to_string()
            .contains("Another catalogue owns")
    );
}

#[test]
fn newer_hints_wait_for_inflight_progress_and_verification_is_revision_fenced() {
    let (_database, _, mut store) = database("work_progress");
    store.begin().unwrap();
    let work = [WorkRequest {
        root: "media:1".into(),
        descriptor: TaskDescriptor::default(),
    }];
    store.capture(&json!({}), "old", &work).unwrap();
    let first = store.tasks(1).unwrap().remove(0);
    store
        .finish_task(
            &first,
            Acquired {
                tasks: vec![TaskRequest {
                    key: "child".into(),
                    descriptor: TaskDescriptor::default(),
                }],
                ..Acquired::default()
            },
        )
        .unwrap();
    store.capture(&json!({}), "new", &work).unwrap();
    let child = store.tasks(1).unwrap().remove(0);
    assert_eq!(child.generation, first.generation);
    assert_eq!(child.key, "child");
    store.finish_task(&child, Acquired::default()).unwrap();
    store.complete_root(&first.root, first.generation).unwrap();
    let newer = store.tasks(1).unwrap().remove(0);
    assert!(newer.generation > first.generation);
    assert_eq!(newer.key, "media:1");
    assert!(!store.finish_task(&child, Acquired::default()).unwrap());
    store.request_verification("first", &["media"]).unwrap();
    let boundary = store.verification().unwrap().requested;
    store
        .capture(
            &json!({}),
            "needs-proof",
            &[WorkRequest {
                root: "media:2".into(),
                descriptor: TaskDescriptor::default(),
            }],
        )
        .unwrap();
    assert!(
        store
            .tasks(10)
            .unwrap()
            .iter()
            .any(|task| task.root == "media:2" && task.descriptor.requires_full())
    );
    store.request_verification("first", &["media"]).unwrap();
    assert_eq!(store.verification().unwrap().requested, boundary);
    store
        .verification_progress(Some(""), boundary, &["media"], 100)
        .unwrap();
    store.request_verification("newer", &["media"]).unwrap();
    store
        .verification_progress(None, boundary, &["media"], 200)
        .unwrap();
    let verification = store.verification().unwrap();
    assert_eq!(verification.completed, boundary);
    assert!(verification.requested > boundary);
}

#[test]
fn queued_sync_continues_after_discovery_and_queue_thresholds() {
    let (_database, source, mut store) = database("queued_completion");
    let mut fixture = Fixture::new(&source, &[]);
    fixture.queued = true;
    fixture.pages = (0..40)
        .map(|page| {
            (0..3)
                .map(|offset| {
                    let key = format!("media:{}", page * 3 + offset);
                    fixture.records.insert(key.clone(), json!({"id":key}));
                    key
                })
                .collect()
        })
        .collect();
    let report = fixture
        .sync(&mut store, SyncOptions::default(), 100)
        .unwrap();
    assert!(report.complete);
    assert!(report.feed_complete);
    assert_eq!(report.pending_work, 0);
    assert_eq!(report.fetched, 120);
    assert_eq!(fixture.modes.len(), 40);
    assert_eq!(store.validate().unwrap(), 120);
    assert!(store.state().unwrap().get("run").is_none());
}
