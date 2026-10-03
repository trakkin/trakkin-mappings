mod exports;
mod fixtures;
mod maintenance;
mod runtime;

use std::{collections::BTreeMap, io::Write, net::TcpListener, thread};

use serde_json::{Value, json};
use trakkin_mappings_source::{
    AcquisitionRequest, FetchRequest, Mode, Source, SyncOptions, TaskDescriptor, TaskRequest,
    status,
    storage::{Batch, Commit, PostgresStore, Update},
    sync,
    testing::{self, Database, Reply, reply, server},
};

use crate::Tmdb;
use fixtures::export;

fn options() -> SyncOptions {
    SyncOptions::default()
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
        reply(
            "/tv/1/season/0?",
            json!({"id":999,"season_number":0,"episodes":[]}),
        ),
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
    assert!(error.to_string().contains("identity changed"));
    let first = status(&mut store).unwrap().scopes.remove(0).active.unwrap();
    assert_eq!(first.mode, Mode::Full);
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
fn incomplete_hierarchies_do_not_delete_previous_members() {
    let database = Database::start();
    let domains = ["tv", "season"];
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
                "season:99".into(),
                Update::record(&json!({"id":99}), json!({"parent":"tv:1"})).unwrap(),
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
    ]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &domains, &endpoint, &endpoint).unwrap();
    let error = sync(&mut provider, &mut store, options(), 259200, |_, _| {}).unwrap_err();
    handle.join().unwrap();
    assert!(error.to_string().contains("identity changed"));
    assert!(!store.get("season:99").unwrap().unwrap().deleted);
    let (endpoint, handle) = server(vec![reply(
        "/tv/1/season/1?",
        json!({"id":10,"season_number":1,"episodes":[]}),
    )]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &domains, &endpoint, &endpoint).unwrap();
    assert!(
        sync(&mut provider, &mut store, options(), 345600, |_, _| {})
            .unwrap()
            .report
            .complete
    );
    handle.join().unwrap();
    assert!(store.get("season:99").unwrap().unwrap().deleted);
    assert_eq!(
        store.get("season:99").unwrap().unwrap().metadata["parent"],
        "tv:1"
    );
}

#[test]
fn full_absence_reconciliation_tombstones_orphans_without_refetching_stale_addresses() {
    let database = Database::start();
    let domains = ["tv", "season"];
    let mut store = seed(
        &database,
        &domains,
        BTreeMap::from([(
            "season:100".into(),
            Update::record(
                &json!({"id":100}),
                json!({"parent":"tv:99","address":"season:99/1"}),
            )
            .unwrap(),
        )]),
    );
    let (endpoint, handle) = server(vec![
        export("tv_series_ids_01_02_1970", &[1]),
        export("adult_tv_series_ids_01_02_1970", &[1]),
        reply("/tv/1?", json!({"id":1,"seasons":[]})),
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
    let record = store.get("season:100").unwrap().unwrap();
    assert!(record.deleted);
    assert_eq!(record.metadata["parent"], "tv:99");
    assert!(store.parents(&["season:100".into()]).unwrap().is_empty());
}

#[test]
fn saved_child_addresses_cannot_overwrite_another_native_identity() {
    let (endpoint, handle) = server(vec![reply(
        "/tv/1/season/1?",
        json!({"id":101,"season_number":1,"episodes":[]}),
    )]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &["season"], &endpoint, &endpoint).unwrap();
    let error = provider
        .fetch(&[FetchRequest {
            key: "season:100".into(),
            descriptor: json!({"address":"season:1/1"}),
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
            assert!(testing::read_request(&mut stream).contains("/tv/1/season/0?"));
            if attempt == 0 {
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: 1000\r\nConnection: close\r\n\r\n{{"
                )
                .unwrap();
            } else {
                testing::write_reply(
                    &mut stream,
                    reply("", json!({"id":100,"season_number":0,"episodes":[]})),
                    "0",
                );
            }
        }
    });
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &["season"], &endpoint, &endpoint).unwrap();
    assert_eq!(
        provider
            .fetch(&[FetchRequest {
                key: "season:100".into(),
                descriptor: json!({"address":"season:1/0"})
            }])
            .unwrap()[0]
            .as_ref()
            .unwrap()["id"],
        100
    );
    handle.join().unwrap();
}

#[test]
fn compact_season_details_preserve_native_mapping_fields() {
    let expected = json!({"id":10,"season_number":1,"external_ids":{"tvdb_id":80},"episodes":[{
        "id":100,"season_number":1,"episode_number":1,"name":"Pilot","air_date":"2020-01-01"
    }]});
    let mut response = expected.clone();
    response["episodes"][0]["crew"] = json!([{"id":902,"name":"Writer"}]);
    response["episodes"][0]["guest_stars"] = json!([{"id":903,"name":"Guest"}]);
    let (endpoint, handle) = server(vec![reply("/tv/1/season/1?", response)]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &["season"], &endpoint, &endpoint).unwrap();
    let fetched = provider
        .fetch(&[FetchRequest {
            key: "season:10".into(),
            descriptor: json!({"address":"season:1/1"}),
        }])
        .unwrap();
    handle.join().unwrap();
    assert_eq!(fetched, [Some(expected)]);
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
