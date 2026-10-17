use serde_json::json;
use trakkin_mappings_source::{Mode, SyncOptions};

use super::{Fixture, database, inspection_connection};

#[test]
fn queued_discovery_replays_the_page_after_a_temporary_capture_failure() {
    let (database, source, mut store) = database("capture_recovery");
    let (runtime, mut inspection) = inspection_connection(&database);
    runtime.block_on(sqlx::raw_sql("CREATE SEQUENCE capture_attempt; CREATE FUNCTION fail_first_capture() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF nextval('capture_attempt')=1 THEN RAISE EXCEPTION 'fixture transient capture failure'; END IF; RETURN NEW; END $$; CREATE TRIGGER fail_once BEFORE INSERT ON ingestion.acquisitions FOR EACH ROW EXECUTE FUNCTION fail_first_capture();").execute(&mut inspection)).unwrap();
    let mut fixture = Fixture::new(&source, &["media:1"]);
    fixture.queued = true;
    let first = fixture.sync(&mut store, SyncOptions::default(), 100);
    assert!(first.is_err());
    assert_eq!(
        store.state().unwrap()["run"]["progress"],
        json!({"phase":"discover","cursor":null})
    );
    let completed = fixture
        .sync(&mut store, SyncOptions::default(), 200)
        .unwrap();
    assert!(completed.complete);
    assert_eq!(completed.fetched, 1);
    assert_eq!(fixture.modes, [Mode::Full, Mode::Full]);
    assert_eq!(
        store.get("media:1").unwrap().unwrap().payload,
        json!({"id":"media:1"})
    );
}

#[test]
fn queued_absence_reconciliation_replays_after_a_temporary_capture_failure() {
    let (database, source, mut store) = database("absence_capture_recovery");
    let mut original = Fixture::new(&source, &["media:1", "media:gone"]);
    original.queued = true;
    original
        .sync(&mut store, SyncOptions::default(), 100)
        .unwrap();
    let (runtime, mut inspection) = inspection_connection(&database);
    runtime.block_on(sqlx::raw_sql("CREATE SEQUENCE absence_attempt; CREATE FUNCTION fail_first_absence() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.root='media:gone' AND nextval('absence_attempt')=1 THEN RAISE EXCEPTION 'fixture transient absence capture failure'; END IF; RETURN NEW; END $$; CREATE TRIGGER fail_absence_once BEFORE INSERT OR UPDATE ON ingestion.acquisitions FOR EACH ROW EXECUTE FUNCTION fail_first_absence();").execute(&mut inspection)).unwrap();
    let mut fixture = Fixture::new(&source, &["media:1"]);
    fixture.queued = true;
    assert!(
        fixture
            .sync(
                &mut store,
                SyncOptions {
                    full: true,
                    restart: false
                },
                200
            )
            .is_err()
    );
    assert_eq!(
        store.state().unwrap()["run"]["progress"],
        json!({"phase":"absence","after":""})
    );
    let completed = fixture
        .sync(&mut store, SyncOptions::default(), 300)
        .unwrap();
    assert!(completed.complete);
    assert!(store.get("media:gone").unwrap().unwrap().deleted);
    assert_eq!(store.state().unwrap()["watermark"], 200);
}

#[test]
fn incremental_restart_rewinds_captured_work_to_the_successful_baseline() {
    let (_database, source, mut store) = database("incremental_rewind");
    let mut fixture = Fixture::new(&source, &["media:1", "media:2", "media:3"]);
    fixture.queued = true;
    fixture.pages = vec![vec!["media:1".into()]];
    fixture
        .sync(&mut store, SyncOptions::default(), 100)
        .unwrap();
    fixture.pages = vec![vec!["media:2".into()]];
    fixture.fail_key = Some("media:2".into());
    assert!(
        fixture
            .sync(&mut store, SyncOptions::default(), 200)
            .is_err()
    );
    assert_eq!(store.state().unwrap()["watermark"], 200);
    fixture.fail_key = None;
    fixture.pages = vec![vec!["media:2".into(), "media:3".into()]];
    let completed = fixture
        .sync(
            &mut store,
            SyncOptions {
                full: false,
                restart: true,
            },
            300,
        )
        .unwrap();
    assert!(completed.complete);
    assert_eq!(fixture.watermarks.last(), Some(&Some(100)));
    assert!(store.get("media:2").unwrap().is_some());
    assert!(store.get("media:3").unwrap().is_some());
}

#[test]
fn restarting_captured_work_rebuilds_an_expired_successful_baseline() {
    let (_database, source, mut store) = database("expired_restart_baseline");
    let mut fixture = Fixture::new(&source, &["media:1", "media:2"]);
    fixture.queued = true;
    fixture.max_incremental_age = Some(100);
    fixture
        .sync(&mut store, SyncOptions::default(), 100)
        .unwrap();
    fixture.pages = vec![vec!["media:2".into()]];
    fixture.fail_key = Some("media:2".into());
    assert!(
        fixture
            .sync(&mut store, SyncOptions::default(), 190)
            .is_err()
    );
    let captured = store.state().unwrap();
    assert_eq!(captured["watermark"], 190);
    assert_eq!(captured["last_run"]["started_at"], 100);
    fixture.fail_key = None;
    fixture.pages = vec![vec!["media:1".into(), "media:2".into()]];
    let rebuilt = fixture
        .sync(
            &mut store,
            SyncOptions {
                full: false,
                restart: true,
            },
            250,
        )
        .unwrap();
    assert!(rebuilt.complete);
    assert_eq!(fixture.modes, [Mode::Full, Mode::Incremental, Mode::Full]);
    assert_eq!(store.state().unwrap()["last_run"]["mode"], "full");
    assert_eq!(store.state().unwrap()["watermark"], 250);
    assert_eq!(store.inspect("", 10, false).unwrap().len(), 2);
}
