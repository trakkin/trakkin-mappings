use std::{collections::BTreeMap, io::Write, net::TcpListener, thread, time::Duration};

use flate2::{Compression, write::GzEncoder};
use serde_json::{Value, json};
use trakkin_mappings_source::{
    Mode, Phase, RunProgress, Source, SyncOptions,
    http::Http,
    inventory::DurableInventory,
    status,
    storage::{Batch, Commit, PostgresStore, Update},
    sync,
    testing::{Database, Reply, read_request, reply, server, write_reply},
};

use super::fixtures::{export, gzip_bytes};
use crate::Tmdb;

const PREVIOUS_RUN: i64 = 172800;
const NEXT_DAY: i64 = 259200;
const MOVIE_EXPORT: &str = "/movie_ids_01_03_1970.json.gz";
const ADULT_MOVIE_EXPORT: &str = "/adult_movie_ids_01_03_1970.json.gz";

fn exports() -> Vec<Reply> {
    [
        ("movie_ids_01_02_1970", vec![1, 2]),
        ("adult_movie_ids_01_02_1970", vec![4]),
        ("tv_series_ids_01_02_1970", vec![3]),
        ("adult_tv_series_ids_01_02_1970", vec![5]),
    ]
    .into_iter()
    .map(|(expected, ids)| Reply {
        status: 200,
        body: gzip_bytes(&ids),
        expected,
    })
    .collect()
}

fn complete_catalogue(endpoint: &str) {
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), Tmdb::DOMAINS, endpoint, endpoint).unwrap();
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
        let Some(next) = page.next else {
            break;
        };
        cursor = next;
    }
    assert_eq!(keys, ["movie:1", "movie:2", "movie:4", "tv:3", "tv:5"]);
    assert_eq!(provider.request_counter().unwrap().used(), 5);
}

#[test]
fn full_catalogue_recovers_from_an_interrupted_export_body() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        assert!(read_request(&mut stream).contains("/movie_ids_01_02_1970.json.gz"));
        let body = gzip_bytes(&[9001]);
        write!(
            stream,
            "HTTP/1.1 200 Mock\r\nContent-Type: application/gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .unwrap();
        stream.write_all(&body[..body.len() - 4]).unwrap();
        drop(stream);
        for reply in exports() {
            let (mut stream, _) = listener.accept().unwrap();
            assert!(read_request(&mut stream).contains(reply.expected));
            write_reply(&mut stream, reply, "0");
        }
    });
    complete_catalogue(&endpoint);
    handle.join().unwrap();
}

#[test]
fn full_catalogue_recovers_from_an_export_checksum_mismatch() {
    let mut corrupt = gzip_bytes(&[9001]);
    let checksum = corrupt.len() - 8;
    corrupt[checksum] ^= 1;
    let mut replies = vec![Reply {
        status: 200,
        body: corrupt,
        expected: "/movie_ids_01_02_1970.json.gz",
    }];
    replies.extend(exports());
    let (endpoint, handle) = server(replies);
    complete_catalogue(&endpoint);
    handle.join().unwrap();
}

fn missing(path: &'static str) -> Reply {
    Reply {
        status: 404,
        ..reply(path, json!({"status_code":34}))
    }
}

fn seed_movies(database: &Database) -> PostgresStore {
    let mut store =
        PostgresStore::connect(database.url.as_str(), "org.themoviedb", &["movie"]).unwrap();
    store.begin().unwrap();
    store
        .commit(Commit {
            state: &json!({"version":1,"watermark":PREVIOUS_RUN}),
            batch: &Batch {
                updates: BTreeMap::from([
                    (
                        "movie:1".into(),
                        Update::record(&json!({"id":1,"title":"Previous title"}), json!({}))
                            .unwrap(),
                    ),
                    (
                        "movie:2".into(),
                        Update::record(&json!({"id":2}), json!({})).unwrap(),
                    ),
                ]),
            },
            seen: &[],
            run_id: "seed",
        })
        .unwrap();
    store
}

#[test]
fn incremental_inventory_unions_exports_and_fetches_only_differences() {
    let database = Database::start();
    let domains = ["movie", "tv"];
    let mut store =
        PostgresStore::connect(database.url.as_str(), "org.themoviedb", &domains).unwrap();
    let (endpoint, handle) = server(vec![
        export("/movie_ids_01_02_1970.json.gz", &[1, 2, 3, 4, 10]),
        export("/adult_movie_ids_01_02_1970.json.gz", &[5]),
        export("/tv_series_ids_01_02_1970.json.gz", &[7]),
        export("/adult_tv_series_ids_01_02_1970.json.gz", &[8]),
        reply("/movie/1?", json!({"id":1})),
        reply("/movie/2?", json!({"id":2})),
        reply("/movie/3?", json!({"id":3})),
        missing("/movie/4?"),
        reply("/movie/5?", json!({"id":5})),
        reply("/movie/10?", json!({"id":10})),
        reply("/tv/7?", json!({"id":7})),
        reply("/tv/8?", json!({"id":8})),
    ]);
    let provider = |endpoint: &str| {
        Tmdb::with_fixture_endpoints("fixture".into(), &domains, endpoint, endpoint).unwrap()
    };
    sync(
        &mut provider(&endpoint),
        &mut store,
        SyncOptions::default(),
        PREVIOUS_RUN + 43_200,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();
    let unchanged = store.get("movie:5").unwrap().unwrap().revision;

    let (endpoint, handle) = server(vec![
        reply(
            "/movie/changes?page=1&start_date=1970-01-03&end_date=1970-01-04",
            json!({"results":[{"id":10}],"total_pages":1}),
        ),
        reply(
            "/tv/changes?page=1&start_date=1970-01-03&end_date=1970-01-04",
            json!({"results":[],"total_pages":0}),
        ),
        reply("/movie/10?", json!({"id":10,"title":"Updated by the feed"})),
        export(MOVIE_EXPORT, &[1, 4]),
        export(ADULT_MOVIE_EXPORT, &[1, 5, 6]),
        export("/tv_series_ids_01_03_1970.json.gz", &[7]),
        export("/adult_tv_series_ids_01_03_1970.json.gz", &[9]),
        missing("/movie/2?"),
        reply(
            "/movie/3?",
            json!({"id":3,"title":"Still present despite export absence"}),
        ),
        reply("/movie/4?", json!({"id":4,"title":"Restored"})),
        reply("/movie/6?", json!({"id":6})),
        missing("/tv/8?"),
        reply("/tv/9?", json!({"id":9})),
    ]);
    let report = sync(
        &mut provider(&endpoint),
        &mut store,
        SyncOptions::default(),
        NEXT_DAY,
        |_, _| {},
    )
    .unwrap()
    .report;
    handle.join().unwrap();
    assert!(report.complete);
    assert_eq!(report.requests, 13);
    assert_eq!(report.fetched, 7);
    for key in ["movie:2", "tv:8"] {
        assert!(store.get(key).unwrap().unwrap().deleted);
    }
    for key in ["movie:3", "movie:4", "movie:6", "movie:10", "tv:9"] {
        assert!(!store.get(key).unwrap().unwrap().deleted);
    }
    assert_eq!(store.get("movie:5").unwrap().unwrap().revision, unchanged);

    let (endpoint, handle) = server(vec![
        reply(
            "/movie/changes?page=1&start_date=1970-01-04&end_date=1970-01-04",
            json!({"results":[],"total_pages":0}),
        ),
        reply(
            "/tv/changes?page=1&start_date=1970-01-04&end_date=1970-01-04",
            json!({"results":[],"total_pages":0}),
        ),
    ]);
    let same_day = sync(
        &mut provider(&endpoint),
        &mut store,
        SyncOptions::default(),
        NEXT_DAY + 100,
        |_, _| {},
    )
    .unwrap()
    .report;
    handle.join().unwrap();
    assert_eq!(same_day.requests, 2);
    assert_eq!(same_day.fetched, 0);
}

#[test]
fn overflowing_movie_changes_resume_at_the_limit_and_continue_into_inventory() {
    let database = Database::start();
    let mut store = seed_movies(&database);
    let sync_movies = |store: &mut PostgresStore, replies, now| {
        let (endpoint, handle) = server(replies);
        let mut provider =
            Tmdb::with_fixture_endpoints("fixture".into(), &["movie"], &endpoint, &endpoint)
                .unwrap();
        provider.http = Http::new(Duration::ZERO).unwrap();
        let result = sync(&mut provider, store, SyncOptions::default(), now, |_, _| {});
        handle.join().unwrap();
        result
    };
    let crowded = |path| reply(path, json!({"results":[],"total_pages":1704}));
    let mut replies = vec![crowded("start_date=1970-01-03&end_date=1970-01-04")];
    replies.extend((1..499).map(|_| crowded("start_date=1970-01-03&end_date=1970-01-03")));
    replies.push(reply(
        "/movie/changes?page=499&",
        json!({"results":[{"id":1}],"total_pages":1704}),
    ));
    replies.push(reply("/movie/changes?page=500&", json!({"results":[]})));
    let error = sync_movies(&mut store, replies, NEXT_DAY).unwrap_err();
    assert!(error.to_string().contains("Missing TMDB total_pages"));
    let interrupted = status(&mut store).unwrap().scopes.remove(0);
    assert_eq!(interrupted.watermark, Some(PREVIOUS_RUN));
    assert_eq!(interrupted.pending_work, 1);
    let pending = interrupted.active.unwrap();
    assert!(pending.report.feed_gaps.is_empty());

    let replies = vec![
        reply(
            "/movie/changes?page=500&start_date=1970-01-03&end_date=1970-01-03",
            json!({"results":[{"id":3}],"total_pages":1704}),
        ),
        reply(
            "/movie/changes?page=1&start_date=1970-01-04&end_date=1970-01-04",
            json!({"results":[{"id":4}],"total_pages":1}),
        ),
        reply("/movie/1?", json!({"id":1,"title":"Updated"})),
        reply("/movie/3?", json!({"id":3})),
        reply("/movie/4?", json!({"id":4})),
        export(MOVIE_EXPORT, &[1, 2, 3, 4]),
        export(ADULT_MOVIE_EXPORT, &[5]),
        reply("/movie/5?", json!({"id":5})),
    ];
    let run = sync_movies(&mut store, replies, NEXT_DAY + 100).unwrap();
    assert_eq!(run.id, pending.id);
    assert_eq!(run.mode, Mode::Incremental);
    assert!(run.report.complete);
    assert!(!run.report.feed_complete);
    assert_eq!(run.report.feed_gaps.len(), 1);
    assert!(run.report.feed_gaps[0].contains("500 of 1704"));
    assert!(run.report.feed_gaps[0].contains("1970-01-03"));
    assert_eq!(run.report.fetched, 4);
    let completed = status(&mut store).unwrap().scopes.remove(0);
    assert_eq!(completed.watermark, Some(NEXT_DAY));
    assert_eq!(completed.pending_work, 0);
    assert_eq!(
        completed.last_run.unwrap().report.feed_gaps,
        run.report.feed_gaps
    );
    assert_eq!(
        store.get("movie:1").unwrap().unwrap().payload["title"],
        "Updated"
    );
    assert!(store.get("movie:5").unwrap().is_some());

    let replies = vec![reply(
        "/movie/changes?page=1&start_date=1970-01-04&end_date=1970-01-04",
        json!({"results":[],"total_pages":0}),
    )];
    let next = sync_movies(&mut store, replies, NEXT_DAY + 200).unwrap();
    assert!(next.report.feed_complete);
    assert!(next.report.feed_gaps.is_empty());
    assert_eq!(next.report.fetched, 0);
}

#[test]
fn failed_exports_leave_feed_progress_intact_and_never_verify_a_partial_inventory() {
    let database = Database::start();
    let mut store = seed_movies(&database);
    let provider = |endpoint: &str| {
        Tmdb::with_fixture_endpoints("fixture".into(), &["movie"], endpoint, endpoint).unwrap()
    };
    let (endpoint, handle) = server(vec![
        reply(
            "/movie/changes?",
            json!({"results":[{"id":1}],"total_pages":1}),
        ),
        reply("/movie/1?", json!({"id":1,"title":"Latest change"})),
        export(MOVIE_EXPORT, &[1]),
        missing(ADULT_MOVIE_EXPORT),
    ]);
    assert!(
        sync(
            &mut provider(&endpoint),
            &mut store,
            SyncOptions::default(),
            NEXT_DAY,
            |_, _| {}
        )
        .is_err()
    );
    handle.join().unwrap();
    let current = status(&mut store).unwrap().scopes.remove(0);
    let pending = current.active.unwrap();
    assert_eq!(current.watermark, Some(NEXT_DAY));
    assert!(pending.report.feed_complete);
    assert!(matches!(pending.progress, RunProgress::Reconcile { .. }));
    assert_eq!(
        store.get("movie:1").unwrap().unwrap().payload["title"],
        "Latest change"
    );
    assert!(!store.get("movie:2").unwrap().unwrap().deleted);

    let mut malformed = GzEncoder::new(Vec::new(), Compression::default());
    malformed.write_all(b"{\"id\":3}\nnot-json\n").unwrap();
    let (endpoint, handle) = server(vec![
        export(MOVIE_EXPORT, &[1]),
        Reply {
            status: 200,
            expected: ADULT_MOVIE_EXPORT,
            body: malformed.finish().unwrap(),
        },
    ]);
    let error = sync(
        &mut provider(&endpoint),
        &mut store,
        SyncOptions::default(),
        NEXT_DAY + 100,
        |_, _| {},
    )
    .unwrap_err();
    handle.join().unwrap();
    assert!(error.to_string().contains("Invalid TMDB export ID"));
    assert!(
        !store
            .run_inventory(&pending.id)
            .unwrap()
            .ready("movie")
            .unwrap()
    );
    assert!(!store.get("movie:2").unwrap().unwrap().deleted);
    assert!(store.get("movie:3").unwrap().is_none());

    let (endpoint, handle) = server(vec![
        export(MOVIE_EXPORT, &[1]),
        export(ADULT_MOVIE_EXPORT, &[3]),
        missing("/movie/2?"),
        reply("/movie/3?", json!({"id":3})),
    ]);
    let resumed = sync(
        &mut provider(&endpoint),
        &mut store,
        SyncOptions::default(),
        NEXT_DAY + 86_400,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();
    assert_eq!(resumed.id, pending.id);
    assert_eq!(resumed.started_at, NEXT_DAY);
    assert!(resumed.report.complete);
    assert!(store.get("movie:2").unwrap().unwrap().deleted);
    assert!(!store.get("movie:3").unwrap().unwrap().deleted);
}

#[test]
fn completed_inventory_is_reused_if_interrupted_before_work_is_captured() {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    let database = Database::start();
    let mut store = seed_movies(&database);
    let provider = |endpoint: &str| {
        Tmdb::with_fixture_endpoints("fixture".into(), &["movie"], endpoint, endpoint).unwrap()
    };
    let (endpoint, handle) = server(vec![
        reply("/movie/changes?", json!({"results":[],"total_pages":0})),
        export(MOVIE_EXPORT, &[1]),
        export(ADULT_MOVIE_EXPORT, &[2]),
    ]);
    let interrupted = catch_unwind(AssertUnwindSafe(|| {
        sync(
            &mut provider(&endpoint),
            &mut store,
            SyncOptions::default(),
            NEXT_DAY,
            |phase, report| {
                if phase == Phase::Preparing && report.feed_complete && report.requests == 3 {
                    panic!("fixture interruption after publishing the inventory");
                }
            },
        )
        .unwrap();
    }));
    assert!(interrupted.is_err());
    handle.join().unwrap();
    let pending = status(&mut store).unwrap().scopes.remove(0).active.unwrap();
    assert!(matches!(pending.progress, RunProgress::Reconcile { .. }));
    assert!(
        store
            .run_inventory(&pending.id)
            .unwrap()
            .ready("movie")
            .unwrap()
    );
    drop(store);

    let (endpoint, handle) = server(vec![]);
    handle.join().unwrap();
    let mut reopened =
        PostgresStore::connect(database.url.as_str(), "org.themoviedb", &["movie"]).unwrap();
    let resumed = sync(
        &mut provider(&endpoint),
        &mut reopened,
        SyncOptions::default(),
        NEXT_DAY + 100,
        |_, _| {},
    )
    .unwrap();
    assert_eq!(resumed.id, pending.id);
    assert!(resumed.report.complete);
}
