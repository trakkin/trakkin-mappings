use serde_json::json;
use trakkin_mappings_source::SyncOptions;

use super::{Fixture, database};

#[test]
fn reconciliation_never_sweeps_an_incomplete_catalogue_and_can_resume() {
    let (_database, source, mut store) = database("reconcile");
    Fixture::new(&source, &["media:1", "media:2", "media:gone"])
        .sync(
            &mut store,
            SyncOptions {
                full: false,

                ..SyncOptions::default()
            },
            100,
        )
        .unwrap();
    let mut fixture = Fixture::new(&source, &["media:1", "media:2"]);
    fixture.pages = vec![vec!["media:1".into()], vec!["media:2".into()]];
    fixture.fail_page = Some(1);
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
    assert_eq!(store.inspect("", 10, false).unwrap().len(), 3);
    assert_eq!(store.state().unwrap()["run"]["mode"], "full");
    fixture.fail_page = None;
    fixture
        .sync(&mut store, SyncOptions::default(), 300)
        .unwrap();
    let records = store.inspect("", 10, true).unwrap();
    assert_eq!(records.len(), 3);
    assert!(
        records
            .iter()
            .find(|record| record.key == "media:gone")
            .unwrap()
            .deleted
    );
    assert_eq!(store.inspect("", 10, false).unwrap().len(), 2);
}

#[test]
fn empty_catalogues_cannot_tombstone_existing_records() {
    let (_database, source, mut store) = database("empty");
    Fixture::new(&source, &["media:1"])
        .sync(
            &mut store,
            SyncOptions {
                full: false,

                ..SyncOptions::default()
            },
            100,
        )
        .unwrap();
    assert!(
        Fixture::new(&source, &[])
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
    assert!(!store.inspect("", 10, true).unwrap()[0].deleted);
    assert_eq!(store.revision().unwrap(), 1);
}

#[test]
fn a_nonempty_domain_cannot_hide_an_empty_required_catalogue() {
    let (_database, source, mut store) = database("empty_domain");
    Fixture::new(&source, &["media:1", "episode:1"])
        .sync(
            &mut store,
            SyncOptions {
                full: false,

                ..SyncOptions::default()
            },
            100,
        )
        .unwrap();
    let mut fixture = Fixture::new(&source, &["media:1"]);
    fixture.required_domains = vec!["media".into(), "episode".into()];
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
    assert_eq!(store.inspect("", 10, false).unwrap().len(), 2);
}

#[test]
fn deleted_roots_resume_normal_updates_when_they_reappear() {
    let (_database, source, mut store) = database("lifecycle");
    let mut fixture = Fixture::new(&source, &["media:1"]);
    fixture
        .sync(&mut store, SyncOptions::default(), 100)
        .unwrap();
    fixture.records.clear();
    fixture
        .sync(&mut store, SyncOptions::default(), 200)
        .unwrap();
    assert!(store.get("media:1").unwrap().unwrap().deleted);
    fixture.pages = vec![vec![]];
    fixture.fetched.clear();
    let monthly = fixture
        .sync(&mut store, SyncOptions::default(), 31 * 86400)
        .unwrap();
    assert!(monthly.complete);
    assert!(fixture.fetched.is_empty());
    fixture
        .records
        .insert("media:1".into(), json!({"id":"media:1","returned":true}));
    fixture.pages = vec![vec!["media:1".into()]];
    fixture
        .sync(&mut store, SyncOptions::default(), 32 * 86400)
        .unwrap();
    let record = store.get("media:1").unwrap().unwrap();
    assert!(!record.deleted);
    assert_eq!(record.payload["returned"], true);
}
