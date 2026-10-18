use serde_json::{Value, json};
use trakkin_mappings_source::{
    AcquisitionRequest, Discovered, Mode, Source, SyncOptions, TaskRequest, status,
    storage::PostgresStore,
    sync,
    testing::{Database, reply, server},
};

use super::fixtures::{
    ordered_fixture, routed_fixture, run_order_fixture, seed_two_series, series_fixture,
};
use crate::Tvdb;

#[test]
fn season_type_events_queue_verification_without_scanning_the_catalogue() {
    let database = Database::start();
    let mut store =
        PostgresStore::connect(database.url.as_str(), "com.thetvdb", &["series"]).unwrap();
    store.begin().unwrap();
    store
        .commit(trakkin_mappings_source::storage::Commit {
            state: &json!({"version":1,"watermark":100000}),
            batch: &Default::default(),
            seen: &[],
            run_id: "seed",
        })
        .unwrap();
    let (endpoint, handle) = server(vec![
        reply("/login", json!({"data":{"token":"fixture"}})),
        reply(
            "/updates?since=96400&page=0",
            json!({"status":"success","data":[{"recordType":"seasontypes","recordId":1,"methodInt":2}],"links":{"next":null}}),
        ),
    ]);
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, &["series"], &endpoint).unwrap();
    let error = sync(
        &mut provider,
        &mut store,
        SyncOptions::default(),
        200000,
        |_, _| {},
    )
    .unwrap_err();
    handle.join().unwrap();
    assert!(
        error
            .to_string()
            .contains("Cannot verify an empty catalogue")
    );
    let run = status(&mut store).unwrap().scopes.remove(0).active.unwrap();
    assert!(run.report.feed_complete);
    assert!(run.report.verification_pending);
    assert_eq!(run.report.requests, 1);
    assert_eq!(store.state().unwrap()["watermark"], 200000);
    assert_eq!(
        status(&mut store).unwrap().scopes[0]
            .verification
            .reason
            .as_ref()
            .unwrap()
            .split(':')
            .next(),
        Some("season-types")
    );
}

#[test]
fn repeated_global_events_do_not_reopen_repairs_and_empty_inventory_cannot_verify_them() {
    let database = Database::start();
    let mut store =
        PostgresStore::connect(database.url.as_str(), "com.thetvdb", &["series"]).unwrap();
    store.begin().unwrap();
    store
        .commit(trakkin_mappings_source::storage::Commit {
            state: &json!({"version":1,"watermark":100000}),
            batch: &Default::default(),
            seen: &[],
            run_id: "seed",
        })
        .unwrap();
    let mut requested = 0;
    for now in [200000, 300000] {
        let mut replies = vec![
            reply("/login", json!({"data":{"token":"fixture"}})),
            reply(
                "/updates?",
                json!({"status":"success","data":[{"recordType":"seasontypes","recordId":1,"methodInt":2,"timeStamp":123}],"links":{"next":null}}),
            ),
        ];
        if now != 200000 {
            replies.pop();
        }
        let (endpoint, handle) = server(replies);
        let mut provider =
            Tvdb::with_fixture_endpoint("fixture".into(), None, &["series"], &endpoint).unwrap();
        let error = sync(
            &mut provider,
            &mut store,
            SyncOptions::default(),
            now,
            |_, _| {},
        )
        .unwrap_err();
        handle.join().unwrap();
        assert!(
            error
                .to_string()
                .contains("Cannot verify an empty catalogue")
        );
        let verification = store.verification().unwrap();
        if requested == 0 {
            requested = verification.requested;
        }
        assert_eq!(verification.requested, requested);
        assert_eq!(verification.completed, 0);
    }
}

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
fn child_updates_defer_parent_resolution_until_acquisition() {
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
    assert!(page.changes[0].key() == "episode:12");
    assert!(page.changes[1].key() == "season:20");
    let stage = page.changes[0].task().unwrap().stage.as_ref().unwrap();
    assert_eq!(stage["stage"], "update");
    assert_eq!(stage["deletion"]["parent"], "series:1");
    handle.join().unwrap();
}

#[test]
fn season_type_changes_continue_the_feed_without_a_catalogue_sweep() {
    let (endpoint, handle) = server(vec![
        reply("/login", json!({"data":{"token":"fixture"}})),
        reply(
            "/updates?since=96400&page=0",
            json!({"status":"success","data":[{"recordType":"seasontypes","recordId":1,"methodInt":2}],"links":{"next":"?page=1"}}),
        ),
        reply(
            "/updates?since=96400&page=1",
            json!({"status":"success","data":[{"recordType":"series","recordId":3,"methodInt":3}],"links":{"next":null}}),
        ),
    ]);
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, &["series"], &endpoint).unwrap();
    let first = provider
        .discover(Mode::Incremental, Some(100000), &Value::Null, 200000)
        .unwrap();
    assert!(first.changes.is_empty());
    assert_eq!(first.repairs.len(), 1);
    assert_eq!(first.next, Some(json!({"page":1,"since":96400})));
    let last = provider
        .discover(
            Mode::Incremental,
            Some(100000),
            &first.next.unwrap(),
            200000,
        )
        .unwrap();
    assert!(last.changes[0].key() == "series:3");
    assert!(last.next.is_none());
    handle.join().unwrap();
}

#[test]
fn multi_domain_updates_coalesce_child_events_and_preserve_parent_hints() {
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
    assert!(
        page.changes
            .iter()
            .any(|change| change.key() == "episode:12")
    );
    assert_eq!(
        page.changes
            .iter()
            .filter(|change| change.key() == "season:20")
            .count(),
        1
    );
    let stage = page.changes[0].task().unwrap().stage.as_ref().unwrap();
    assert_eq!(stage["stage"], "update");
    assert_eq!(stage["deletion"]["parent"], "series:1");
    assert!(
        page.changes
            .iter()
            .find(|change| change.key() == "season:20")
            .unwrap()
            .task()
            .unwrap()
            .parent
            .is_none()
    );
    handle.join().unwrap();
}

#[test]
fn later_season_event_reopens_a_series_after_metadata_only_acquisition() {
    let database = Database::start();
    let domains = &["series"];
    let mut store = PostgresStore::connect(database.url.as_str(), "com.thetvdb", domains).unwrap();
    let season = json!({"id":20,"seriesId":1,"number":1,"type":{"id":1,"type":"official"}});
    let mut series = series_fixture(1, "official", json!([season]));
    run_order_fixture(
        &mut store,
        domains,
        100000,
        vec![
            reply(
                "/series?page=0",
                json!({"status":"success","data":[{"id":1}],"links":{"next":null}}),
            ),
            reply(
                "/series/1/extended?short=true",
                json!({"status":"success","data":series}),
            ),
            reply(
                "/series/1/episodes/official?page=0",
                ordered_fixture(
                    1,
                    json!([{"id":10,"seriesId":1,"seasonNumber":1,"number":1}]),
                ),
            ),
        ],
    );
    let mut replies: Vec<_> = (0..=32).map(|page| {
        let data = match page {
            0 => json!([{"recordType":"series","recordId":1,"methodInt":2,"timeStamp":100001}]),
            32 => json!([{"recordType":"seasons","recordId":20,"seriesId":1,"methodInt":2,"timeStamp":100002}]),
            _ => json!([]),
        };
        let next = (page < 32).then(|| format!("?page={}", page + 1));
        reply("/updates?", json!({"status":"success","data":data,"links":{"next":next}}))
    }).collect();
    series["name"] = json!("Updated series");
    replies.extend([
        reply(
            "/series/1/extended?short=true",
            json!({"status":"success","data":series}),
        ),
        reply(
            "/series/1/extended?short=true",
            json!({"status":"success","data":series}),
        ),
        reply(
            "/series/1/episodes/official?page=0",
            ordered_fixture(
                1,
                json!([{"id":10,"seriesId":1,"seasonNumber":1,"number":2}]),
            ),
        ),
    ]);
    let report = run_order_fixture(&mut store, domains, 100003, replies);
    assert_eq!(report.requests, 36);
    assert_eq!(
        store.get("series:1").unwrap().unwrap().payload["episode_orders"]["official"][0]["number"],
        2
    );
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

#[test]
fn moved_children_refresh_both_series_with_and_without_update_parent_hints() {
    for (domain, method) in [("episode", 2), ("season", 2), ("episode", 3)] {
        let database = Database::start();
        let mut store =
            PostgresStore::connect(database.url.as_str(), "com.thetvdb", &["series"]).unwrap();
        seed_two_series(&mut store);
        let update = if domain == "episode" {
            let hint = if method == 3 { 1 } else { 2 };
            json!({"recordType":"episodes","recordId":10,"seriesId":hint,"methodInt":method})
        } else {
            json!({"recordType":"seasons","recordId":20,"methodInt":2})
        };
        let seasons = if domain == "season" {
            json!([{"id":40,"number":1,"type":{"id":1,"type":"official"}},{"id":20,"number":2,"type":{"id":1,"type":"official"}}])
        } else {
            json!([{"id":40,"number":1,"type":{"id":1,"type":"official"}}])
        };
        let mut routes = vec![
            ("/login", json!({"data":{"token":"fixture"}})),
            (
                "/updates?since=96400&page=0",
                json!({"status":"success","data":[update],"links":{"next":null}}),
            ),
            (
                "/series/1/extended?short=true",
                json!({"status":"success","data":series_fixture(1,"official",json!([]))}),
            ),
            (
                "/series/2/extended?short=true",
                json!({"status":"success","data":series_fixture(2,"official",seasons)}),
            ),
            (
                "/series/1/episodes/official?page=0",
                ordered_fixture(1, json!([])),
            ),
            (
                "/series/2/episodes/official?page=0",
                ordered_fixture(
                    2,
                    json!([{"id":10,"seriesId":2,"seasonNumber":1,"number":2},{"id":30,"seriesId":2,"seasonNumber":1,"number":1}]),
                ),
            ),
        ];
        if domain == "season" {
            routes.push(("/seasons/20",json!({"status":"success","data":{"id":20,"seriesId":2,"number":2,"type":{"id":1,"type":"official"}}})));
        } else if method == 3 {
            routes.push(("/episodes/10/extended",json!({"status":"success","data":{"id":10,"seriesId":2,"seasonNumber":1,"number":2}})));
        }
        let (endpoint, finish, handle) = routed_fixture(routes);
        let mut provider =
            Tvdb::with_fixture_endpoint("fixture".into(), None, &["series"], &endpoint).unwrap();
        let result = sync(
            &mut provider,
            &mut store,
            SyncOptions::default(),
            100001,
            |_, _| {},
        );
        finish.send(()).unwrap();
        let requests = handle.join().unwrap();
        let run = result.unwrap();
        assert!(run.report.complete, "domain={domain}");
        for series in [1, 2] {
            assert_eq!(
                requests
                    .iter()
                    .filter(|path| **path == format!("/series/{series}/extended?short=true"))
                    .count(),
                1,
                "Each affected series should be acquired once: domain={domain}, requests={requests:?}"
            );
        }
        if domain == "season" {
            assert!(requests.iter().any(|path| path == "/seasons/20"));
        } else if method == 3 {
            assert!(requests.iter().any(|path| path == "/episodes/10/extended"));
        }
        let child = if domain == "episode" {
            "episode:10"
        } else {
            "season:20"
        };
        assert_eq!(
            store.parent_hints(&[child.into()]).unwrap()[child],
            "series:2"
        );
        assert!(store.parents(&[child.into()]).unwrap().is_empty());
        assert_eq!(
            store.get("series:1").unwrap().unwrap().payload["episode_orders"]["official"],
            json!([])
        );
        assert_eq!(
            store.get("series:2").unwrap().unwrap().payload["episode_orders"]["official"][0]["id"],
            10
        );
        assert_eq!(store.verification().unwrap().requested, 0);
    }
}

#[test]
fn ambiguous_child_events_acquire_the_current_parent_before_refreshing_series() {
    for (first_stamp, second_stamp, first_method) in [
        (Some(150000), Some(150000), 3),
        (None, Some(150000), 3),
        (Some(150000), None, 2),
    ] {
        let mut first =
            json!({"recordType":"episodes","recordId":10,"seriesId":1,"methodInt":first_method});
        let mut second = json!({"recordType":"episodes","recordId":10,"seriesId":2,"methodInt":2});
        if let Some(stamp) = first_stamp {
            first["timeStamp"] = json!(stamp);
        }
        if let Some(stamp) = second_stamp {
            second["timeStamp"] = json!(stamp);
        }
        let (endpoint, handle) = server(vec![
            reply("/login", json!({"data":{"token":"fixture"}})),
            reply(
                "/updates?since=96400&page=0",
                json!({"status":"success","data":[first,second],"links":{"next":null}}),
            ),
            reply(
                "/episodes/10/extended",
                json!({"status":"success","data":{"id":10,"seriesId":2,"seasonNumber":1,"number":4}}),
            ),
        ]);
        let mut provider =
            Tvdb::with_fixture_endpoint("fixture".into(), None, &["series"], &endpoint).unwrap();
        let page = provider
            .discover(Mode::Incremental, Some(100000), &Value::Null, 200000)
            .unwrap();
        assert_eq!(page.changes.len(), 1);
        assert!(page.changes[0].key() == "episode:10");
        let acquired = provider
            .acquire(&[AcquisitionRequest::new(
                "episode:10",
                TaskRequest {
                    key: "episode:10".into(),
                    descriptor: page.changes[0].task().unwrap().clone(),
                },
            )])
            .unwrap()
            .remove(0)
            .unwrap();
        assert_eq!(acquired.parents, [("episode:10".into(), "series:2".into())]);
        assert_eq!(acquired.related[0].root, "series:2");
        assert_eq!(provider.request_counter().unwrap().used(), 3);
        handle.join().unwrap();
    }
}
