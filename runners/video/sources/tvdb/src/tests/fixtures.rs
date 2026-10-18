use serde_json::{Value, json};
use trakkin_mappings_source::{
    SyncOptions,
    storage::PostgresStore,
    sync,
    testing::{self, reply, server},
};

use crate::Tvdb;

pub(super) fn missing_record(expected: &'static str) -> testing::Reply {
    let mut response = reply(expected, json!({"status":"failure"}));
    response.status = 404;
    response
}

pub(super) fn series_fixture(series: u64, order: &str, seasons: Value) -> Value {
    let kind = if order == "dvd" { 2 } else { 1 };
    json!({"id":series,"name":format!("Series {series}"),"defaultSeasonType":kind,
        "seasonTypes":[{"id":kind,"type":order}],"seasons":seasons})
}

pub(super) fn ordered_fixture(series: u64, episodes: Value) -> Value {
    json!({"status":"success","data":{"series":{"id":series},"episodes":episodes},"links":{"next":null}})
}

pub(super) fn run_order_fixture(
    store: &mut PostgresStore,
    domains: &[&str],
    now: i64,
    mut replies: Vec<testing::Reply>,
) -> trakkin_mappings_source::Report {
    replies.insert(0, reply("/login", json!({"data":{"token":"fixture"}})));
    let (endpoint, handle) = server(replies);
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, domains, &endpoint).unwrap();
    let report = sync(&mut provider, store, SyncOptions::default(), now, |_, _| {})
        .unwrap()
        .report;
    handle.join().unwrap();
    assert!(report.complete);
    report
}

pub(super) fn updates(event: Value) -> testing::Reply {
    reply(
        "/updates?",
        json!({"status":"success","data":[event],"links":{"next":null}}),
    )
}

pub(super) fn seed_two_series(store: &mut PostgresStore) {
    let (endpoint, handle) = server(vec![
        reply("/login", json!({"data":{"token":"fixture"}})),
        reply(
            "/series?page=0",
            json!({"status":"success","data":[{"id":1},{"id":2}],"links":{"next":null}}),
        ),
        reply(
            "/series/1/extended?short=true",
            json!({"status":"success","data":series_fixture(1,"official",json!([{"id":20,"number":1,"type":{"id":1,"type":"official"}}]))}),
        ),
        reply(
            "/series/2/extended?short=true",
            json!({"status":"success","data":series_fixture(2,"official",json!([{"id":40,"number":1,"type":{"id":1,"type":"official"}}]))}),
        ),
        reply(
            "/series/1/episodes/official?page=0",
            ordered_fixture(
                1,
                json!([{"id":10,"seriesId":1,"seasonNumber":1,"number":1}]),
            ),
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
    let initial = sync(
        &mut provider,
        store,
        SyncOptions::default(),
        100000,
        |_, _| {},
    )
    .unwrap();
    assert!(initial.report.complete);
    handle.join().unwrap();
}

pub(super) fn routed_fixture(
    routes: Vec<(&str, Value)>,
) -> (
    String,
    std::sync::mpsc::Sender<()>,
    std::thread::JoinHandle<Vec<String>>,
) {
    use std::{net::TcpListener, sync::mpsc, thread, time::Duration};

    let routes: std::collections::BTreeMap<String, Value> = routes
        .into_iter()
        .map(|(route, body)| (route.to_owned(), body))
        .collect();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let (finish, finished) = mpsc::channel();
    let handle = thread::spawn(move || {
        let mut requested = Vec::new();
        loop {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let request = testing::read_request(&mut stream);
                    let path = request.split_whitespace().nth(1).unwrap();
                    let body = routes
                        .get(path)
                        .unwrap_or_else(|| panic!("Unexpected fixture request {path}"));
                    testing::write_reply(&mut stream, reply("", body.clone()), "0");
                    requested.push(path.to_owned());
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    match finished.recv_timeout(Duration::from_millis(1)) {
                        Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                }
                Err(error) => panic!("TVDB fixture accept failed: {error}"),
            }
        }
        requested
    });
    (endpoint, finish, handle)
}
