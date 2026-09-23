use trakkin_mappings_source::SyncOptions;

use super::{Fixture, database};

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
