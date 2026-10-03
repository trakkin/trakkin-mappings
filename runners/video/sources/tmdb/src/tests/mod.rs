mod exports;
mod fixtures;
mod runtime;

use std::{io::Write, net::TcpListener, thread};

use serde_json::{Value, json};
use trakkin_mappings_source::{
    AcquisitionRequest, Mode, Source, TaskDescriptor, TaskRequest,
    storage::PostgresStore,
    testing::{self, Database, Reply, reply, server},
};

use crate::Tmdb;
use fixtures::export;

#[test]
fn crowded_change_windows_shrink_and_resume_without_skipping_dates() {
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
    ]);
    let mut provider = Tmdb::with_endpoints("fixture".into(), &endpoint, &endpoint).unwrap();
    let first = provider
        .discover(Mode::Incremental, Some(0), &Value::Null, 12 * 86400)
        .unwrap();
    assert!(first.changes[0].key() == "movie:1");
    let cursor = first.next.unwrap();
    assert_eq!(cursor, json!({"page":2,"start":0,"end":3*86400}));
    drop(provider);
    let mut provider = Tmdb::with_endpoints("fixture".into(), &endpoint, &endpoint).unwrap();
    let second = provider
        .discover(Mode::Incremental, Some(0), &cursor, 12 * 86400)
        .unwrap();
    assert!(second.changes[0].key() == "movie:2");
    assert!(
        provider
            .discover(
                Mode::Incremental,
                Some(0),
                &second.next.unwrap(),
                12 * 86400
            )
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
    let mut provider = Tmdb::with_endpoints("fixture".into(), &endpoint, &endpoint).unwrap();
    let first = provider
        .discover(Mode::Incremental, Some(0), &Value::Null, 2 * 86400)
        .unwrap();
    assert_eq!(first.next, Some(json!({"page":2,"start":0,"end":0})));
    let second = provider
        .discover(Mode::Incremental, Some(0), &first.next.unwrap(), 2 * 86400)
        .unwrap();
    assert_eq!(second.next, Some(json!({"page":1,"start":86400})));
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
fn catalogue_includes_both_exports_without_acquiring_records() {
    let (endpoint, handle) = server(vec![
        export("movie_ids_01_02_1970", &[1]),
        export("adult_movie_ids_01_02_1970", &[3]),
    ]);
    let mut provider = Tmdb::with_endpoints("fixture".into(), &endpoint, &endpoint).unwrap();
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
    assert_eq!(keys, ["movie:1", "movie:3"]);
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
    let mut provider = Tmdb::with_endpoints("fixture".into(), &endpoint, &endpoint).unwrap();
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
    let mut provider = Tmdb::with_endpoints("fixture".into(), &endpoint, &endpoint).unwrap();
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
            assert!(testing::read_request(&mut stream).contains("/movie/100?"));
            if attempt == 0 {
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: 1000\r\nConnection: close\r\n\r\n{{"
                )
                .unwrap();
            } else {
                testing::write_reply(&mut stream, reply("", json!({"id":100})), "0");
            }
        }
    });
    let mut provider = Tmdb::with_endpoints("fixture".into(), &endpoint, &endpoint).unwrap();
    assert_eq!(
        testing::fetch(&mut provider, "movie:100").unwrap(),
        Some(json!({"id":100}))
    );
    handle.join().unwrap();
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
    let mut provider = Tmdb::with_endpoints("fixture".into(), &endpoint, &endpoint).unwrap();
    assert!(testing::fetch(&mut provider, "movie:1").is_err());
    assert!(testing::fetch(&mut provider, "movie:2").unwrap().is_none());
    handle.join().unwrap();
}
