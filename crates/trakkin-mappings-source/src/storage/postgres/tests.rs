use serde_json::json;

use super::*;
use crate::{storage::Update, testing::Database};

#[test]
fn shared_contexts_preserve_the_numeric_representation_of_custom_metadata() {
    let database = Database::start();
    let source = "test.context";
    let mut store = PostgresStore::connect(database.url.as_str(), source, &["entry"]).unwrap();
    store.begin().unwrap();
    let metadata = |mode: Value| json!({"source":source,"run_id":"run","mode":mode});
    let entries = [
        ("entry:1", json!({}), metadata(json!(1))),
        ("entry:2", json!({}), metadata(json!(1.0))),
        (
            "entry:3",
            json!({}),
            metadata(json!({"options": [true, null]})),
        ),
    ];
    crate::testing::publish(&mut store, &entries);
    for (key, _, expected) in entries {
        assert_eq!(store.get(key).unwrap().unwrap().metadata, expected);
    }
}

#[test]
fn acquired_results_preserve_native_payloads_when_resuming_work() {
    let database = Database::start();
    let source = "test.saved_results";
    let mut storage = PostgresStore::connect(database.url.as_str(), source, &["media"]).unwrap();
    storage.begin().unwrap();
    let checkpoint = json!({"version":1,"watermark":172800});
    let acquired = crate::Acquired {
        part: Some(
            json!({"record":{"id":u64::MAX,"name":"Already acquired 日本語 \u{1f3ac}","literal":"\\u0000"}}),
        ),
        tasks: vec![crate::TaskRequest {
            key: "@page:2".into(),
            descriptor: crate::TaskDescriptor {
                stage: Some(json!({"page":2,"scope":"fixture"})),
                ..Default::default()
            },
        }],
        ..Default::default()
    };
    storage
        .capture(
            &checkpoint,
            "saved",
            &[crate::WorkRequest {
                root: "media:1".into(),
                descriptor: crate::TaskDescriptor::default(),
            }],
        )
        .unwrap();
    let task = storage.tasks(10).unwrap().remove(0);
    let generation = task.generation;
    storage.finish_task(&task, acquired.clone()).unwrap();
    drop(storage);

    let mut storage = PostgresStore::connect(database.url.as_str(), source, &["media"]).unwrap();
    storage.begin().unwrap();
    assert_eq!(storage.state().unwrap(), checkpoint);
    let tasks = storage.tasks(10).unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].key, "@page:2");
    assert_eq!(tasks[0].descriptor, acquired.tasks[0].descriptor);
    assert_eq!(tasks[0].generation, generation);
    let next = crate::Acquired {
        part: Some(json!({"page":2,"results":[{"id":2,"name":"Before\u{0000}After"}]})),
        ..Default::default()
    };
    storage.finish_task(&tasks[0], next.clone()).unwrap();
    drop(storage);

    let mut storage = PostgresStore::connect(database.url.as_str(), source, &["media"]).unwrap();
    storage.begin().unwrap();
    let pieces = storage.pieces("media:1", generation).unwrap();
    assert_eq!(pieces.len(), 2);
    assert!(pieces.iter().any(|piece| piece.part == acquired.part));
    assert!(pieces.iter().any(|piece| piece.part == next.part));
    assert_eq!(
        storage.ready_roots().unwrap(),
        vec![super::super::work::ReadyRoot {
            key: "media:1".into(),
            generation,
            verification: None
        }]
    );
    assert!(storage.complete_root("media:1", generation).unwrap());
    assert_eq!(storage.pending_work().unwrap(), 0);
    assert_eq!(storage.state().unwrap(), checkpoint);
}

#[test]
fn checkpoint_timeout_identifies_operation_and_rolls_back_batch() {
    let database = Database::start();
    let mut storage =
        PostgresStore::connect(database.url.as_str(), "example.c", &["anime"]).unwrap();
    storage.begin().unwrap();
    storage
        .client
        .batch_execute(
            "CREATE FUNCTION ingestion.delay_checkpoint() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN PERFORM pg_sleep(1); RETURN NEW; END $$;
         CREATE TRIGGER delay_checkpoint BEFORE INSERT ON ingestion.sync_state
         FOR EACH ROW EXECUTE FUNCTION ingestion.delay_checkpoint();
         SET statement_timeout = '100ms';",
        )
        .unwrap();
    let batch = super::super::Batch {
        updates: BTreeMap::from([(
            "anime:1".into(),
            Update::record(&json!({"id":1}), json!({})).unwrap(),
        )]),
    };
    let checkpoint = json!({"private_checkpoint":"not-for-diagnostics"});
    let commit = Commit {
        state: &checkpoint,
        batch: &batch,
        seen: &["anime:1".into()],
        run_id: "fixture",
    };
    let error = storage.commit(commit).unwrap_err();
    assert_eq!(
        error.to_string(),
        "Persist ingestion synchronization checkpoint"
    );
    assert_eq!(
        error
            .downcast_ref::<sqlx::Error>()
            .unwrap()
            .as_database_error()
            .unwrap()
            .code()
            .as_deref(),
        Some("57014")
    );
    assert!(!format!("{error:#}").contains("not-for-diagnostics"));
    storage
        .client
        .batch_execute(
            "SET statement_timeout = '120s'; DROP TRIGGER delay_checkpoint ON ingestion.sync_state",
        )
        .unwrap();
    assert_eq!(storage.revision().unwrap(), 0);
    assert!(storage.inspect("", 10, true).unwrap().is_empty());
    assert_eq!(storage.state().unwrap(), json!({}));
    storage
        .commit(Commit {
            state: &checkpoint,
            batch: &batch,
            seen: &["anime:1".into()],
            run_id: "fixture",
        })
        .unwrap();
    assert_eq!(storage.revision().unwrap(), 1);
    assert!(storage.get("anime:1").unwrap().is_some());
    assert_eq!(storage.state().unwrap(), checkpoint);
}
