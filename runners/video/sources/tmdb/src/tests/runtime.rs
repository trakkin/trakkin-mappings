use std::{
    collections::BTreeMap,
    net::TcpListener,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

use serde_json::{Value, json};
use trakkin_mappings_source::{
    Source, SyncOptions,
    storage::{Batch, Commit, PostgresStore, Update},
    sync,
    testing::{self, Database, Reply, read_request, reply, server, write_reply},
};

use super::fixtures::export;
use crate::Tmdb;

struct RuntimeServer {
    endpoint: String,
    stopped: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
    failed_details: Arc<AtomicUsize>,
    successful_details: Arc<AtomicUsize>,
    change_requests: Arc<AtomicUsize>,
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
fn quiet_change_feeds_reconcile_inventory_without_reacquiring_old_roots() {
    let database = Database::start();
    let mut store = seed(
        &database,
        Tmdb::DOMAINS,
        BTreeMap::from([
            (
                "movie:1".into(),
                Update::record(&json!({"id":1,"title":"Previous title"}), json!({})).unwrap(),
            ),
            (
                "tv:3".into(),
                Update::record(&json!({"id":3,"name":"Existing series"}), json!({})).unwrap(),
            ),
        ]),
    );
    let mut replies = Vec::new();
    for expected in ["/movie/changes?", "/tv/changes?"] {
        for _ in 0..8 {
            replies.push(reply(expected, json!({"results":[],"total_pages":1})));
        }
    }
    replies.extend([
        export("/movie_ids_04_03_1970.json.gz", &[1]),
        export("/adult_movie_ids_04_03_1970.json.gz", &[1]),
        export("/tv_series_ids_04_03_1970.json.gz", &[2, 3]),
        export("/adult_tv_series_ids_04_03_1970.json.gz", &[2]),
        reply(
            "/tv/2?",
            json!({"id":2,"seasons":[],"episode_groups":{"results":[]}}),
        ),
    ]);
    let (endpoint, handle) = server(replies);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), Tmdb::DOMAINS, &endpoint, &endpoint)
            .unwrap();
    let result = sync(
        &mut provider,
        &mut store,
        SyncOptions::default(),
        172800 + 91 * 86400,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();
    assert!(result.report.complete);
    assert_eq!(result.report.requests, 21);
    assert_eq!(result.report.verification_changes, 0);
    assert_eq!(store.get("tv:2").unwrap().unwrap().payload["id"], 2);
    for (key, before) in [
        ("movie:1", json!({"id":1,"title":"Previous title"})),
        ("tv:3", json!({"id":3,"name":"Existing series"})),
    ] {
        let record = store.get(key).unwrap().unwrap();
        assert!(!record.deleted);
        assert_eq!(record.payload, before);
    }
    assert_eq!(store.pending_work().unwrap(), 0);
}

impl RuntimeServer {
    fn start(movies: u64) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let stopped = Arc::new(AtomicBool::new(false));
        let failed_details = Arc::new(AtomicUsize::new(0));
        let successful_details = Arc::new(AtomicUsize::new(0));
        let change_requests = Arc::new(AtomicUsize::new(0));
        let stop = stopped.clone();
        let failures = failed_details.clone();
        let successes = successful_details.clone();
        let changes = change_requests.clone();
        let handle = thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let request = read_request(&mut stream);
                        let path = request
                            .lines()
                            .next()
                            .unwrap()
                            .split_whitespace()
                            .nth(1)
                            .unwrap();
                        let response = if path.starts_with("/movie/changes?") {
                            changes.fetch_add(1, Ordering::Relaxed);
                            reply(
                                "",
                                json!({"results":(1..=movies).map(|id|json!({"id":id})).collect::<Vec<_>>(),"total_pages":1}),
                            )
                        } else if path.starts_with("/movie_ids_")
                            || path.starts_with("/adult_movie_ids_")
                        {
                            export("", &(1..=movies).collect::<Vec<_>>())
                        } else {
                            let id = path
                                .strip_prefix("/movie/")
                                .unwrap()
                                .split('?')
                                .next()
                                .unwrap()
                                .parse::<u64>()
                                .unwrap();
                            assert!((1..=movies).contains(&id));
                            if request
                                .to_ascii_lowercase()
                                .contains("authorization: bearer expired")
                            {
                                failures.fetch_add(1, Ordering::Relaxed);
                                Reply {
                                    status: 401,
                                    ..reply("", json!({"status_code":35,"success":false}))
                                }
                            } else {
                                assert!(
                                    request
                                        .to_ascii_lowercase()
                                        .contains("authorization: bearer fixture")
                                );
                                successes.fetch_add(1, Ordering::Relaxed);
                                reply("", json!({"id":id,"title":format!("Movie {id}")}))
                            }
                        };
                        write_reply(&mut stream, response, "0");
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(1));
                    }
                    Err(error) => panic!("{error}"),
                }
            }
        });
        Self {
            endpoint,
            stopped,
            handle: Some(handle),
            failed_details,
            successful_details,
            change_requests,
        }
    }
}

impl Drop for RuntimeServer {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        self.handle.take().unwrap().join().unwrap();
    }
}

#[test]
fn refreshed_credentials_resume_captured_work_after_early_authentication_stop() {
    let database = Database::start();
    let domains = ["movie"];
    let mut store = seed(&database, &domains, BTreeMap::new());
    let server = RuntimeServer::start(128);
    let mut provider = Tmdb::with_fixture_endpoints(
        "expired".into(),
        &domains,
        &server.endpoint,
        &server.endpoint,
    )
    .unwrap();
    let error = sync(
        &mut provider,
        &mut store,
        SyncOptions::default(),
        259200,
        |_, _| {},
    )
    .unwrap_err();
    assert!(provider.is_fatal_error(&error));
    assert!((1..=16).contains(&server.failed_details.load(Ordering::Relaxed)));
    assert_eq!(store.pending_work().unwrap(), 128);
    assert_eq!(server.successful_details.load(Ordering::Relaxed), 0);
    let mut provider = Tmdb::with_fixture_endpoints(
        "fixture".into(),
        &domains,
        &server.endpoint,
        &server.endpoint,
    )
    .unwrap();
    let result = sync(
        &mut provider,
        &mut store,
        SyncOptions::default(),
        262800,
        |_, _| {},
    )
    .unwrap();
    assert!(result.report.complete);
    assert_eq!(server.successful_details.load(Ordering::Relaxed), 128);
    assert_eq!(server.change_requests.load(Ordering::Relaxed), 1);
    assert_eq!(store.pending_work().unwrap(), 0);
    for id in [1, 64, 128] {
        let record = store.get(&format!("movie:{id}")).unwrap().unwrap();
        assert_eq!(record.payload["title"], format!("Movie {id}"));
        assert!(!record.deleted);
    }
}

#[test]
fn movie_details_retain_alternative_titles_translations_and_external_ids() {
    let payload: Value = json!({
        "id":1,"title":"English title","original_title":"Original title",
        "alternative_titles":{"titles":[{"iso_3166_1":"US","title":"Alternative title"}]},
        "translations":{"translations":[{"iso_639_1":"fr","data":{"title":"Titre français"}}]},
        "external_ids":{"imdb_id":"tt0000001","wikidata_id":"Q1"}
    });
    let (endpoint, handle) = server(vec![reply(
        "/movie/1?append_to_response=external_ids%2Calternative_titles%2Ctranslations",
        payload.clone(),
    )]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &["movie"], &endpoint, &endpoint).unwrap();
    assert_eq!(
        testing::fetch(&mut provider, "movie:1").unwrap(),
        Some(payload)
    );
    handle.join().unwrap();
}

#[test]
fn sync_preserves_embedded_nulls_in_native_payloads_and_change_history() {
    let database = Database::start();
    let mut store = seed(&database, &["movie"], BTreeMap::new());
    let payload = json!({
        "id":1,
        "title":"Before\u{0000}After",
        "overview":"Unicode 日本語 \u{1f3ac} and a literal \\u0000",
        "translations":{"translations":[{"data":{"title":"Un\u{0000}titre"}}]},
        "external_ids":{"imdb_id":"tt0000001"},
        "custom\u{0000}key":["\u{0000}",null,"\\u0000"]
    });
    let (endpoint, handle) = server(vec![
        reply(
            "/movie/changes?",
            json!({"results":[{"id":1}],"total_pages":1}),
        ),
        reply("/movie/1?", payload.clone()),
    ]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &["movie"], &endpoint, &endpoint).unwrap();
    let result = sync(
        &mut provider,
        &mut store,
        SyncOptions::default(),
        200000,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();
    assert!(result.report.complete);
    assert_eq!(result.report.changed, 1);
    assert_eq!(result.report.requests, 2);
    let record = store.get("movie:1").unwrap().unwrap();
    assert_eq!(record.payload, payload);
    assert_eq!(
        record.hash,
        trakkin_mappings_source::content_hash(&payload).unwrap()
    );
    let changes = store.changes(&Default::default(), None, 10).unwrap();
    assert_eq!(changes.records.len(), 1);
    assert_eq!(changes.records[0].payload, payload);
    assert_eq!(store.validate().unwrap(), 1);
}
