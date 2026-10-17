use serde_json::json;
use trakkin_mappings_source::{
    SyncOptions,
    storage::PostgresStore,
    sync,
    testing::{Database, reply, server},
};

use super::fixtures::{missing_record, routed_fixture};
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
    let record = store.get("episode:10").unwrap().unwrap();
    assert!(record.deleted);
    assert_eq!(record.metadata["parent"], "series:1");
    assert!(store.parents(&["episode:10".into()]).unwrap().is_empty());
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
