use std::collections::BTreeMap;

use serde_json::json;
use trakkin_mappings_source::SyncOptions;

use super::{Fixture, TEST_REFRESH, database};

#[test]
fn acquisition_uses_fresh_descriptors_and_falls_back_to_stored_addresses() {
    let (_database, source, mut store) = database("descriptors");
    let mut fixture = Fixture::new(&source, &["media:1", "media:2"]);
    fixture
        .metadata
        .insert("media:1".into(), json!({"address":"old"}));
    fixture
        .metadata
        .insert("media:2".into(), json!({"address":"stored"}));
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
    fixture.metadata = BTreeMap::from([("media:1".into(), json!({"address":"fresh"}))]);
    fixture.requests.get_mut().unwrap().clear();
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
    assert_eq!(store.revision().unwrap(), 2);
    assert_eq!(fixture.requests.get_mut().unwrap()[0].key, "media:1");
    assert_eq!(
        fixture.requests.get_mut().unwrap()[0].descriptor["address"],
        "fresh"
    );
    assert_eq!(fixture.requests.get_mut().unwrap()[1].key, "media:2");
    assert_eq!(
        fixture.requests.get_mut().unwrap()[1].descriptor["address"],
        "stored"
    );
    fixture.metadata.clear();
    fixture.requests.get_mut().unwrap().clear();
    fixture
        .sync(
            &mut store,
            SyncOptions {
                full: false,

                ..SyncOptions::default()
            },
            300,
        )
        .unwrap();
    assert_eq!(store.revision().unwrap(), 2);
    assert_eq!(
        fixture.requests.get_mut().unwrap()[0].descriptor["address"],
        "fresh"
    );
}

#[test]
fn incomplete_acquisition_batches_commit_no_records_and_can_retry() {
    let (_database, source, mut store) = database("incomplete_batch");
    let mut fixture = Fixture::new(&source, &["media:1", "media:2"]);
    fixture.incomplete = true;
    let error = fixture
        .sync(
            &mut store,
            SyncOptions {
                full: false,

                ..SyncOptions::default()
            },
            100,
        )
        .unwrap_err();
    assert!(error.to_string().contains("incomplete batch"));
    assert_eq!(store.revision().unwrap(), 0);
    assert!(store.inspect("", 10, true).unwrap().is_empty());
    assert!(store.state().unwrap()["watermark"].is_null());
    fixture.incomplete = false;
    fixture
        .sync(
            &mut store,
            SyncOptions {
                full: false,

                ..SyncOptions::default()
            },
            200,
        )
        .unwrap();
    assert_eq!(store.validate().unwrap(), 2);
    assert_eq!(store.state().unwrap()["watermark"], 100);
}

#[test]
fn age_alone_never_schedules_work() {
    let (_database, source, mut store) = database("freshness");
    let mut fixture = Fixture::new(&source, &["media:1", "media:2"]);
    fixture.queued = true;
    fixture
        .refresh_policies
        .insert("media".into(), TEST_REFRESH);
    fixture
        .sync(&mut store, SyncOptions::default(), 100)
        .unwrap();
    fixture.pages = vec![vec![]];
    fixture.fetched.get_mut().unwrap().clear();

    for now in [101, 31 * 86_400, 365 * 86_400] {
        fixture
            .sync(&mut store, SyncOptions::default(), now)
            .unwrap();
        assert!(fixture.fetched.get_mut().unwrap().is_empty(), "{now}");
    }
    let status = trakkin_mappings_source::status(&mut store).unwrap();
    assert!(status.ingestion_schema_bytes > 0);
    assert_eq!(status.scopes[0].overdue_refresh_records, 0);
}
