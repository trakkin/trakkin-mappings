use serde_json::{Value, json};
use trakkin_mappings_source::{
    SyncOptions, TaskDescriptor, status,
    storage::PostgresStore,
    sync,
    testing::{Database, Reply, reply, server},
};

use super::fixtures::{
    missing_record, ordered_fixture, routed_fixture, seed_two_series, series_fixture,
};
use crate::Tvdb;

#[test]
fn deleted_children_retain_known_parent_metadata_after_a_current_lookup() {
    let database = Database::start();
    let domains = ["series", "episode"];
    let mut store = PostgresStore::connect(database.url.as_str(), "com.thetvdb", &domains).unwrap();
    store.begin().unwrap();
    let batch = trakkin_mappings_source::storage::Batch {
        updates: std::collections::BTreeMap::from([(
            "episode:10".into(),
            trakkin_mappings_source::storage::Update::record(
                &json!({"id":10,"seriesId":1}),
                json!({"parent":"series:1"}),
            )
            .unwrap(),
        )]),
    };
    store
        .commit(trakkin_mappings_source::storage::Commit {
            state: &json!({"version":1,"watermark":100000}),
            batch: &batch,
            seen: &[],
            run_id: "seed",
        })
        .unwrap();
    let (endpoint, handle) = server(vec![
        reply("/login", json!({"data":{"token":"fixture"}})),
        reply(
            "/updates?",
            json!({"status":"success","data":[{"recordType":"episodes","recordId":10,"methodInt":3}],"links":{"next":null}}),
        ),
        missing_record("/episodes/10/extended"),
        reply(
            "/series/1/extended",
            json!({"status":"success","data":{"id":1,"defaultSeasonType":1,"seasonTypes":[],"seasons":[]}}),
        ),
    ]);
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, &domains, &endpoint).unwrap();
    let summary = sync(
        &mut provider,
        &mut store,
        SyncOptions::default(),
        200000,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();
    assert!(summary.report.complete);
    assert!(!summary.report.verification_pending);
    let record = store.get("episode:10").unwrap().unwrap();
    assert!(record.deleted);
    assert_eq!(record.metadata["parent"], "series:1");
    assert!(store.parents(&["episode:10".into()]).unwrap().is_empty());
}

#[test]
fn verification_resumes_failed_order_pages_and_finishes_in_the_next_invocation() {
    let database = Database::start();
    let mut store =
        PostgresStore::connect(database.url.as_str(), "com.thetvdb", &["series"]).unwrap();
    store.begin().unwrap();
    let batch = trakkin_mappings_source::storage::Batch {
        updates: std::collections::BTreeMap::from([(
            "series:1".into(),
            trakkin_mappings_source::storage::Update::record(
                &json!({"series":{"id":1},"episode_orders":{}}),
                json!({}),
            )
            .unwrap(),
        )]),
    };
    store
        .commit(trakkin_mappings_source::storage::Commit {
            state: &json!({"version":1,"watermark":100000}),
            batch: &batch,
            seen: &[],
            run_id: "seed",
        })
        .unwrap();
    store
        .request_verification("repair-one", &["series"])
        .unwrap();
    let boundary = store.verification().unwrap().requested;
    let options = SyncOptions::default();
    let (endpoint, handle) = server(vec![
        reply("/login", json!({"data":{"token":"fixture"}})),
        reply(
            "/series/1/extended",
            json!({"status":"success","data":{"id":1,"defaultSeasonType":1,"seasonTypes":[{"id":1,"type":"official"}],"seasons":[]}}),
        ),
        reply(
            "/series/1/episodes/official?page=0",
            json!({"status":"success","data":{"series":{"id":1},"episodes":[]},"links":{"next":"?page=1"}}),
        ),
        reply(
            "/updates?",
            json!({"status":"success","data":[],"links":{"next":null}}),
        ),
        Reply {
            status: 403,
            ..reply("/series/1/episodes/official?page=1", Value::Null)
        },
    ]);
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, &["series"], &endpoint).unwrap();
    assert!(sync(&mut provider, &mut store, options, 200000, |_, _| {}).is_err());
    handle.join().unwrap();
    let first = status(&mut store).unwrap().scopes.remove(0).active.unwrap();
    assert!(!first.report.complete);
    assert!(first.report.verification_pending);
    let (endpoint, handle) = server(vec![
        reply("/login", json!({"data":{"token":"fixture"}})),
        reply(
            "/series/1/episodes/official?page=1",
            json!({"status":"success","data":{"series":{"id":1},"episodes":[]},"links":{"next":null}}),
        ),
    ]);
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, &["series"], &endpoint).unwrap();
    let second = sync(&mut provider, &mut store, options, 300000, |_, _| {}).unwrap();
    handle.join().unwrap();
    assert_eq!(second.id, first.id);
    assert!(second.report.complete);
    assert!(!second.report.verification_pending);
    assert_eq!(store.verification().unwrap().completed, boundary);
}

#[test]
fn parentless_deletions_do_not_reverify_unrelated_series() {
    let database = Database::start();
    let domains = ["series", "episode"];
    let mut store = PostgresStore::connect(database.url.as_str(), "com.thetvdb", &domains).unwrap();
    seed_two_series(&mut store);
    let unrelated = store.get("series:1").unwrap().unwrap();

    let (endpoint, handle) = server(vec![
        reply("/login", json!({"data":{"token":"fixture"}})),
        reply(
            "/updates?",
            json!({"status":"success","data":[{"recordType":"episodes","recordId":99,"methodInt":3}],"links":{"next":null}}),
        ),
        missing_record("/episodes/99/extended"),
    ]);
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, &domains, &endpoint).unwrap();
    let run = sync(
        &mut provider,
        &mut store,
        SyncOptions::default(),
        100001,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();
    assert!(run.report.complete);
    assert!(!run.report.verification_pending);
    assert_eq!(store.verification().unwrap().requested, 0);
    assert_eq!(store.state().unwrap()["watermark"], 100001);
    let deleted = store.get("episode:99").unwrap().unwrap();
    assert!(deleted.deleted);
    assert!(deleted.metadata["parent"].is_null());
    assert_eq!(deleted.metadata["parent_unresolved"], true);
    let unchanged = store.get("series:1").unwrap().unwrap();
    assert_eq!(unchanged.payload, unrelated.payload);
    assert_eq!(unchanged.metadata, unrelated.metadata);
}

#[test]
fn queued_deletion_refreshes_a_parent_learned_after_discovery() {
    let database = Database::start();
    let domains = ["series", "episode"];
    let mut store = PostgresStore::connect(database.url.as_str(), "com.thetvdb", &domains).unwrap();
    seed_two_series(&mut store);
    let unrelated = store.get("series:2").unwrap().unwrap();
    store.begin().unwrap();
    let state = store.state().unwrap();
    store
        .capture(
            &state,
            "queued-before-parent-was-known",
            &[trakkin_mappings_source::WorkRequest {
                root: "episode:99".into(),
                descriptor: TaskDescriptor {
                    binding: trakkin_mappings_source::ParentBinding {
                        resolve_parent: true,
                        ..Default::default()
                    },
                    stage: Some(json!({"stage":"update","fingerprint":"fixture",
                        "deletion":{"record":{"recordId":99,"methodInt":3},"parent":null}})),
                    ..TaskDescriptor::default()
                },
            }],
        )
        .unwrap();
    store
        .remember_parent_hints(&[("episode:99".into(), "series:1".into())])
        .unwrap();
    store.finish().unwrap();

    let (endpoint, handle) = server(vec![
        reply("/login", json!({"data":{"token":"fixture"}})),
        reply(
            "/updates?",
            json!({"status":"success","data":[],"links":{"next":null}}),
        ),
        missing_record("/episodes/99/extended"),
        reply(
            "/series/1/extended?short=true",
            json!({"status":"success","data":series_fixture(1,"official",json!([]))}),
        ),
        reply(
            "/series/1/episodes/official?page=0",
            ordered_fixture(1, json!([])),
        ),
    ]);
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, &domains, &endpoint).unwrap();
    let run = sync(
        &mut provider,
        &mut store,
        SyncOptions::default(),
        100001,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();
    assert!(run.report.complete);
    assert!(!run.report.verification_pending);
    assert_eq!(store.verification().unwrap().requested, 0);
    let deleted = store.get("episode:99").unwrap().unwrap();
    assert!(deleted.deleted);
    assert_eq!(deleted.metadata["parent"], "series:1");
    assert!(store.parents(&["episode:99".into()]).unwrap().is_empty());
    assert!(deleted.metadata["parent_unresolved"].is_null());
    let unchanged = store.get("series:2").unwrap().unwrap();
    assert_eq!(unrelated.metadata, unchanged.metadata);
}

#[test]
fn series_only_maintenance_uses_acquisition_hints_for_season_deletions() {
    let database = Database::start();
    let mut store =
        PostgresStore::connect(database.url.as_str(), "com.thetvdb", &["series"]).unwrap();
    seed_two_series(&mut store);
    assert_eq!(
        store.parent_hints(&["season:20".into()]).unwrap()["season:20"],
        "series:1"
    );
    let untouched = store.get("series:2").unwrap().unwrap();
    let (endpoint, handle) = server(vec![
        reply("/login", json!({"data":{"token":"fixture"}})),
        reply(
            "/updates?",
            json!({"status":"success","data":[{"recordType":"seasons","recordId":20,"methodInt":3}],"links":{"next":null}}),
        ),
        missing_record("/seasons/20"),
        reply(
            "/series/1/extended?short=true",
            json!({"status":"success","data":series_fixture(1,"official",json!([]))}),
        ),
        reply(
            "/series/1/episodes/official?page=0",
            ordered_fixture(1, json!([])),
        ),
    ]);
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, &["series"], &endpoint).unwrap();
    let run = sync(
        &mut provider,
        &mut store,
        SyncOptions::default(),
        100001,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();
    assert!(run.report.complete);
    assert_eq!(run.report.requests, 4);
    assert_eq!(store.verification().unwrap().requested, 0);
    assert_eq!(
        store.get("series:1").unwrap().unwrap().payload["series"]["seasons"],
        json!([])
    );
    let retained = store.get("series:2").unwrap().unwrap();
    assert_eq!(retained.payload, untouched.payload);
    assert_eq!(retained.metadata, untouched.metadata);
}

#[test]
fn maintenance_materializes_current_movies_after_multiple_events_for_the_same_record() {
    for reversed in [false, true] {
        let database = Database::start();
        let mut store =
            PostgresStore::connect(database.url.as_str(), "com.thetvdb", &["movie"]).unwrap();
        store.begin().unwrap();
        store
            .commit(trakkin_mappings_source::storage::Commit {
                state: &json!({"version":1,"watermark":100000}),
                batch: &trakkin_mappings_source::storage::Batch {
                    updates: (1..=2)
                        .map(|id| {
                            (
                                format!("movie:{id}"),
                                trakkin_mappings_source::storage::Update::record(
                                    &json!({"id":id,"name":"Before"}),
                                    json!({}),
                                )
                                .unwrap(),
                            )
                        })
                        .collect(),
                },
                seen: &[],
                run_id: "seed",
            })
            .unwrap();
        let mut updates = vec![
            json!({"recordType":"movies","recordId":1,"methodInt":3,"timeStamp":130000}),
            json!({"recordType":"movies","recordId":1,"methodInt":2,"timeStamp":150000}),
            json!({"recordType":"movies","recordId":2,"methodInt":2,"timeStamp":140000}),
            json!({"recordType":"movies","recordId":2,"methodInt":3,"timeStamp":160000}),
        ];
        if reversed {
            updates.reverse();
        }
        let (endpoint, handle) = server(vec![
            reply("/login", json!({"data":{"token":"fixture"}})),
            reply(
                "/updates?since=96400&page=0&type=movies",
                json!({"status":"success","data":updates,"links":{"next":null}}),
            ),
            reply(
                "/movies/1/extended?short=true",
                json!({"status":"success","data":{"id":1,"name":"Current"}}),
            ),
            missing_record("/movies/2/extended?short=true"),
        ]);
        let mut provider =
            Tvdb::with_fixture_endpoint("fixture".into(), None, &["movie"], &endpoint).unwrap();
        let run = sync(
            &mut provider,
            &mut store,
            SyncOptions::default(),
            200000,
            |_, _| {},
        )
        .unwrap();
        handle.join().unwrap();
        assert!(run.report.complete);
        assert_eq!(run.report.requests, 3);
        let current = store.get("movie:1").unwrap().unwrap();
        assert_eq!(current.payload, json!({"id":1,"name":"Current"}));
        let deleted = store.get("movie:2").unwrap().unwrap();
        assert!(deleted.deleted);
        assert_eq!(deleted.payload["methodInt"], 3);
        assert_eq!(deleted.payload["timeStamp"], 160000);
    }
}

#[test]
fn maintenance_uses_current_records_when_older_deletions_arrive_on_later_pages() {
    for final_page in [1, 32] {
        let database = Database::start();
        let mut store =
            PostgresStore::connect(database.url.as_str(), "com.thetvdb", &["movie"]).unwrap();
        let mut routes = vec![
            ("/login".to_owned(), json!({"data":{"token":"fixture"}})),
            (
                "/movies?page=0".to_owned(),
                json!({"status":"success","data":[{"id":1}],"links":{"next":null}}),
            ),
            (
                "/movies/1/extended?short=true".to_owned(),
                json!({"status":"success","data":{"id":1,"name":"Current"}}),
            ),
        ];
        for page in 0..=final_page {
            let data = if page == 0 {
                json!([{"recordType":"movies","recordId":1,"methodInt":2,"timeStamp":160000}])
            } else if page == final_page {
                json!([{"recordType":"movies","recordId":1,"methodInt":3,"timeStamp":150000}])
            } else {
                json!([])
            };
            let next = (page < final_page).then(|| format!("?page={}", page + 1));
            routes.push((
                format!("/updates?since=96400&page={page}&type=movies"),
                json!({"status":"success","data":data,"links":{"next":next}}),
            ));
        }
        let (endpoint, finish, handle) = routed_fixture(
            routes
                .iter()
                .map(|(path, body)| (path.as_str(), body.clone()))
                .collect(),
        );
        let mut provider =
            Tvdb::with_fixture_endpoint("fixture".into(), None, &["movie"], &endpoint).unwrap();
        sync(
            &mut provider,
            &mut store,
            SyncOptions::default(),
            100000,
            |_, _| {},
        )
        .unwrap();
        let result = sync(
            &mut provider,
            &mut store,
            SyncOptions::default(),
            200000,
            |_, _| {},
        );
        finish.send(()).unwrap();
        let requests = handle.join().unwrap();
        let run = result.unwrap();
        assert!(run.report.complete);
        assert_eq!(
            requests
                .iter()
                .filter(|path| **path == "/movies/1/extended?short=true")
                .count(),
            if final_page == 32 { 3 } else { 2 }
        );
        let current = store.get("movie:1").unwrap().unwrap();
        assert_eq!(current.payload, json!({"id":1,"name":"Current"}));
    }
}

#[test]
fn confirmed_child_deletions_refresh_stored_and_event_parents() {
    let database = Database::start();
    let mut store =
        PostgresStore::connect(database.url.as_str(), "com.thetvdb", &["series"]).unwrap();
    seed_two_series(&mut store);
    let (endpoint, handle) = server(vec![
        reply("/login", json!({"data":{"token":"fixture"}})),
        reply(
            "/updates?since=96400&page=0",
            json!({"status":"success","data":[
                {"recordType":"episodes","recordId":10,"seriesId":2,"methodInt":3}
            ],"links":{"next":null}}),
        ),
        missing_record("/episodes/10/extended"),
        reply(
            "/series/1/extended?short=true",
            json!({"status":"success","data":series_fixture(1,"official",json!([]))}),
        ),
        reply(
            "/series/2/extended?short=true",
            json!({"status":"success","data":series_fixture(2,"official",json!([{"id":40,"number":1,"type":{"id":1,"type":"official"}}]))}),
        ),
        reply(
            "/series/1/episodes/official?page=0",
            ordered_fixture(1, json!([])),
        ),
        reply(
            "/series/2/episodes/official?page=0",
            ordered_fixture(
                2,
                json!([{"id":30,"seriesId":2,"seasonNumber":1,"number":1}]),
            ),
        ),
    ]);
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, &["series"], &endpoint).unwrap();
    let run = sync(
        &mut provider,
        &mut store,
        SyncOptions::default(),
        100001,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();
    assert!(run.report.complete);
    assert_eq!(run.report.requests, 6);
    assert_eq!(
        store.parent_hints(&["episode:10".into()]).unwrap()["episode:10"],
        "series:1"
    );
    assert_eq!(store.verification().unwrap().requested, 0);
    assert_eq!(
        store.get("series:1").unwrap().unwrap().payload["episode_orders"]["official"],
        json!([])
    );
    assert_eq!(
        store.get("series:2").unwrap().unwrap().payload["episode_orders"]["official"][0]["id"],
        30
    );
}
