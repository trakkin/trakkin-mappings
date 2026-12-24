mod contract;
mod exports;
mod fixtures;
mod maintenance;
mod runtime;

use std::{collections::BTreeMap, io::Write, net::TcpListener, thread};

use serde_json::{Value, json};
use trakkin_mappings_source::{
    AcquisitionRequest, ChangeWindow, FetchRequest, Mode, Source, SyncOptions, TaskDescriptor,
    TaskRequest, status,
    storage::{Batch, Commit, PostgresStore, Update},
    sync,
    testing::{self, Database, FetchPayloads, Reply, reply, server},
};

use crate::Tmdb;
use fixtures::export;

fn options() -> SyncOptions {
    SyncOptions::default()
}

fn hierarchy(seasons: Value) -> String {
    let mut seasons: Vec<_> = seasons
        .as_array()
        .unwrap()
        .iter()
        .map(|season| {
            json!({"id":season["id"],"season_number":season["season_number"],"episode_count":season["episode_count"]})
        })
        .collect();
    seasons.sort_by_key(|season| (season["season_number"].as_u64(), season["id"].as_u64()));
    trakkin_mappings_source::content_hash(
        &json!({"seasons":seasons,"number_of_seasons":null,"number_of_episodes":null}),
    )
    .unwrap()
}

fn seed(database: &Database, domains: &[&str], records: BTreeMap<String, Update>) -> PostgresStore {
    let mut store =
        PostgresStore::connect(database.url.as_str(), "org.themoviedb", domains).unwrap();
    store.begin().unwrap();
    store
        .commit(Commit {
            state: &json!({"version":1,"watermark":172800}),
            batch: &Batch { updates: records },
            seen: &[],
            run_id: "seed",
        })
        .unwrap();
    store
}

#[test]
fn crowded_change_windows_shrink_and_resume_without_skipping_dates_or_domains() {
    let (endpoint, handle) = server(vec![
        reply(
            "/movie/changes?page=1&start_date=1970-01-01&end_date=1970-01-13",
            json!({"results":[],"total_pages":1000}),
        ),
        reply(
            "/movie/changes?page=1&start_date=1970-01-01&end_date=1970-01-07",
            json!({"results":[],"total_pages":501}),
        ),
        reply(
            "/movie/changes?page=1&start_date=1970-01-01&end_date=1970-01-04",
            json!({"results":[{"id":1}],"total_pages":2}),
        ),
        reply(
            "/movie/changes?page=2&start_date=1970-01-01&end_date=1970-01-04",
            json!({"results":[{"id":2}],"total_pages":2}),
        ),
        reply(
            "/movie/changes?page=1&start_date=1970-01-05&end_date=1970-01-13",
            json!({"results":[],"total_pages":0}),
        ),
        reply(
            "/tv/changes?page=1&start_date=1970-01-01&end_date=1970-01-13",
            json!({"results":[],"total_pages":0}),
        ),
    ]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &["movie", "tv"], &endpoint, &endpoint)
            .unwrap();
    let first = provider
        .discover(Mode::Incremental, Some(0), &Value::Null, 12 * 86400)
        .unwrap();
    assert!(first.changes[0].key() == "movie:1");
    let cursor = first.next.unwrap();
    assert_eq!(cursor, json!({"kind":0,"page":2,"start":0,"end":3*86400}));
    drop(provider);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &["movie", "tv"], &endpoint, &endpoint)
            .unwrap();
    let second = provider
        .discover(Mode::Incremental, Some(0), &cursor, 12 * 86400)
        .unwrap();
    assert!(second.changes[0].key() == "movie:2");
    assert_eq!(
        second.changes[0].task().unwrap().requirements.windows,
        [ChangeWindow {
            from: Some(0),
            until: 3 * 86400
        }]
        .into()
    );
    let next = provider
        .discover(
            Mode::Incremental,
            Some(0),
            &second.next.unwrap(),
            12 * 86400,
        )
        .unwrap();
    assert_eq!(next.next, json!({"kind":1,"page":1,"start":0}).into());
    assert!(
        provider
            .discover(Mode::Incremental, Some(0), &next.next.unwrap(), 12 * 86400)
            .unwrap()
            .next
            .is_none()
    );
    handle.join().unwrap();
}

#[test]
fn single_day_windows_advance_to_the_following_day() {
    let (endpoint, handle) = server(vec![
        reply(
            "start_date=1970-01-01&end_date=1970-01-03",
            json!({"results":[],"total_pages":501}),
        ),
        reply(
            "start_date=1970-01-01&end_date=1970-01-02",
            json!({"results":[],"total_pages":501}),
        ),
        reply(
            "start_date=1970-01-01&end_date=1970-01-01",
            json!({"results":[{"id":1}],"total_pages":2}),
        ),
        reply(
            "page=2&start_date=1970-01-01&end_date=1970-01-01",
            json!({"results":[{"id":2}],"total_pages":2}),
        ),
        reply(
            "start_date=1970-01-02&end_date=1970-01-03",
            json!({"results":[],"total_pages":0}),
        ),
    ]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &["movie"], &endpoint, &endpoint).unwrap();
    let first = provider
        .discover(Mode::Incremental, Some(0), &Value::Null, 2 * 86400)
        .unwrap();
    assert_eq!(
        first.next,
        Some(json!({"kind":0,"page":2,"start":0,"end":0}))
    );
    let second = provider
        .discover(Mode::Incremental, Some(0), &first.next.unwrap(), 2 * 86400)
        .unwrap();
    assert_eq!(second.next, Some(json!({"kind":0,"page":1,"start":86400})));
    assert!(
        provider
            .discover(Mode::Incremental, Some(0), &second.next.unwrap(), 2 * 86400)
            .unwrap()
            .next
            .is_none()
    );
    handle.join().unwrap();
}

#[test]
fn tv_changes_stop_at_the_last_accessible_page_and_only_report_actual_gaps() {
    let (endpoint, handle) = server(vec![
        reply(
            "/tv/changes?page=1&",
            json!({"results":[{"id":1}],"total_pages":501}),
        ),
        reply(
            "/tv/changes?page=500&",
            json!({"results":[{"id":2}],"total_pages":501}),
        ),
        reply(
            "/tv/changes?page=500&",
            json!({"results":[{"id":3}],"total_pages":500}),
        ),
    ]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &["tv"], &endpoint, &endpoint).unwrap();
    let mut discover = |cursor: &Value| {
        provider
            .discover(Mode::Incremental, Some(0), cursor, 0)
            .unwrap()
    };
    let first = discover(&json!({"kind":1,"page":1,"start":0,"end":0}));
    assert_eq!(first.changes[0].key(), "tv:1");
    assert!(first.feed_gap.is_none());
    let mut cursor = first.next.unwrap();
    assert_eq!(cursor["page"], 2);
    cursor["page"] = json!(500);
    let capped = discover(&cursor);
    assert_eq!(capped.changes[0].key(), "tv:2");
    assert!(capped.next.is_none());
    assert!(capped.feed_gap.unwrap().contains("500 of 501"));
    let exact = discover(&cursor);
    assert_eq!(exact.changes[0].key(), "tv:3");
    assert!(exact.next.is_none());
    assert!(exact.feed_gap.is_none());
    handle.join().unwrap();
}

#[test]
fn catalogue_includes_all_four_exports_without_acquiring_hierarchies() {
    let (endpoint, handle) = server(vec![
        export("movie_ids_01_02_1970", &[1]),
        export("adult_movie_ids_01_02_1970", &[3]),
        export("tv_series_ids_01_02_1970", &[2]),
        export("adult_tv_series_ids_01_02_1970", &[4]),
    ]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), Tmdb::DOMAINS, &endpoint, &endpoint)
            .unwrap();
    let database = Database::start();
    let mut store =
        PostgresStore::connect(database.url.as_str(), "org.themoviedb", Tmdb::DOMAINS).unwrap();
    store.begin().unwrap();
    let mut inventory = store.run_inventory("exports").unwrap();
    let mut cursor = Value::Null;
    let mut keys = Vec::new();
    loop {
        let page = provider
            .inventory_discovery()
            .unwrap()
            .discover_inventory(
                trakkin_mappings_source::inventory::InventoryDiscoveryRequest {
                    mode: Mode::Full,
                    watermark: None,
                    cursor: &cursor,
                    until: 172800,
                },
                &mut inventory,
            )
            .unwrap();
        keys.extend(page.changes.iter().map(|change| change.key().to_owned()));
        if let Some(next) = page.next {
            cursor = next;
        } else {
            break;
        }
    }
    assert_eq!(keys, ["movie:1", "movie:3", "tv:2", "tv:4"]);
    handle.join().unwrap();
}

#[test]
fn full_bootstrap_persists_export_discovery_before_hierarchy_acquisition() {
    let database = Database::start();
    let domains = ["tv", "season"];
    let (endpoint, handle) = server(vec![
        export("tv_series_ids_01_02_1970", &[1]),
        export("adult_tv_series_ids_01_02_1970", &[1]),
        reply(
            "/tv/1?",
            json!({"id":1,"seasons":[{"id":10,"season_number":0}]}),
        ),
        Reply {
            status: 401,
            ..reply("/tv/1/season/0?", Value::Null)
        },
    ]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &domains, &endpoint, &endpoint).unwrap();
    let mut store =
        PostgresStore::connect(database.url.as_str(), "org.themoviedb", &domains).unwrap();
    let mut reports = Vec::new();
    let error = sync(&mut provider, &mut store, options(), 172800, |_, report| {
        reports.push(report.clone())
    })
    .unwrap_err();
    handle.join().unwrap();
    assert!(error.to_string().contains("HTTP 401"));
    let first = status(&mut store).unwrap().scopes.remove(0).active.unwrap();
    assert_eq!(first.mode, Mode::Full);
    assert!(first.report.feed_complete);
    assert!(!first.report.complete);
    assert!(
        reports
            .iter()
            .any(|report| report.requests == 2 && report.pending_work == 1)
    );
    assert!(store.get("tv:1").unwrap().is_none());
    drop(store);
    let (endpoint, handle) = server(vec![reply(
        "/tv/1/season/0?",
        json!({"id":10,"season_number":0,"episodes":[]}),
    )]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &domains, &endpoint, &endpoint).unwrap();
    let mut store =
        PostgresStore::connect(database.url.as_str(), "org.themoviedb", &domains).unwrap();
    let last = sync(&mut provider, &mut store, options(), 345600, |_, _| {}).unwrap();
    handle.join().unwrap();
    assert!(last.report.complete);
    assert_eq!(last.report.requests, 5);
    assert_eq!(last.id, first.id);
    assert_eq!(last.started_at, 172800);
    assert_eq!(store.state().unwrap()["watermark"], 172800);
    assert_eq!(
        store.get("season:10").unwrap().unwrap().metadata["address"],
        "season:1/0"
    );
}

#[test]
fn full_sync_records_a_listed_season_tmdb_does_not_serve_as_absent() {
    let database = Database::start();
    let domains = ["tv", "season"];
    let (endpoint, handle) = server(vec![
        export("tv_series_ids_01_02_1970", &[1]),
        export("adult_tv_series_ids_01_02_1970", &[1]),
        reply(
            "/tv/1?",
            json!({"id":1,"seasons":[
                {"id":10,"season_number":1,"episode_count":1},
                {"id":20,"season_number":2,"episode_count":1}]}),
        ),
        reply(
            "/tv/1/season/1?",
            json!({"id":10,"season_number":1,"episodes":[{"id":100,"season_number":1,"episode_number":1,"show_id":1}]}),
        ),
        Reply {
            status: 404,
            ..reply("/tv/1/season/2?", Value::Null)
        },
    ]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &domains, &endpoint, &endpoint).unwrap();
    let mut store =
        PostgresStore::connect(database.url.as_str(), "org.themoviedb", &domains).unwrap();
    let result = sync(&mut provider, &mut store, options(), 172800, |_, _| {}).unwrap();
    handle.join().unwrap();
    assert!(result.report.complete);
    assert_eq!(store.pending_work().unwrap(), 0);
    assert!(!store.get("tv:1").unwrap().unwrap().deleted);
    assert!(!store.get("season:10").unwrap().unwrap().deleted);
    let absent = store.get("season:20").unwrap().unwrap();
    assert!(absent.deleted);
    assert_eq!(absent.metadata["parent"], "tv:1");
    assert_eq!(absent.metadata["address"], "season:1/2");
}

#[test]
fn child_failure_resumes_without_reacquiring_successful_ancestors() {
    let database = Database::start();
    let domains = ["tv", "season", "episode"];
    let mut store = seed(&database, &domains, BTreeMap::new());
    let (endpoint, handle) = server(vec![
        reply(
            "/tv/changes?page=1",
            json!({"results":[{"id":1}],"total_pages":1}),
        ),
        reply(
            "/tv/1?",
            json!({"id":1,"seasons":[{"id":10,"season_number":0}]}),
        ),
        reply(
            "/tv/1/season/0?",
            json!({"id":10,"season_number":0,"episodes":[{"id":100,"season_number":0,"episode_number":0,"show_id":1}]}),
        ),
        reply(
            "/tv/1/season/0/episode/0?",
            json!({"id":100,"season_number":8,"episode_number":0}),
        ),
        export("/tv_series_ids_01_03_1970.json.gz", &[1]),
        export("/adult_tv_series_ids_01_03_1970.json.gz", &[1]),
    ]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &domains, &endpoint, &endpoint).unwrap();
    let report = sync(&mut provider, &mut store, options(), 259200, |_, _| {})
        .unwrap()
        .report;
    handle.join().unwrap();
    assert!(report.complete);
    assert!(report.failures["tv:1"].contains("different episode"));
    assert!(store.inspect("", 10, false).unwrap().is_empty());
    assert_eq!(store.state().unwrap()["watermark"], 259200);
    assert_eq!(status(&mut store).unwrap().scopes[0].pending_work, 1);
    drop(store);
    let (endpoint, handle) = server(vec![
        reply("/tv/changes", json!({"results":[],"total_pages":1})),
        reply(
            "/tv/1/season/0/episode/0?",
            json!({"id":100,"season_number":0,"episode_number":0,"external_ids":{"tvdb_id":12}}),
        ),
        export("/tv_series_ids_01_04_1970.json.gz", &[1]),
        export("/adult_tv_series_ids_01_04_1970.json.gz", &[1]),
    ]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &domains, &endpoint, &endpoint).unwrap();
    let mut store =
        PostgresStore::connect(database.url.as_str(), "org.themoviedb", &domains).unwrap();
    let result = sync(&mut provider, &mut store, options(), 345600, |_, _| {}).unwrap();
    handle.join().unwrap();
    assert!(result.report.complete);
    assert_eq!(store.inspect("", 10, false).unwrap().len(), 3);
    assert_eq!(
        store.get("episode:100").unwrap().unwrap().payload["external_ids"]["tvdb_id"],
        12
    );
}

#[test]
fn metadata_only_existing_show_changes_skip_hierarchy_and_strip_transport_logs() {
    let database = Database::start();
    let domains = ["tv", "season", "episode"];
    let mut store = seed(
        &database,
        &domains,
        BTreeMap::from([
            (
                "tv:1".into(),
                Update::record(
                    &json!({"id":1,"name":"Old","seasons":[{"id":10,"season_number":1}]}),
                    json!({"hierarchy":hierarchy(json!([{"id":10,"season_number":1}]))}),
                )
                .unwrap(),
            ),
            (
                "episode:100".into(),
                Update::record(&json!({"id":100}), json!({"parent":"tv:1"})).unwrap(),
            ),
        ]),
    );
    let (endpoint, handle) = server(vec![
        reply("/tv/changes", json!({"results":[{"id":1}],"total_pages":1})),
        reply(
            "append_to_response=external_ids%2Calternative_titles%2Ctranslations%2Cchanges&start_date=1970-01-03&end_date=1970-01-04",
            json!({"id":1,"name":"New","seasons":[{"id":10,"season_number":1}],"changes":{"changes":[{"key":"name"}]}}),
        ),
        export("/tv_series_ids_01_03_1970.json.gz", &[1]),
        export("/adult_tv_series_ids_01_03_1970.json.gz", &[1]),
    ]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &domains, &endpoint, &endpoint).unwrap();
    let result = sync(&mut provider, &mut store, options(), 259200, |_, _| {}).unwrap();
    handle.join().unwrap();
    assert_eq!(result.report.requests, 4);
    assert!(result.report.complete);
    let show = store.get("tv:1").unwrap().unwrap();
    assert_eq!(show.payload["name"], "New");
    assert!(show.payload.get("changes").is_none());
    assert!(!store.get("episode:100").unwrap().unwrap().deleted);
}

#[test]
fn new_unknown_empty_long_window_and_forced_changes_remain_conservative() {
    for (known, force, until, changes, previous) in [
        (
            false,
            false,
            259200,
            json!([{"key":"name"}]),
            Some(json!([{"id":10,"season_number":1}])),
        ),
        (
            true,
            false,
            259200,
            json!([]),
            Some(json!([{"id":10,"season_number":1}])),
        ),
        (
            true,
            false,
            259200,
            json!([{"key":"future_field"}]),
            Some(json!([{"id":10,"season_number":1}])),
        ),
        (
            true,
            true,
            259200,
            json!([{"key":"name"}]),
            Some(json!([{"id":10,"season_number":1}])),
        ),
        (
            true,
            false,
            30 * 86400,
            json!([{"key":"name"}]),
            Some(json!([{"id":10,"season_number":1}])),
        ),
        (true, false, 259200, json!([{"key":"name"}]), None),
        (
            true,
            false,
            259200,
            json!([{"key":"name"}]),
            Some(json!([])),
        ),
    ] {
        let (endpoint, handle) = server(vec![reply(
            "/tv/1?",
            json!({"id":1,"seasons":[{"id":10,"season_number":1}],"changes":{"changes":changes}}),
        )]);
        let mut provider =
            Tmdb::with_fixture_endpoints("fixture".into(), &["tv", "season"], &endpoint, &endpoint)
                .unwrap();
        let result = provider
            .acquire(&[AcquisitionRequest {
                stored: known.then(|| json!({})),
                ..AcquisitionRequest::new(
                    "tv:1",
                    TaskRequest {
                        key: "tv:1".into(),
                        descriptor: TaskDescriptor {
                            requirements: trakkin_mappings_source::AcquisitionRequirements {
                                intents: force
                                    .then_some(trakkin_mappings_source::AcquisitionIntent::Full)
                                    .into_iter()
                                    .collect(),
                                windows: [ChangeWindow {
                                    from: Some(86400),
                                    until,
                                }]
                                .into(),
                                ..Default::default()
                            },
                            metadata: [("hierarchy".into(), json!(previous.map(hierarchy)))]
                                .into_iter()
                                .collect(),
                            ..TaskDescriptor::default()
                        },
                    },
                )
            }])
            .unwrap()
            .remove(0)
            .unwrap();
        assert!(result.reconcile);
        assert_eq!(result.tasks.len(), 1);
        handle.join().unwrap();
    }
}

#[test]
fn incomplete_hierarchies_do_not_delete_previous_members() {
    let database = Database::start();
    let domains = ["tv", "season", "episode"];
    let mut store = seed(
        &database,
        &domains,
        BTreeMap::from([
            (
                "tv:1".into(),
                Update::record(
                    &json!({"id":1,"seasons":[{"id":10,"season_number":1}]}),
                    json!({}),
                )
                .unwrap(),
            ),
            (
                "episode:100".into(),
                Update::record(&json!({"id":100}), json!({"parent":"tv:1"})).unwrap(),
            ),
        ]),
    );
    let (endpoint, handle) = server(vec![
        reply("/tv/changes", json!({"results":[{"id":1}],"total_pages":1})),
        reply(
            "/tv/1?",
            json!({"id":1,"seasons":[{"id":10,"season_number":1}]}),
        ),
        reply(
            "/tv/1/season/1?",
            json!({"id":999,"season_number":1,"episodes":[]}),
        ),
        export("/tv_series_ids_01_03_1970.json.gz", &[1]),
        export("/adult_tv_series_ids_01_03_1970.json.gz", &[1]),
    ]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &domains, &endpoint, &endpoint).unwrap();
    let report = sync(&mut provider, &mut store, options(), 259200, |_, _| {})
        .unwrap()
        .report;
    handle.join().unwrap();
    assert!(report.failures["tv:1"].contains("no longer at season:1/1"));
    assert!(!store.get("episode:100").unwrap().unwrap().deleted);
    let (endpoint, handle) = server(vec![
        reply("/tv/changes", json!({"results":[],"total_pages":1})),
        reply(
            "/tv/1?",
            json!({"id":1,"seasons":[{"id":10,"season_number":1}]}),
        ),
        reply(
            "/tv/1/season/1?",
            json!({"id":10,"season_number":1,"episodes":[]}),
        ),
        export("/tv_series_ids_01_04_1970.json.gz", &[1]),
        export("/adult_tv_series_ids_01_04_1970.json.gz", &[1]),
    ]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &domains, &endpoint, &endpoint).unwrap();
    assert!(
        sync(&mut provider, &mut store, options(), 345600, |_, _| {})
            .unwrap()
            .report
            .complete
    );
    handle.join().unwrap();
    assert!(store.get("episode:100").unwrap().unwrap().deleted);
    assert_eq!(
        store.get("episode:100").unwrap().unwrap().metadata["parent"],
        "tv:1"
    );
}

#[test]
fn full_syncs_keep_the_previous_members_of_a_failed_show() {
    let database = Database::start();
    let domains = ["tv", "season", "episode"];
    let member = |id: u64| Update::record(&json!({"id":id}), json!({"parent":"tv:1"})).unwrap();
    let mut store = seed(
        &database,
        &domains,
        BTreeMap::from([
            (
                "tv:1".into(),
                Update::record(&json!({"id":1}), json!({})).unwrap(),
            ),
            ("season:10".into(), member(10)),
            ("episode:100".into(), member(100)),
            (
                "episode:200".into(),
                Update::record(&json!({"id":200}), json!({"parent":"tv:2"})).unwrap(),
            ),
        ]),
    );
    let (endpoint, handle) = server(vec![
        export("/tv_series_ids_01_03_1970.json.gz", &[1]),
        export("/adult_tv_series_ids_01_03_1970.json.gz", &[1]),
        reply(
            "/tv/1?",
            json!({"id":1,"seasons":[{"id":10,"season_number":1}]}),
        ),
        reply(
            "/tv/1/season/1?",
            json!({"id":999,"season_number":1,"episodes":[]}),
        ),
    ]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &domains, &endpoint, &endpoint).unwrap();
    let options = SyncOptions {
        full: true,
        ..options()
    };
    let run = sync(&mut provider, &mut store, options, 259200, |_, _| {}).unwrap();
    handle.join().unwrap();
    assert_eq!(run.mode, Mode::Full);
    assert!(run.report.failures.contains_key("tv:1"));
    for key in ["tv:1", "season:10", "episode:100"] {
        assert!(!store.get(key).unwrap().unwrap().deleted, "{key}");
    }
    assert!(store.get("episode:200").unwrap().unwrap().deleted);
}

#[test]
fn seasons_renumbered_after_the_show_was_listed_restart_from_a_fresh_listing() {
    let database = Database::start();
    let domains = ["tv", "season", "episode"];
    let mut store = seed(
        &database,
        &domains,
        BTreeMap::from([(
            "episode:200".into(),
            Update::record(&json!({"id":200}), json!({"parent":"tv:1"})).unwrap(),
        )]),
    );
    let mut run = |replies, now| {
        let (endpoint, handle) = server(replies);
        let mut provider =
            Tmdb::with_fixture_endpoints("fixture".into(), &domains, &endpoint, &endpoint).unwrap();
        let run = sync(&mut provider, &mut store, options(), now, |_, _| {}).unwrap();
        handle.join().unwrap();
        run.report
    };
    let failed = run(
        vec![
            reply("/tv/changes", json!({"results":[{"id":1}],"total_pages":1})),
            reply(
                "/tv/1?",
                json!({"id":1,"seasons":[
                    {"id":10,"season_number":1},
                    {"id":20,"season_number":2},
                    {"id":30,"season_number":3}]}),
            ),
            reply(
                "/tv/1/season/1?",
                json!({"id":10,"season_number":1,"episodes":[]}),
            ),
            reply(
                "/tv/1/season/2?",
                json!({"id":30,"season_number":2,"episodes":[]}),
            ),
            reply(
                "/tv/1/season/3?",
                json!({"id":40,"season_number":3,"episodes":[]}),
            ),
            export("/tv_series_ids_01_03_1970.json.gz", &[1]),
            export("/adult_tv_series_ids_01_03_1970.json.gz", &[1]),
        ],
        259200,
    );
    assert!(failed.complete);
    assert!(failed.failures["tv:1"].contains("is no longer at season:1/"));
    let recovered = run(
        vec![
            reply("/tv/changes", json!({"results":[],"total_pages":1})),
            reply(
                "/tv/1?",
                json!({"id":1,"seasons":[
                    {"id":10,"season_number":1},
                    {"id":30,"season_number":2}]}),
            ),
            reply(
                "/tv/1/season/1?",
                json!({"id":10,"season_number":1,"episodes":[]}),
            ),
            reply(
                "/tv/1/season/2?",
                json!({"id":30,"season_number":2,"episodes":[]}),
            ),
            export("/tv_series_ids_01_04_1970.json.gz", &[1]),
            export("/adult_tv_series_ids_01_04_1970.json.gz", &[1]),
        ],
        345600,
    );
    assert!(recovered.failures.is_empty());
    assert_eq!(store.pending_work().unwrap(), 0);
    assert_eq!(
        store.get("season:30").unwrap().unwrap().metadata["address"],
        "season:1/2"
    );
    assert!(store.get("season:20").unwrap().is_none());
    assert!(store.get("episode:200").unwrap().unwrap().deleted);
}

fn episode_listing(season: u64, ids: &[u64]) -> Vec<Value> {
    ids.iter()
        .enumerate()
        .map(|(index, id)| {
            json!({
                "id":id,"season_number":season,"show_id":1,"episode_number":index + 1,
                "name":format!("Episode {}", index + 1),"air_date":null,"overview":"Plot",
            })
        })
        .collect()
}

fn episode_append(
    seasons: &Value,
    season: u64,
    listing: &[Value],
    from: usize,
    count: usize,
) -> Value {
    let path = format!("season/{season}");
    let mut response = json!({"id":1,"seasons":seasons});
    response[&path] = json!({"season_number":season,"episodes":listing});
    for record in listing.iter().skip(from - 1).take(count) {
        let route = format!("{path}/episode/{}", record["episode_number"]);
        let mut detail = record.clone();
        detail.as_object_mut().unwrap().remove("id");
        detail.as_object_mut().unwrap().remove("show_id");
        response[format!("{route}/external_ids")] =
            json!({"imdb_id":null,"tvdb_id":123,"wikidata_id":"Q5"});
        response[route] = detail;
    }
    response
}

#[test]
fn selective_episode_batches_only_use_routes_in_the_verified_season() {
    let seasons = json!([{"id":10,"season_number":1}]);
    let listing = episode_listing(1, &[101, 102, 103, 104]);
    let mut appended = episode_append(&seasons, 1, &listing, 1, 2);
    appended
        .as_object_mut()
        .unwrap()
        .remove("season/1/episode/2/external_ids");
    let (endpoint, handle) = server(vec![
        reply(
            "/tv/1/season/1?",
            json!({"id":10,"season_number":1,"episodes":listing}),
        ),
        reply(
            "/tv/season/10/changes?",
            json!({"changes":[{"key":"episode","items":[
                {"action":"updated","value":{"episode_id":101,"episode_number":1}},
                {"action":"updated","value":{"episode_id":102,"episode_number":2}}
            ]}]}),
        ),
        reply(
            "append_to_response=season%2F1%2Cseason%2F1%2Fepisode%2F1%2Fexternal_ids%2C",
            appended,
        ),
    ]);
    let mut provider = Tmdb::with_fixture_endpoints(
        "fixture".into(),
        &["tv", "season", "episode"],
        &endpoint,
        &endpoint,
    )
    .unwrap();
    let mut descriptor = trakkin_mappings_source::TaskDescriptor {
        stage: Some(json!({"stage":"season","show":1,"number":1,"id":10,"partial":true})),
        parent: Some("tv:1".into()),
        ..Default::default()
    };
    descriptor.requirements.windows.insert(ChangeWindow {
        from: Some(0),
        until: 172800,
    });
    let mut request = AcquisitionRequest::new(
        "tv:1",
        trakkin_mappings_source::TaskRequest {
            key: "season:10".into(),
            descriptor,
        },
    );
    let signatures: BTreeMap<_, _> = listing[..3]
        .iter()
        .map(|record| {
            (
                record["id"].to_string(),
                trakkin_mappings_source::content_hash(record).unwrap(),
            )
        })
        .collect();
    request.stored =
        Some(json!({"parent":"tv:1","address":"season:1/1","episode_listing_v1":signatures}));
    request.members = Some((101..=103).map(|id| format!("episode:{id}")).collect());
    let plan = provider.acquire(&[request]).unwrap().remove(0).unwrap();
    assert_eq!(plan.part.unwrap()["reused"], json!([103]));
    assert_eq!(plan.tasks.len(), 2);
    let new = plan
        .tasks
        .iter()
        .find(|task| task.key == "@episode:1:1:4")
        .unwrap();
    assert_eq!(
        provider.acquisition_record_key(new).as_deref(),
        Some("episode:104")
    );
    let batch = plan
        .tasks
        .into_iter()
        .find(|task| task.key.starts_with("@episode-batch:"))
        .unwrap();
    let acquired = provider
        .acquire(&[AcquisitionRequest::new("tv:1", batch)])
        .unwrap()
        .remove(0)
        .unwrap();
    assert_eq!(acquired.records[0].key, "episode:101");
    assert_eq!(acquired.tasks.len(), 1);
    let retry = &acquired.tasks[0];
    assert_eq!(
        provider.acquisition_record_key(retry).as_deref(),
        Some("episode:102")
    );
    assert!(
        retry
            .descriptor
            .requirements
            .intents
            .contains(&trakkin_mappings_source::AcquisitionIntent::ExternalIdentifiers)
    );
    handle.join().unwrap();
}

#[test]
fn full_season_batches_restore_native_records_and_fall_back_only_for_invalid_slots() {
    let database = Database::start();
    let domains = ["tv", "season", "episode"];
    let mut store = seed(&database, &domains, BTreeMap::new());
    let seasons = json!([{"id":10,"season_number":1}]);
    let listing = episode_listing(1, &(101..=120).collect::<Vec<_>>());
    let mut first = episode_append(&seasons, 1, &listing, 1, 9);
    first
        .as_object_mut()
        .unwrap()
        .remove("season/1/episode/2/external_ids");
    first["season/1/episode/3"]["id"] = json!(3000);
    let (endpoint, handle) = server(vec![
        reply("/tv/changes", json!({"results":[{"id":1}],"total_pages":1})),
        reply(
            "append_to_response=external_ids%2Calternative_titles%2Ctranslations%2Cchanges",
            json!({"id":1,"seasons":seasons}),
        ),
        reply(
            "/tv/1/season/1?",
            json!({"id":10,"season_number":1,"episodes":listing}),
        ),
        reply(
            "append_to_response=season%2F1%2Cseason%2F1%2Fepisode%2F1%2Fexternal_ids%2C",
            first,
        ),
        reply(
            "append_to_response=season%2F1%2Cseason%2F1%2Fepisode%2F10%2Fexternal_ids%2C",
            episode_append(&seasons, 1, &listing, 10, 9),
        ),
        reply(
            "append_to_response=season%2F1%2Cseason%2F1%2Fepisode%2F19%2Fexternal_ids%2C",
            episode_append(&seasons, 1, &listing, 19, 2),
        ),
        reply(
            "/tv/1/season/1/episode/2?",
            json!({"id":102,"season_number":1,"episode_number":2,"external_ids":{"tvdb_id":555}}),
        ),
        reply(
            "/tv/1/season/1/episode/3?",
            json!({"id":103,"season_number":1,"episode_number":3,"external_ids":{"tvdb_id":666}}),
        ),
    ]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &domains, &endpoint, &endpoint).unwrap();
    let run = sync(&mut provider, &mut store, options(), 172801, |_, _| {}).unwrap();
    handle.join().unwrap();
    assert_eq!(run.report.requests, 8);
    assert_eq!(run.report.request_endpoints["GET /tv/{id}"], 4);
    assert_eq!(run.report.request_reasons["change_feed"], 1);
    assert_eq!(run.report.request_reasons["acquisition"], 7);
    assert_eq!(
        run.report.request_endpoints["GET /tv/{id}/season/{number}/episode/{number}"],
        2
    );
    assert_eq!(
        run.report.request_endpoints.values().sum::<u64>(),
        run.report.requests
    );
    let season = store.get("season:10").unwrap().unwrap().payload;
    let members = season["episodes"].as_array().unwrap();
    assert_eq!(members.len(), 20);
    assert_eq!(members, &listing);
    assert_eq!(
        store.get("episode:102").unwrap().unwrap().payload["external_ids"]["tvdb_id"],
        555
    );
    assert_eq!(
        store.get("episode:103").unwrap().unwrap().payload["external_ids"]["tvdb_id"],
        666
    );
    assert_eq!(
        store.get("episode:120").unwrap().unwrap().payload["external_ids"]["wikidata_id"],
        "Q5"
    );
    let episode = store.get("episode:101").unwrap().unwrap();
    assert_eq!(episode.payload["id"], 101);
    assert_eq!(episode.payload["external_ids"]["tvdb_id"], 123);
    assert_eq!(episode.metadata["address"], "episode:1/1/1");
    assert!(store.get("episode:3000").unwrap().is_none());
}

#[test]
fn growing_season_materializes_only_changed_new_or_unresolved_episodes_and_resumes() {
    let database = Database::start();
    let domains = ["tv", "season", "episode"];
    let mut store = seed(&database, &domains, BTreeMap::new());
    let seasons = json!([{"id":10,"season_number":1,"episode_count":10}]);
    let mut show = json!({"id":1,"number_of_seasons":1,"number_of_episodes":10,"seasons":seasons});
    let original = episode_listing(1, &(101..=110).collect::<Vec<_>>());
    let (endpoint, handle) = server(vec![
        reply("/tv/changes", json!({"results":[{"id":1}],"total_pages":1})),
        reply(
            "append_to_response=external_ids%2Calternative_titles%2Ctranslations%2Cchanges",
            show.clone(),
        ),
        reply(
            "/tv/1/season/1?",
            json!({"id":10,"season_number":1,"episodes":original}),
        ),
        reply(
            "append_to_response=season%2F1%2C",
            episode_append(&seasons, 1, &original, 1, 9),
        ),
        reply("/tv/1/season/1/episode/10?", original[9].clone()),
    ]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &domains, &endpoint, &endpoint).unwrap();
    sync(&mut provider, &mut store, options(), 172801, |_, _| {}).unwrap();
    handle.join().unwrap();
    let untouched = store.get("episode:102").unwrap().unwrap().revision;
    let previous_season = store.get("season:10").unwrap().unwrap();

    show["number_of_episodes"] = json!(11);
    show["seasons"][0]["episode_count"] = json!(11);
    show["changes"] = json!({"changes":[
        {"key":"season","items":[{"action":"updated","value":{"season_id":10,"season_number":1}}]},
        {"key":"episode","items":[{"action":"updated","value":{"episode_id":103}}]},
    ]});
    let mut current = episode_listing(1, &(101..=111).collect::<Vec<_>>());
    current[3]["name"] = json!("New listing title");
    let enriched = |number: usize| {
        let mut episode = current[number - 1].clone();
        episode["external_ids"] = json!({"imdb_id":null,"tvdb_id":456});
        episode
    };
    let mut append = episode_append(&seasons, 1, &current, 1, 10);
    for number in [1, 3, 4, 10] {
        append[format!("season/1/episode/{number}/external_ids")] =
            enriched(number)["external_ids"].clone();
    }
    let (endpoint, handle) = server(vec![
        reply("/tv/changes", json!({"results":[{"id":1}],"total_pages":1})),
        reply("/tv/1?", show),
        reply(
            "/tv/1/season/1?",
            json!({"id":10,"season_number":1,"episodes":current}),
        ),
        reply(
            "/tv/season/10/changes?start_date=1970-01-03&end_date=1970-01-03",
            json!({"changes":[{"key":"episode","items":[
                {"action":"updated","value":{"episode_id":101,"episode_number":1}},
                {"action":"created","value":{"episode_id":111,"episode_number":11}},
            ]}]}),
        ),
        reply(
            "append_to_response=season%2F1%2Cseason%2F1%2Fepisode%2F1%2Fexternal_ids",
            append,
        ),
        reply("/tv/1/season/1/episode/11?", current[10].clone()),
    ]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &domains, &endpoint, &endpoint).unwrap();
    let report = sync(&mut provider, &mut store, options(), 172802, |_, _| {})
        .unwrap()
        .report;
    handle.join().unwrap();
    assert!(report.failures["tv:1"].contains("Incomplete TMDB episode external IDs"));
    assert_eq!(
        store.get("season:10").unwrap().unwrap().revision,
        previous_season.revision
    );
    assert!(store.get("episode:111").unwrap().is_none());

    let (endpoint, handle) = server(vec![
        reply("/tv/changes", json!({"results":[],"total_pages":1})),
        reply("/tv/1/season/1/episode/11?", enriched(11)),
    ]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &domains, &endpoint, &endpoint).unwrap();
    let report = sync(&mut provider, &mut store, options(), 172803, |_, _| {})
        .unwrap()
        .report;
    handle.join().unwrap();
    assert_eq!(report.requests, 2);
    let episode = store.get("episode:102").unwrap().unwrap();
    assert_eq!(episode.revision, untouched);
    assert_eq!(episode.payload["external_ids"]["wikidata_id"], "Q5");
    let season = store.get("season:10").unwrap().unwrap();
    assert_eq!(season.payload["episodes"].as_array().unwrap().len(), 11);
    assert_eq!(
        season.payload["episodes"][1],
        previous_season.payload["episodes"][1]
    );
    assert_eq!(season.payload["episodes"][3]["name"], "New listing title");
    for number in [1, 3, 4, 10, 11] {
        assert_eq!(
            store
                .get(&format!("episode:{}", 100 + number))
                .unwrap()
                .unwrap()
                .payload["external_ids"]["tvdb_id"],
            456
        );
    }
}

#[test]
fn batched_episode_conflicts_across_seasons_use_authoritative_routes() {
    let database = Database::start();
    let domains = ["tv", "season", "episode"];
    let mut store = seed(&database, &domains, BTreeMap::new());
    let seasons = json!([{"id":10,"season_number":1},{"id":20,"season_number":2}]);
    let first = episode_listing(1, &[100, 102]);
    let second = episode_listing(2, &[100, 202]);
    let (endpoint, handle) = server(vec![
        reply("/tv/changes", json!({"results":[{"id":1}],"total_pages":1})),
        reply(
            "append_to_response=external_ids%2Calternative_titles%2Ctranslations%2Cchanges",
            json!({"id":1,"seasons":seasons}),
        ),
        reply(
            "/tv/1/season/1?",
            json!({"id":10,"season_number":1,"episodes":first}),
        ),
        reply(
            "/tv/1/season/2?",
            json!({"id":20,"season_number":2,"episodes":second}),
        ),
        reply(
            "append_to_response=season%2F1%2C",
            episode_append(&seasons, 1, &first, 1, 2),
        ),
        reply(
            "append_to_response=season%2F2%2C",
            episode_append(&seasons, 2, &second, 1, 2),
        ),
        reply(
            "/tv/1/season/1/episode/1?",
            json!({"id":101,"season_number":1,"episode_number":1}),
        ),
        reply(
            "/tv/1/season/2/episode/1?",
            json!({"id":100,"season_number":2,"episode_number":1}),
        ),
    ]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &domains, &endpoint, &endpoint).unwrap();
    sync(&mut provider, &mut store, options(), 172801, |_, _| {}).unwrap();
    handle.join().unwrap();
    assert_eq!(
        store.get("episode:100").unwrap().unwrap().metadata["address"],
        "episode:1/2/1"
    );
    assert_eq!(
        store.get("season:10").unwrap().unwrap().payload["episodes"][0]["id"],
        101
    );
    assert_eq!(
        store.get("season:20").unwrap().unwrap().payload["episodes"][0]["id"],
        100
    );
}

#[test]
fn stale_duplicate_episode_ids_use_independent_address_tasks() {
    let database = Database::start();
    let domains = ["episode"];
    let mut store = seed(&database, &domains, BTreeMap::new());
    let (endpoint, handle) = server(vec![
        reply("/tv/changes", json!({"results":[{"id":1}],"total_pages":1})),
        reply(
            "/tv/1?",
            json!({"id":1,"seasons":[{"id":10,"season_number":1},{"id":20,"season_number":2}]}),
        ),
        reply(
            "/tv/1/season/1?",
            json!({"id":10,"season_number":1,"episodes":[{"id":100,"episode_number":1,"season_number":1,"show_id":1}]}),
        ),
        reply(
            "/tv/1/season/1/episode/1?",
            json!({"id":101,"episode_number":1,"season_number":1}),
        ),
        reply(
            "/tv/1/season/2?",
            json!({"id":20,"season_number":2,"episodes":[{"id":100,"episode_number":1,"season_number":2,"show_id":1}]}),
        ),
        reply(
            "/tv/1/season/2/episode/1?",
            json!({"id":100,"episode_number":1,"season_number":2}),
        ),
    ]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &domains, &endpoint, &endpoint).unwrap();
    assert!(
        sync(&mut provider, &mut store, options(), 259200, |_, _| {})
            .unwrap()
            .report
            .complete
    );
    handle.join().unwrap();
    assert_eq!(
        store.get("episode:100").unwrap().unwrap().metadata["address"],
        "episode:1/2/1"
    );
    assert_eq!(
        store.get("episode:101").unwrap().unwrap().metadata["address"],
        "episode:1/1/1"
    );
}

#[test]
fn parent_moves_survive_stale_address_absence_in_either_parent_order() {
    for new in [1, 2] {
        let old = 3 - new;
        let database = Database::start();
        let domains = ["episode"];
        let mut store = seed(
            &database,
            &domains,
            BTreeMap::from([(
                "episode:100".into(),
                Update::record(
                    &json!({"id":100}),
                    json!({"parent":format!("tv:{old}"),"address":format!("episode:{old}/1/1")}),
                )
                .unwrap(),
            )]),
        );
        let mut replies = vec![reply(
            "/tv/changes",
            json!({"results":[{"id":1},{"id":2}],"total_pages":1}),
        )];
        for show in [1, 2] {
            let season = show * 10;
            replies.extend([
                reply(if show==1 {"/tv/1?"} else {"/tv/2?"},json!({"id":show,"seasons":[{"id":season,"season_number":1}]})),
                reply(if show==1 {"/tv/1/season/1?"} else {"/tv/2/season/1?"},json!({"id":season,"season_number":1,"episodes":[{"id":100,"episode_number":1,"season_number":1,"show_id":show}]})),
                Reply { status:if show==new {200} else {404},..reply(if show==1 {"/tv/1/season/1/episode/1?"} else {"/tv/2/season/1/episode/1?"},json!({"id":100,"episode_number":1,"season_number":1})) },
            ]);
        }
        let (endpoint, handle) = server(replies);
        let mut provider =
            Tmdb::with_fixture_endpoints("fixture".into(), &domains, &endpoint, &endpoint).unwrap();
        assert!(
            sync(&mut provider, &mut store, options(), 259200, |_, _| {})
                .unwrap()
                .report
                .complete
        );
        handle.join().unwrap();
        let episode = store.get("episode:100").unwrap().unwrap();
        assert!(!episode.deleted);
        assert_eq!(episode.metadata["parent"], format!("tv:{new}"));
        let keys = ["episode:100".into()];
        assert_eq!(
            store.parents(&keys).unwrap()["episode:100"],
            format!("tv:{new}")
        );
        assert!(store.parent_hints(&keys).unwrap().is_empty());
        assert_eq!(episode.metadata["address"], format!("episode:{new}/1/1"));
    }
}

#[test]
fn full_absence_reconciliation_tombstones_orphans_without_refetching_stale_addresses() {
    let database = Database::start();
    let domains = ["tv", "season", "episode", "episode_group"];
    let mut store = seed(
        &database,
        &domains,
        BTreeMap::from([(
            "episode:100".into(),
            Update::record(
                &json!({"id":100}),
                json!({"parent":"tv:99","address":"episode:99/1/1"}),
            )
            .unwrap(),
        )]),
    );
    let (endpoint, handle) = server(vec![
        export("tv_series_ids_01_02_1970", &[1]),
        export("adult_tv_series_ids_01_02_1970", &[1]),
        reply(
            "/tv/1?",
            json!({"id":1,"seasons":[],"episode_groups":{"results":[]}}),
        ),
    ]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &domains, &endpoint, &endpoint).unwrap();
    let result = sync(
        &mut provider,
        &mut store,
        SyncOptions {
            full: true,
            ..options()
        },
        172800,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();
    assert!(result.report.complete);
    let record = store.get("episode:100").unwrap().unwrap();
    assert!(record.deleted);
    assert_eq!(record.metadata["parent"], "tv:99");
    assert!(store.parents(&["episode:100".into()]).unwrap().is_empty());
}

#[test]
fn episode_detail_identity_wins_over_stale_listings_and_missing_details_tombstone() {
    for (status, body, expected) in [
        (
            200,
            json!({"id":101,"season_number":1,"episode_number":0}),
            "episode:101",
        ),
        (404, Value::Null, "episode:100"),
    ] {
        let (endpoint, handle) = server(vec![Reply {
            status,
            expected: "/tv/1/season/1/episode/0?",
            body: serde_json::to_vec(&body).unwrap(),
        }]);
        let mut provider =
            Tmdb::with_fixture_endpoints("fixture".into(), &["episode"], &endpoint, &endpoint)
                .unwrap();
        let piece = provider
            .acquire(&[AcquisitionRequest::new(
                "tv:1",
                TaskRequest {
                    key: "episode:100".into(),
                    descriptor: TaskDescriptor {
                        parent: Some("tv:1".into()),
                        stage: Some(json!({"stage":"episode","show":1,"season":1,"number":0,
                            "season_id":10,"id":100,"partial":false,"listed_parent_matches":true})),
                        ..TaskDescriptor::default()
                    },
                },
            )])
            .unwrap()
            .remove(0)
            .unwrap();
        assert_eq!(piece.records[0].key, expected);
        assert_eq!(piece.records[0].value.is_none(), status == 404);
        assert_eq!(
            piece.records[0].descriptor.metadata["address"],
            "episode:1/1/0"
        );
        handle.join().unwrap();
    }
}

#[test]
fn mismatched_listing_parentage_must_be_verified_by_native_identity() {
    for actual in [100, 101] {
        let (endpoint, handle) = server(vec![reply(
            "/tv/1/season/1/episode/1?",
            json!({"id":actual,"season_number":1,"episode_number":1}),
        )]);
        let mut provider =
            Tmdb::with_fixture_endpoints("fixture".into(), &["episode"], &endpoint, &endpoint)
                .unwrap();
        let result = provider
            .acquire(&[AcquisitionRequest::new(
                "tv:1",
                TaskRequest {
                    key: "episode:100".into(),
                    descriptor: TaskDescriptor {
                        stage: Some(json!({"stage":"episode","show":1,"season":1,"number":1,
                            "season_id":10,"id":100,"partial":false,"listed_parent_matches":false})),
                        ..TaskDescriptor::default()
                    },
                },
            )])
            .unwrap()
            .remove(0);
        if actual == 100 {
            assert!(result.is_ok());
        } else {
            assert!(result.unwrap_err().to_string().contains("episode:1/1/1"));
        }
        handle.join().unwrap();
    }
}

#[test]
fn episode_groups_preserve_nested_native_ordering() {
    let group = json!({"id":"group1","groups":[{"id":"season1","order":0,"episodes":[{"id":100,"order":0,"season_number":1,"episode_number":2}]}]});
    let (endpoint, handle) = server(vec![reply("/tv/episode_group/group1", group.clone())]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &["episode_group"], &endpoint, &endpoint)
            .unwrap();
    let result = provider
        .acquire(&[AcquisitionRequest::new(
            "tv:1",
            TaskRequest {
                key: "episode_group:group1".into(),
                descriptor: TaskDescriptor {
                    parent: Some("tv:1".into()),
                    ..TaskDescriptor::default()
                },
            },
        )])
        .unwrap()
        .remove(0)
        .unwrap();
    assert_eq!(result.records[0].value, Some(group));
    assert_eq!(result.records[0].descriptor.parent.as_deref(), Some("tv:1"));
    handle.join().unwrap();
}

#[test]
fn saved_child_addresses_cannot_overwrite_another_native_identity() {
    let (endpoint, handle) = server(vec![reply(
        "/tv/1/season/1/episode/1?",
        json!({"id":101,"season_number":1,"episode_number":1}),
    )]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &["episode"], &endpoint, &endpoint).unwrap();
    let error = provider
        .fetch_payloads(&[FetchRequest {
            key: "episode:100".into(),
            descriptor: json!({"address":"episode:1/1/1"}),
        }])
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("expected ID 100, received ID 101")
    );
    handle.join().unwrap();
}

#[test]
fn task_batches_overlap_and_keep_successful_siblings_when_one_fails() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        let (mut first, _) = listener.accept().unwrap();
        let first_request = testing::read_request(&mut first);
        let (mut second, _) = listener.accept().unwrap();
        let second_request = testing::read_request(&mut second);
        for (stream, request) in [(&mut first, first_request), (&mut second, second_request)] {
            let id = if request.contains("/movie/1?") {
                1
            } else {
                999
            };
            testing::write_reply(stream, reply("", json!({"id":id})), "0");
        }
    });
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &["movie"], &endpoint, &endpoint).unwrap();
    let results = provider
        .acquire(&["movie:1", "movie:2"].map(|key| {
            AcquisitionRequest::new(
                key,
                TaskRequest {
                    key: key.into(),
                    descriptor: TaskDescriptor::default(),
                },
            )
        }))
        .unwrap();
    assert!(results[0].is_ok());
    assert!(results[1].is_err());
    handle.join().unwrap();
}

#[test]
fn retries_are_bounded_and_counted_without_tombstoning() {
    let (endpoint, handle) = server(
        (0..6)
            .map(|_| Reply {
                status: 429,
                body: vec![],
                expected: "/movie/1",
            })
            .collect(),
    );
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &["movie"], &endpoint, &endpoint).unwrap();
    let requests = provider.request_counter().unwrap();
    let error = testing::fetch(&mut provider, "movie:1").unwrap_err();
    assert!(error.to_string().contains("retry budget exhausted"));
    assert_eq!(requests.used(), 6);
    handle.join().unwrap();
}

#[test]
fn interrupted_detail_bodies_are_retried_before_returning_records() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        for attempt in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            assert!(testing::read_request(&mut stream).contains("/tv/1/season/0/episode/0?"));
            if attempt == 0 {
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: 1000\r\nConnection: close\r\n\r\n{{"
                )
                .unwrap();
            } else {
                testing::write_reply(
                    &mut stream,
                    reply("", json!({"id":100,"season_number":0,"episode_number":0})),
                    "0",
                );
            }
        }
    });
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &["episode"], &endpoint, &endpoint).unwrap();
    assert_eq!(
        provider
            .fetch_payloads(&[FetchRequest {
                key: "episode:100".into(),
                descriptor: json!({"address":"episode:1/0/0"})
            }])
            .unwrap()[0]
            .as_ref()
            .unwrap()["id"],
        100
    );
    handle.join().unwrap();
}

#[test]
fn compact_season_and_episode_details_preserve_native_mapping_fields() {
    let episode = json!({
        "id":100,"season_number":1,"episode_number":1,"name":"Pilot",
        "air_date":"2020-01-01","external_ids":{"tvdb_id":801,"imdb_id":"tt123"}
    });
    for (key, address, path, expected) in [
        (
            "episode:100",
            "episode:1/1/1",
            "/tv/1/season/1/episode/1?",
            episode.clone(),
        ),
        (
            "season:10",
            "season:1/1",
            "/tv/1/season/1?",
            json!({"id":10,"season_number":1,"episodes":[episode],"external_ids":{"tvdb_id":80}}),
        ),
    ] {
        let mut response = expected.clone();
        response["crew"] = json!([{"id":900,"name":"Director"}]);
        response["guest_stars"] = json!([{"id":901,"name":"Guest"}]);
        if let Some(episodes) = response.get_mut("episodes").and_then(Value::as_array_mut) {
            episodes[0]["crew"] = json!([{"id":902,"name":"Writer"}]);
            episodes[0]["guest_stars"] = json!([{"id":903,"name":"Guest"}]);
        }
        let (endpoint, handle) = server(vec![reply(path, response)]);
        let mut provider = Tmdb::with_fixture_endpoints(
            "fixture".into(),
            &[key.split_once(':').unwrap().0],
            &endpoint,
            &endpoint,
        )
        .unwrap();
        let fetched = provider
            .fetch_payloads(&[FetchRequest {
                key: key.into(),
                descriptor: json!({"address":address}),
            }])
            .unwrap();
        handle.join().unwrap();
        assert_eq!(fetched, [Some(expected)]);
    }
}

#[test]
fn authentication_errors_are_not_deletions_and_authoritative_absence_is() {
    let (endpoint, handle) = server(vec![
        Reply {
            status: 401,
            body: vec![],
            expected: "/movie/1",
        },
        Reply {
            status: 404,
            body: vec![],
            expected: "/movie/2",
        },
    ]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &["movie"], &endpoint, &endpoint).unwrap();
    assert!(testing::fetch(&mut provider, "movie:1").is_err());
    assert!(testing::fetch(&mut provider, "movie:2").unwrap().is_none());
    handle.join().unwrap();
}
