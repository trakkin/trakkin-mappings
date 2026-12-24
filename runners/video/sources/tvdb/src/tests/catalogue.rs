use serde_json::{Value, json};
use trakkin_mappings_source::{
    AcquisitionRequest, Mode, Source, SyncOptions, TaskRequest, status,
    storage::PostgresStore,
    sync,
    testing::{self, Database, reply, server},
};

use super::fixtures::{ordered_fixture, run_order_fixture, series_fixture};
use crate::Tvdb;

#[test]
fn full_sync_saves_every_domain_and_page_and_retries_a_failed_record_in_the_next_sync() {
    let database = Database::start();
    let domains = ["movie", "episode"];
    let options = SyncOptions::default();
    let (endpoint, handle) = server(vec![
        reply("/login", json!({"data":{"token":"fixture"}})),
        reply(
            "/movies?page=0",
            json!({"status":"success","data":[{"id":1}],"links":{"next":null}}),
        ),
        reply(
            "/episodes?page=0",
            json!({"status":"success","data":[{"id":10}],"links":{"next":"?page=1"}}),
        ),
        reply(
            "/episodes?page=1",
            json!({"status":"success","data":[{"id":11},{"id":12}],"links":{"next":null}}),
        ),
        reply(
            "/movies/1/extended",
            json!({"status":"success","data":{"id":1}}),
        ),
        reply(
            "/episodes/10/extended",
            json!({"status":"success","data":{"id":10}}),
        ),
        reply(
            "/episodes/11/extended",
            json!({"status":"success","data":{"id":11}}),
        ),
        reply("/episodes/12/extended", json!({"status":"failure"})),
    ]);
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, &domains, &endpoint).unwrap();
    let mut store = PostgresStore::connect(database.url.as_str(), "com.thetvdb", &domains).unwrap();
    let first = sync(&mut provider, &mut store, options, 100, |_, _| {}).unwrap();
    handle.join().unwrap();
    assert_eq!(first.mode, Mode::Full);
    assert_eq!(
        first.report.failures,
        [("episode:12".into(), "TVDB fetch was not successful".into())].into()
    );
    assert_eq!(first.report.discovered, 4);
    assert_eq!(first.report.fetched, 3);
    assert_eq!(store.inspect("", 10, false).unwrap().len(), 3);
    drop(provider);
    drop(store);

    let (endpoint, handle) = server(vec![
        reply("/login", json!({"data":{"token":"fixture"}})),
        reply(
            "/updates?",
            json!({"status":"success","data":[],"links":{"next":null}}),
        ),
        reply(
            "/episodes/12/extended",
            json!({"status":"success","data":{"id":12}}),
        ),
    ]);
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, &domains, &endpoint).unwrap();
    let mut store = PostgresStore::connect(database.url.as_str(), "com.thetvdb", &domains).unwrap();
    let summary = sync(&mut provider, &mut store, options, 200, |_, _| {}).unwrap();
    handle.join().unwrap();
    assert_eq!(summary.mode, Mode::Incremental);
    assert!(summary.report.complete);
    assert!(summary.report.failures.is_empty());
    assert_eq!(summary.report.fetched, 1);
    assert_eq!(summary.report.changed, 1);
    assert_eq!(store.inspect("", 10, false).unwrap().len(), 4);
    let scope = status(&mut store).unwrap().scopes.remove(0);
    assert_eq!(scope.watermark, Some(200));
    assert!(scope.active.is_none());
}

#[test]
fn multi_domain_catalogues_skip_unselected_endpoints() {
    let (endpoint, handle) = server(vec![
        reply("/login", json!({"data":{"token":"fixture"}})),
        reply(
            "/movies?page=0",
            json!({"status":"success","data":[{"id":1}],"links":{"next":null}}),
        ),
        reply(
            "/episodes?page=0",
            json!({"status":"success","data":[{"id":2}],"links":{"next":null}}),
        ),
    ]);
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, &["movie", "episode"], &endpoint)
            .unwrap();
    let movies = provider
        .discover(Mode::Full, None, &Value::Null, 100)
        .unwrap();
    let episodes = provider
        .discover(Mode::Full, None, &movies.next.unwrap(), 100)
        .unwrap();
    assert_eq!(movies.changes[0].key(), "movie:1");
    assert_eq!(episodes.changes[0].key(), "episode:2");
    assert!(episodes.next.is_none());
    handle.join().unwrap();
}

#[test]
fn child_catalogues_acquire_native_records_and_preserve_deletions() {
    for (domain, path) in [("season", "seasons"), ("episode", "episodes")] {
        let (endpoint, handle) = server(vec![
            reply("/login", json!({"data":{"token":"fixture"}})),
            reply(
                "page=0",
                json!({"status":"success","data":[{"id":12}],"links":{"next":"?page=1"}}),
            ),
            reply(
                "page=1",
                json!({"status":"success","data":[],"links":{"next":null}}),
            ),
            reply(
                if domain == "season" {
                    "/seasons/12 "
                } else {
                    "/episodes/12/extended"
                },
                json!({"status":"success","data":{"id":12,"seriesId":1,"number":0}}),
            ),
            reply(
                if domain == "season" {
                    "type=seasons"
                } else {
                    "type=episodes"
                },
                json!({"status":"success","data":[{"recordType":path,"recordId":12,"methodInt":3}],"links":{"next":null}}),
            ),
        ]);
        let mut provider =
            Tvdb::with_fixture_endpoint("fixture".into(), None, &[domain], &endpoint).unwrap();
        let page = provider
            .discover(Mode::Full, None, &Value::Null, 0)
            .unwrap();
        assert_eq!(page.changes[0].key(), format!("{domain}:12"));
        assert!(
            provider
                .discover(Mode::Full, None, &page.next.unwrap(), 0)
                .unwrap()
                .next
                .is_none()
        );
        assert_eq!(
            testing::fetch(&mut provider, &format!("{domain}:12"))
                .unwrap()
                .unwrap()["seriesId"],
            1
        );
        let page = provider
            .discover(Mode::Incremental, Some(100000), &Value::Null, 200000)
            .unwrap();
        assert_eq!(page.changes[0].key(), format!("{domain}:12"));
        handle.join().unwrap();
    }
}

#[test]
fn preserves_merges_and_follows_next_page_without_following_its_host() {
    let (endpoint, handle) = server(vec![
        reply("/login", json!({"data":{"token":"fixture"}})),
        reply(
            "/updates?since=196400&page=0",
            json!({"status":"success","data":[{"recordType":"series","recordId":1,"methodInt":3,"mergeToId":2,"mergeToType":"series"}],"links":{"next":"https://untrusted.example/updates?page=1"}}),
        ),
        reply(
            "/updates?since=196400&page=1",
            json!({"status":"success","data":[],"links":{"next":null}}),
        ),
    ]);
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, Tvdb::DOMAINS, &endpoint).unwrap();
    let page = provider
        .discover(Mode::Incremental, Some(200000), &Value::Null, 300000)
        .unwrap();
    assert!(page.changes[0].key() == "series:1");
    let stage = page.changes[0].task().unwrap().stage.as_ref().unwrap();
    assert_eq!(stage["stage"], "update");
    assert_eq!(stage["deletion"]["record"]["mergeToId"], 2);
    assert!(page.changes[1].key() == "series:2");
    let end = provider
        .discover(Mode::Incremental, Some(200000), &page.next.unwrap(), 300000)
        .unwrap();
    assert!(end.next.is_none());
    handle.join().unwrap();
}

#[test]
fn season_catalogue_payloads_preserve_embedded_nulls_through_full_sync() {
    let database = Database::start();
    let season = json!({
        "id":20,"seriesId":1,"number":0,"name":"Special\u{0000}Season",
        "type":{"id":1,"type":"official","name":"Aired Order"},
        "aliases":[{"name":"日本語 \u{1f3ac}\u{0000}"}],
        "literal":"\\u0000"
    });
    let (endpoint, handle) = server(vec![
        reply("/login", json!({"data":{"token":"fixture"}})),
        reply(
            "/seasons?page=0",
            json!({"status":"success","data":[season.clone()],"links":{"next":null}}),
        ),
    ]);
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, &["season"], &endpoint).unwrap();
    let mut store =
        PostgresStore::connect(database.url.as_str(), provider.source(), &["season"]).unwrap();
    let result = sync(
        &mut provider,
        &mut store,
        SyncOptions::default(),
        100,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();
    assert!(result.report.complete);
    assert_eq!(result.report.changed, 1);
    assert_eq!(result.report.requests, 1);
    assert_eq!(provider.request_counter().unwrap().used(), 2);
    assert_eq!(store.get("season:20").unwrap().unwrap().payload, season);
    assert_eq!(store.validate().unwrap(), 1);
}

#[test]
fn catalogue_season_records_and_parent_hints_survive_later_discovery_pages() {
    let season = json!({
        "id":20,"seriesId":1,"number":0,"name":"Specials",
        "type":{"id":1,"type":"official","name":"Aired Order"},
        "lastUpdated":"2026-01-01 00:00:00",
        "nameTranslations":[],"overviewTranslations":[]
    });
    let episode =
        json!({"id":12,"seriesId":1,"number":1,"remoteIds":[{"id":"tt123","sourceName":"IMDB"}]});
    let (endpoint, handle) = server(vec![
        reply("/login", json!({"data":{"token":"fixture"}})),
        reply(
            "/seasons?page=0",
            json!({"status":"success","data":[season.clone()],"links":{"next":null}}),
        ),
        reply(
            "/episodes?page=0",
            json!({"status":"success","data":[{"id":12,"seriesId":1}],"links":{"next":null}}),
        ),
        reply(
            "/episodes/12/extended",
            json!({"status":"success","data":episode.clone()}),
        ),
    ]);
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, &["season", "episode"], &endpoint)
            .unwrap();
    let page = provider
        .discover(Mode::Full, None, &Value::Null, 100)
        .unwrap();
    let season_task = TaskRequest {
        key: "season:20".into(),
        descriptor: page.changes[0].task().unwrap().clone(),
    };
    assert_eq!(season_task.descriptor.parent.as_deref(), Some("series:1"));
    let page = provider
        .discover(Mode::Full, None, &page.next.unwrap(), 100)
        .unwrap();
    assert_eq!(
        page.changes[0].task().unwrap().parent.as_deref(),
        Some("series:1")
    );
    let episode_task = TaskRequest {
        key: "episode:12".into(),
        descriptor: page.changes[0].task().unwrap().clone(),
    };
    let acquired = provider
        .acquire(&[
            AcquisitionRequest::new("season:20", season_task),
            AcquisitionRequest::new("episode:12", episode_task),
        ])
        .unwrap();
    let season_result = acquired[0].as_ref().unwrap();
    let episode_result = acquired[1].as_ref().unwrap();
    assert_eq!(season_result.records[0].value, Some(season));
    assert_eq!(episode_result.records[0].value, Some(episode));
    assert_eq!(
        season_result.parents,
        [("season:20".into(), "series:1".into())]
    );
    assert_eq!(
        episode_result.parents,
        [("episode:12".into(), "series:1".into())]
    );
    assert_eq!(provider.request_counter().unwrap().used(), 4);
    handle.join().unwrap();
}

#[test]
fn bootstrap_verifies_a_child_that_is_missing_from_the_parent_order() {
    let database = Database::start();
    let domains = &["series", "episode"];
    let mut store = PostgresStore::connect(database.url.as_str(), "com.thetvdb", domains).unwrap();
    let season = json!({"id":20,"seriesId":1,"number":1,"type":{"id":1,"type":"official"}});
    let series = series_fixture(1, "official", json!([season]));
    let ordered = json!([{"id":10,"seriesId":1,"seasonNumber":1,"number":1}]);
    let episode = json!({"id":11,"seriesId":1,"seasonNumber":1,"number":2,"seasons":[season],"remoteIds":[{"id":"tt1234"}]});
    let report = run_order_fixture(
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
                ordered_fixture(1, ordered.clone()),
            ),
            reply(
                "/episodes?page=0",
                json!({"status":"success","data":[{"id":11,"seriesId":1}],"links":{"next":null}}),
            ),
            reply(
                "/episodes/11/extended",
                json!({"status":"success","data":episode}),
            ),
            reply(
                "/series/1/extended?short=true",
                json!({"status":"success","data":series}),
            ),
            reply(
                "/series/1/episodes/official?page=0",
                ordered_fixture(1, ordered.clone()),
            ),
        ],
    );
    assert_eq!(report.requests, 7);
    assert_eq!(store.get("episode:11").unwrap().unwrap().payload, episode);
    assert_eq!(
        store.get("series:1").unwrap().unwrap().payload["episode_orders"]["official"],
        ordered
    );
}

#[test]
fn an_expired_update_baseline_rebuilds_the_current_catalogue() {
    let database = Database::start();
    let mut store =
        PostgresStore::connect(database.url.as_str(), "com.thetvdb", &["movie"]).unwrap();
    store.begin().unwrap();
    store
        .commit(trakkin_mappings_source::storage::Commit {
            state: &json!({"version":1,"watermark":100000}),
            batch: &trakkin_mappings_source::storage::Batch {
                updates: std::collections::BTreeMap::from([(
                    "movie:1".into(),
                    trakkin_mappings_source::storage::Update::record(
                        &json!({"id":1,"name":"Before"}),
                        json!({}),
                    )
                    .unwrap(),
                )]),
            },
            seen: &[],
            run_id: "seed",
        })
        .unwrap();
    let (endpoint, handle) = server(vec![
        reply("/login", json!({"data":{"token":"fixture"}})),
        reply(
            "/movies?page=0",
            json!({"status":"success","data":[{"id":1}],"links":{"next":null}}),
        ),
        reply(
            "/movies/1/extended?short=true",
            json!({"status":"success","data":{"id":1,"name":"Current"}}),
        ),
    ]);
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, &["movie"], &endpoint).unwrap();
    let now = 100000 + 90 * 86400;
    let run = sync(
        &mut provider,
        &mut store,
        SyncOptions::default(),
        now,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();
    assert!(run.report.complete);
    assert_eq!(run.mode, Mode::Full);
    assert_eq!(run.report.requests, 2);
    assert_eq!(store.state().unwrap()["watermark"], now);
    assert_eq!(
        store.get("movie:1").unwrap().unwrap().payload["name"],
        "Current"
    );
}
