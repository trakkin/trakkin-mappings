use serde_json::{Value, json};
use trakkin_mappings_source::{
    Discovered, Mode, Source, SyncOptions,
    storage::PostgresStore,
    sync,
    testing::{Database, reply, server},
};

use super::fixtures::seed_two_series;
use crate::Tvdb;

#[test]
fn incremental_updates_use_entity_type_when_record_type_is_empty() {
    let (endpoint, handle) = server(vec![
        reply("/login", json!({"data":{"token":"fixture"}})),
        reply(
            "/updates?since=96400&page=0",
            json!({"status":"success","data":[
                {"recordType":"","entityType":"movies","recordId":4,"methodInt":1},
                {"recordType":"","entityType":"series","recordId":1,"methodInt":2},
                {"recordType":"","entityType":"seasons","recordId":20,"seriesId":1,"methodInt":2},
                {"recordType":"","entityType":"episodes","recordId":12,"seriesId":1,"methodInt":3}
            ],"links":{"next":null}}),
        ),
    ]);
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, Tvdb::DOMAINS, &endpoint).unwrap();
    let page = provider
        .discover(Mode::Incremental, Some(100000), &Value::Null, 200000)
        .unwrap();
    handle.join().unwrap();
    let keys: std::collections::BTreeSet<_> = page.changes.iter().map(Discovered::key).collect();
    assert_eq!(
        keys,
        ["movie:4", "series:1", "season:20", "episode:12"]
            .into_iter()
            .collect()
    );
    assert!(
        page.changes
            .iter()
            .any(|change| change.key() == "episode:12")
    );
    assert!(page.next.is_none());
}

#[test]
fn movie_only_incremental_updates_use_plural_type_filter() {
    let (endpoint, handle) = server(vec![
        reply("/login", json!({"data":{"token":"fixture"}})),
        reply(
            "/updates?since=96400&page=0&type=movies",
            json!({"status":"success","data":[
                {"recordType":"","entityType":"movies","recordId":4,"methodInt":2}
            ],"links":{"next":null}}),
        ),
    ]);
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, &["movie"], &endpoint).unwrap();
    let page = provider
        .discover(Mode::Incremental, Some(100000), &Value::Null, 200000)
        .unwrap();
    handle.join().unwrap();
    assert_eq!(page.changes.len(), 1);
    assert!(page.changes[0].key() == "movie:4");
    assert!(page.next.is_none());
}

#[test]
fn child_updates_refresh_their_series() {
    let (endpoint, handle) = server(vec![
        reply("/login", json!({"data":{"token":"fixture"}})),
        reply(
            "/updates?since=96400&page=0",
            json!({"status":"success","data":[
            {"recordType":"episodes","recordId":12,"seriesId":1,"methodInt":3},
            {"recordType":"seasons","recordId":20,"methodInt":2}
        ],"links":{"next":null}}),
        ),
    ]);
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, &["series"], &endpoint).unwrap();
    let page = provider
        .discover(Mode::Incremental, Some(100000), &Value::Null, 200000)
        .unwrap();
    assert_eq!(page.changes.len(), 1);
    assert_eq!(page.changes[0].key(), "series:1");
    handle.join().unwrap();
}

#[test]
fn multi_domain_updates_coalesce_child_events() {
    let (endpoint, handle) = server(vec![
        reply("/login", json!({"data":{"token":"fixture"}})),
        reply(
            "/updates?since=96400&page=0",
            json!({"status":"success","data":[
            {"recordType":"episodes","recordId":12,"seriesId":1,"methodInt":3},
            {"recordType":"seasons","recordId":20,"methodInt":2},
            {"recordType":"seasons","recordId":20,"methodInt":2}
        ],"links":{"next":null}}),
        ),
    ]);
    let mut provider = Tvdb::with_fixture_endpoint(
        "fixture".into(),
        None,
        &["series", "season", "episode"],
        &endpoint,
    )
    .unwrap();
    let page = provider
        .discover(Mode::Incremental, Some(100000), &Value::Null, 200000)
        .unwrap();
    let keys: Vec<_> = page.changes.iter().map(|change| change.key()).collect();
    assert_eq!(keys, ["episode:12", "season:20", "series:1"]);
    let stage = page.changes[0].task().unwrap().stage.as_ref().unwrap();
    assert_eq!(stage["stage"], "update");
    assert_eq!(stage["deletion"]["recordId"], 12);
    handle.join().unwrap();
}

#[test]
fn quiet_updates_do_not_reacquire_old_series() {
    let database = Database::start();
    let mut store =
        PostgresStore::connect(database.url.as_str(), "com.thetvdb", &["series"]).unwrap();
    seed_two_series(&mut store);
    let seeded: Vec<_> = (1..=2)
        .map(|series| store.get(&format!("series:{series}")).unwrap().unwrap())
        .collect();
    let (endpoint, handle) = server(vec![
        reply("/login", json!({"data":{"token":"fixture"}})),
        reply(
            "/updates?",
            json!({"status":"success","data":[],"links":{"next":null}}),
        ),
    ]);
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, &["series"], &endpoint).unwrap();
    let run = sync(
        &mut provider,
        &mut store,
        SyncOptions::default(),
        100000 + 31 * 86400,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();
    assert_eq!(run.mode, Mode::Incremental);
    assert!(run.report.complete);
    assert_eq!(run.report.requests, 1);
    assert_eq!(run.report.verification_changes, 0);
    for (series, before) in (1..=2).zip(seeded) {
        let record = store.get(&format!("series:{series}")).unwrap().unwrap();
        assert_eq!(record.payload, before.payload);
        assert_eq!(record.revision, before.revision);
    }
}
