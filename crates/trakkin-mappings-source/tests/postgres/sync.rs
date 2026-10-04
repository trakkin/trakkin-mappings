use serde_json::json;
use trakkin_mappings_source::{Mode, SyncOptions, storage::Cursor};

use super::{Fixture, database, reopen};

#[test]
fn interrupted_initial_sync_replays_without_refetching_records_committed_by_that_run() {
    let (database, source, mut store) = database("replay");
    let mut fixture = Fixture::new(&source, &["media:1", "media:2", "media:3", "media:4"]);
    fixture.batch_size = 2;
    fixture.fail_key = Some("media:3".into());
    assert!(
        fixture
            .sync(
                &mut store,
                SyncOptions {
                    full: false,

                    ..SyncOptions::default()
                },
                100
            )
            .is_err()
    );
    assert_eq!(store.inspect("", 10, true).unwrap().len(), 2);
    assert_eq!(store.revision().unwrap(), 1);
    assert_eq!(
        store.state().unwrap()["run"]["progress"],
        json!({"phase":"batch","next":null})
    );
    drop(store);
    let mut store = reopen(&database, &source, &["media", "episode"]);
    fixture.fail_page = Some(0);
    fixture.fail_key = None;
    fixture.fetched.get_mut().unwrap().clear();
    let report = fixture
        .sync(&mut store, SyncOptions::default(), 200)
        .unwrap();
    assert!(report.complete);
    assert_eq!(report.discovered, 4);
    assert_eq!(report.fetched, 4);
    assert_eq!(report.changed, 4);
    assert_eq!(*fixture.fetched.get_mut().unwrap(), ["media:3", "media:4"]);
    assert_eq!(store.revision().unwrap(), 2);
    assert_eq!(store.state().unwrap()["watermark"], 100);
}

#[test]
fn unchanged_sync_advances_watermark_without_creating_payload_revisions() {
    let (_database, source, mut store) = database("noop");
    let mut fixture = Fixture::new(&source, &["media:1"]);
    fixture
        .sync(
            &mut store,
            SyncOptions {
                full: false,

                ..SyncOptions::default()
            },
            100,
        )
        .unwrap();
    let report = fixture
        .sync(
            &mut store,
            SyncOptions {
                full: false,

                ..SyncOptions::default()
            },
            200,
        )
        .unwrap();
    assert_eq!(report.changed, 0);
    assert_eq!(report.unchanged, 1);
    assert_eq!(store.revision().unwrap(), 1);
    assert_eq!(store.state().unwrap()["watermark"], 200);
    let records = store
        .changes(&Cursor::default(), None, 100)
        .unwrap()
        .records;
    assert_eq!(records.len(), 1);
}

#[test]
fn restart_preserves_committed_data_and_watermarks_and_cannot_interrupt_a_writer() {
    let (database, source, mut store) = database("restart");
    Fixture::new(&source, &["media:1"])
        .sync(&mut store, SyncOptions::default(), 100)
        .unwrap();
    let mut fixture = Fixture::new(&source, &["media:1", "media:2"]);
    fixture.batch_size = 1;
    fixture.fail_key = Some("media:2".into());
    let options = SyncOptions::default();
    assert!(fixture.sync(&mut store, options, 200).is_err());
    let old_id = store.state().unwrap()["run"]["id"].clone();
    let mut other = reopen(&database, &source, &["media", "episode"]);
    let restart = SyncOptions {
        restart: true,
        ..options
    };
    store.begin().unwrap();
    let conflict = fixture.sync(&mut other, restart, 300).unwrap_err();
    assert!(conflict.to_string().contains("Another ingestion writer"));
    store.finish().unwrap();
    let revision = other.revision().unwrap();
    assert!(fixture.sync(&mut other, restart, 300).is_err());
    let checkpoint = other.state().unwrap();
    assert_ne!(checkpoint["run"]["id"], old_id);
    assert_eq!(checkpoint["run"]["started_at"], 300);
    assert_eq!(checkpoint["watermark"], 100);
    assert_eq!(other.revision().unwrap(), revision);
    assert_eq!(other.inspect("", 10, false).unwrap().len(), 1);
    fixture.fail_key = None;
    fixture.sync(&mut store, options, 400).unwrap();
    other.begin().unwrap();
    assert_eq!(other.state().unwrap()["watermark"], 300);
    assert_eq!(other.validate().unwrap(), 2);
}

#[test]
fn a_full_sync_advances_the_shared_baseline_and_refreshes_existing_records() {
    let (_database, source, mut store) = database("full_baseline");
    let mut fixture = Fixture::new(&source, &["media:1"]);
    fixture
        .sync(&mut store, SyncOptions::default(), 100)
        .unwrap();
    fixture
        .records
        .insert("media:1".into(), json!({"id":"media:1","updated":true}));
    fixture.provider_checkpoint = json!({"after":50});
    fixture
        .sync(
            &mut store,
            SyncOptions {
                full: true,
                ..SyncOptions::default()
            },
            200,
        )
        .unwrap();
    assert_eq!(store.state().unwrap()["watermark"], 200);
    assert_eq!(
        store.get("media:1").unwrap().unwrap().payload["updated"],
        true
    );
    fixture
        .sync(&mut store, SyncOptions::default(), 300)
        .unwrap();
    assert_eq!(fixture.modes, [Mode::Full, Mode::Full, Mode::Incremental]);
    assert_eq!(fixture.watermarks, [None, Some(100), Some(200)]);
    assert_eq!(fixture.restored, json!({"after":50}));
}

#[test]
fn full_sync_resumes_its_absence_sweep_and_preserves_completed_discovery_state() {
    let (database, source, mut store) = database("absence_resume");
    Fixture::new(&source, &["media:1", "media:gone"])
        .sync(&mut store, SyncOptions::default(), 100)
        .unwrap();
    let mut fixture = Fixture::new(&source, &["media:1"]);
    fixture.provider_checkpoint = json!({"after":500});
    fixture.fail_key = Some("media:gone".into());
    assert!(
        fixture
            .sync(
                &mut store,
                SyncOptions {
                    full: true,
                    ..SyncOptions::default()
                },
                200
            )
            .is_err()
    );
    assert_eq!(
        store.state().unwrap()["run"]["progress"]["phase"],
        "absence"
    );
    drop(store);
    let mut store = reopen(&database, &source, &["media", "episode"]);
    let mut fixture = Fixture::new(&source, &["media:1"]);
    fixture
        .sync(&mut store, SyncOptions::default(), 300)
        .unwrap();
    assert!(fixture.modes.is_empty());
    assert_eq!(fixture.restored, json!({"after":500}));
    assert_eq!(store.state().unwrap()["provider"], json!({"after":500}));
    assert_eq!(store.state().unwrap()["watermark"], 200);
    assert!(store.get("media:gone").unwrap().unwrap().deleted);
}

#[test]
fn changing_a_pending_incremental_sync_to_full_requires_explicit_restart() {
    let (_database, source, mut store) = database("switch_mode");
    Fixture::new(&source, &["media:1"])
        .sync(&mut store, SyncOptions::default(), 100)
        .unwrap();
    let mut fixture = Fixture::new(&source, &["media:1", "media:2"]);
    fixture.fail_key = Some("media:2".into());
    assert!(
        fixture
            .sync(&mut store, SyncOptions::default(), 200)
            .is_err()
    );
    let state = store.state().unwrap();
    let full = SyncOptions {
        full: true,
        ..SyncOptions::default()
    };
    let error = fixture.sync(&mut store, full, 300).unwrap_err();
    assert!(error.to_string().contains("--full --restart"));
    assert_eq!(store.state().unwrap(), state);
    fixture.fail_key = None;
    fixture
        .sync(
            &mut store,
            SyncOptions {
                restart: true,
                ..full
            },
            400,
        )
        .unwrap();
    assert_eq!(store.state().unwrap()["watermark"], 400);
    assert_eq!(store.state().unwrap()["last_run"]["mode"], "full");
}

#[test]
fn restart_before_initialization_keeps_records_but_starts_a_new_full_scan() {
    let (_database, source, mut store) = database("restart_initial");
    let mut fixture = Fixture::new(&source, &["media:1", "media:2", "media:3"]);
    fixture.batch_size = 2;
    fixture.fail_key = Some("media:3".into());
    let options = SyncOptions::default();
    assert!(fixture.sync(&mut store, options, 100).is_err());
    let old_id = store.state().unwrap()["run"]["id"].clone();
    fixture.fail_page = Some(0);
    assert!(
        fixture
            .sync(
                &mut store,
                SyncOptions {
                    restart: true,
                    ..options
                },
                200
            )
            .is_err()
    );
    let state = store.state().unwrap();
    assert_ne!(state["run"]["id"], old_id);
    assert_eq!(state["run"]["mode"], "full");
    assert!(state["watermark"].is_null());
    assert_eq!(store.inspect("", 10, false).unwrap().len(), 2);
    fixture.fail_page = None;
    fixture.fail_key = None;
    fixture.fetched.get_mut().unwrap().clear();
    fixture.sync(&mut store, options, 300).unwrap();
    assert_eq!(
        *fixture.fetched.get_mut().unwrap(),
        ["media:1", "media:2", "media:3"]
    );
    assert_eq!(store.state().unwrap()["watermark"], 200);
}

#[test]
fn unfinished_sync_blocks_only_overlapping_catalogues() {
    let (database, source, mut store) = database("pending_scope");
    let mut fixture = Fixture::new(&source, &["media:1"]);
    fixture.fail_page = Some(0);
    assert!(
        fixture
            .sync(&mut store, SyncOptions::default(), 100)
            .is_err()
    );
    let mut overlap = reopen(&database, &source, &["episode"]);
    assert!(
        overlap
            .begin()
            .unwrap_err()
            .to_string()
            .contains("Another catalogue owns")
    );
    let mut independent = reopen(&database, &source, &["movie"]);
    independent.begin().unwrap();
    independent.finish().unwrap();
    fixture.fail_page = None;
    fixture
        .sync(&mut store, SyncOptions::default(), 200)
        .unwrap();
    assert!(
        overlap
            .begin()
            .unwrap_err()
            .to_string()
            .contains("Another catalogue owns")
    );
}
