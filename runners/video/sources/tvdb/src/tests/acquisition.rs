use std::{
    io::Write,
    net::TcpListener,
    panic::{AssertUnwindSafe, catch_unwind},
    thread,
};

use flate2::{Compression, write::GzEncoder};
use serde_json::{Value, json};
use trakkin_mappings_source::{
    AcquisitionRequest, FetchRequest, Source, SyncOptions, TaskDescriptor, TaskRequest, status,
    storage::PostgresStore,
    sync,
    testing::{self, Database, FetchPayloads, Reply, reply, server},
};

use super::fixtures::{ordered_fixture, run_order_fixture, series_fixture, updates};
use crate::Tvdb;

#[test]
fn series_acquisition_resumes_saved_order_pages_after_interruption() {
    let database = Database::start();
    let (endpoint, handle) = server(vec![
        reply("/login", json!({"data":{"token":"fixture"}})),
        reply(
            "/series?page=0",
            json!({"status":"success","data":[{"id":1}],"links":{"next":null}}),
        ),
        reply(
            "/series/1/extended",
            json!({"status":"success","data":{"id":1,"defaultSeasonType":1,"seasonTypes":[{"id":1,"type":"official"}],"seasons":[]}}),
        ),
        reply(
            "/series/1/episodes/official?page=0",
            json!({"status":"success","data":{"series":{"id":1},"episodes":[{"id":10,"seriesId":1}]},"links":{"next":"?page=1"}}),
        ),
    ]);
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, &["series"], &endpoint).unwrap();
    let mut store =
        PostgresStore::connect(database.url.as_str(), "com.thetvdb", &["series"]).unwrap();
    let interrupted = catch_unwind(AssertUnwindSafe(|| {
        sync(
            &mut provider,
            &mut store,
            SyncOptions::default(),
            100,
            |phase, report| {
                if phase == trakkin_mappings_source::Phase::Fetching && report.fetched == 2 {
                    panic!("fixture interruption");
                }
            },
        )
    }));
    assert!(interrupted.is_err());
    handle.join().unwrap();
    let first = status(&mut store).unwrap().scopes.remove(0).active.unwrap();
    assert_eq!(first.report.fetched, 2);
    assert!(store.get("series:1").unwrap().is_none());
    let (endpoint, handle) = server(vec![
        reply("/login", json!({"data":{"token":"fixture"}})),
        reply(
            "/series/1/episodes/official?page=1",
            json!({"status":"success","data":{"series":{"id":1},"episodes":[{"id":11,"seriesId":1}]},"links":{"next":null}}),
        ),
    ]);
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, &["series"], &endpoint).unwrap();
    let last = sync(
        &mut provider,
        &mut store,
        SyncOptions::default(),
        300,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();
    assert_eq!(first.id, last.id);
    assert!(last.report.complete);
    assert_eq!(last.report.requests, 4);
    assert_eq!(
        first.report.request_endpoints["GET /series/{id}/episodes/{order}"],
        1
    );
    assert_eq!(
        last.report.request_endpoints["GET /series/{id}/episodes/{order}"],
        2
    );
    assert!(!last.report.request_endpoints.contains_key("POST /login"));
    assert_eq!(
        store.get("series:1").unwrap().unwrap().payload["episode_orders"]["official"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn series_snapshot_preserves_parents_and_unaffected_paginated_orders() {
    let episode = |number, absolute| json!({"id":12,"seriesId":1,"seasonNumber":1,"number":number,"absoluteNumber":absolute});
    let series = json!({"id":1,"name":"Fixture series","defaultSeasonType":1,"seasonTypes":[{"id":1,"type":"official"},{"id":3,"type":"absolute"}],"seasons":[{"id":20,"seriesId":1,"number":1}]});
    let expected_series = series.clone();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        for response in [
            json!({"data":{"token":"fixture"}}),
            json!({"status":"success","data":series}),
        ] {
            let (mut stream, _) = listener.accept().unwrap();
            testing::read_request(&mut stream);
            testing::write_reply(&mut stream, reply("", response), "0");
        }
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            let request = testing::read_request(&mut stream);
            let absolute = request.contains("/absolute?");
            let next = if absolute {
                Value::Null
            } else {
                json!("?page=1")
            };
            let episodes = if absolute {
                json!([episode(7,7),episode(8,7),{"id":14,"seriesId":1,"seasonNumber":1,"number":9,"absoluteNumber":9}])
            } else {
                json!([episode(2, 7)])
            };
            let payload = json!({"status":"success","data":{"series":{"id":1},"episodes":episodes},"links":{"next":next}});
            testing::write_reply(&mut stream, reply("", payload), "0");
        }
        let (mut stream, _) = listener.accept().unwrap();
        assert!(testing::read_request(&mut stream).contains("/official?page=1"));
        testing::write_reply(
            &mut stream,
            reply(
                "",
                json!({"status":"success","data":{"series":{"id":1},"episodes":[{"id":13,"seriesId":1,"seasonNumber":0,"number":1}]},"links":{"next":null}}),
            ),
            "0",
        );
    });
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, Tvdb::DOMAINS, &endpoint).unwrap();
    let snapshot = testing::fetch(&mut provider, "series:1").unwrap().unwrap();
    assert_eq!(snapshot["series"], expected_series);
    assert_eq!(snapshot["episode_orders"]["official"][0]["number"], 2);
    assert_eq!(
        snapshot["episode_orders"]["absolute"],
        json!([{"id":14,"seriesId":1,"seasonNumber":1,"number":9,"absoluteNumber":9}])
    );
    assert_eq!(snapshot["episode_orders"]["official"][1]["seasonNumber"], 0);
    handle.join().unwrap();
}

#[test]
fn conflicting_ordered_episodes_are_skipped_without_losing_parents_or_orders() {
    for (order, case, same_page, reversed) in [
        ("absolute", "number", false, false),
        ("absolute", "number", false, true),
        ("absolute", "number", true, false),
        ("absolute", "number", true, true),
        ("absolute", "metadata", true, false),
        ("absolute", "identical", true, false),
        ("absolute", "all_conflicting", true, false),
        ("official", "number", false, true),
        ("official", "metadata_only", false, true),
        ("official", "identical", false, false),
        ("dvd", "number", true, false),
    ] {
        let episode =
            json!({"id":14703,"seriesId":70600,"seasonNumber":1,"number":2,"absoluteNumber":63});
        let mut changed_episode = episode.clone();
        changed_episode["number"] = json!(63);
        match case {
            "metadata" => changed_episode["name"] = json!("Different title"),
            "metadata_only" => {
                changed_episode["number"] = episode["number"].clone();
                changed_episode["name"] = json!("Different title");
            }
            "identical" => changed_episode = episode.clone(),
            _ => {}
        }
        let unique_episode =
            json!({"id":5640498,"seriesId":70600,"seasonNumber":1,"number":1,"absoluteNumber":1});
        let (first, second) = if reversed {
            (changed_episode.clone(), episode.clone())
        } else {
            (episode.clone(), changed_episode.clone())
        };
        let mut first_page = if same_page {
            json!([unique_episode.clone(), first.clone(), second.clone()])
        } else {
            json!([unique_episode.clone(), first.clone()])
        };
        let mut final_page = json!([
            second.clone(),
            first.clone(),
            second.clone(),
            unique_episode.clone()
        ]);
        if case == "all_conflicting" {
            first_page = json!([first.clone(), second.clone()]);
            final_page = json!([second.clone(), first.clone()]);
        }
        let series = json!({"id":70600,"name":"Dateline NBC","defaultSeasonType":1,"seasonTypes":[{"id":1,"type":order}],"seasons":[{"id":1736331,"seriesId":70600,"number":1}]});
        let (endpoint, handle) = server(vec![
            reply("/login", json!({"data":{"token":"fixture"}})),
            reply(
                "/series/70600/extended",
                json!({"status":"success","data":series.clone()}),
            ),
            reply(
                match order {
                    "absolute" => "/series/70600/episodes/absolute?page=0",
                    "official" => "/series/70600/episodes/official?page=0",
                    _ => "/series/70600/episodes/dvd?page=0",
                },
                json!({"status":"success","data":{"series":{"id":70600},"episodes":first_page},"links":{"next":"?page=1"}}),
            ),
            reply(
                match order {
                    "absolute" => "/series/70600/episodes/absolute?page=1",
                    "official" => "/series/70600/episodes/official?page=1",
                    _ => "/series/70600/episodes/dvd?page=1",
                },
                json!({"status":"success","data":{"series":{"id":70600},"episodes":final_page},"links":{"next":null}}),
            ),
        ]);
        let mut provider =
            Tvdb::with_fixture_endpoint("fixture".into(), None, Tvdb::DOMAINS, &endpoint).unwrap();
        let snapshot = testing::fetch(&mut provider, "series:70600")
            .unwrap()
            .unwrap();
        assert_eq!(snapshot["series"], series);
        let expected = match case {
            "identical" | "metadata_only" => json!([unique_episode, episode]),
            "all_conflicting" => json!([]),
            _ => json!([unique_episode]),
        };
        assert_eq!(
            snapshot["episode_orders"][order], expected,
            "order={order}, case={case}, same_page={same_page}, reversed={reversed}"
        );
        assert_eq!(
            snapshot["episode_order_complete"][order],
            matches!(case, "identical" | "metadata_only")
        );
        let variants = &snapshot["episode_order_disagreements"][order]["14703"];
        if case == "identical" {
            assert!(variants.is_null());
        } else {
            assert_eq!(variants.as_array().unwrap().len(), 2);
        }
        handle.join().unwrap();
    }
}

#[test]
fn incomplete_order_pages_fail_the_series_acquisition() {
    let (endpoint, handle) = server(vec![
        reply("/login", json!({"data":{"token":"fixture"}})),
        reply(
            "/series/1/extended",
            json!({"status":"success","data":{"id":1,"defaultSeasonType":1,"seasonTypes":[{"id":1,"type":"official"}]}}),
        ),
        reply(
            "page=0",
            json!({"status":"success","data":{"series":{"id":1},"episodes":[{"id":12,"seriesId":1,"seasonNumber":1,"number":1}]},"links":{"next":"?page=1"}}),
        ),
        reply(
            "page=1",
            json!({"status":"success","data":{"series":{"id":1},"episodes":[]}}),
        ),
    ]);
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, Tvdb::DOMAINS, &endpoint).unwrap();
    assert_eq!(
        testing::fetch(&mut provider, "series:1")
            .unwrap_err()
            .to_string(),
        "Missing TVDB pagination links"
    );
    handle.join().unwrap();
}

#[test]
fn detail_batches_overlap_and_preserve_requested_identities() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        let (mut login, _) = listener.accept().unwrap();
        testing::read_request(&mut login);
        testing::write_reply(
            &mut login,
            reply("", json!({"data":{"token":"fixture"}})),
            "0",
        );
        let (mut first, _) = listener.accept().unwrap();
        let first_request = testing::read_request(&mut first);
        let (mut second, _) = listener.accept().unwrap();
        let second_request = testing::read_request(&mut second);
        for (stream, request) in [(&mut first, first_request), (&mut second, second_request)] {
            let record_id = if request.contains("/episodes/1/") {
                1
            } else {
                2
            };
            testing::write_reply(
                stream,
                reply("", json!({"status":"success","data":{"id":record_id}})),
                "0",
            );
        }
    });
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, Tvdb::DOMAINS, &endpoint).unwrap();
    let records =
        testing::fetch_many(&mut provider, &["episode:1".into(), "episode:2".into()]).unwrap();
    assert_eq!(records["episode:1"].as_ref().unwrap()["id"], 1);
    assert_eq!(records["episode:2"].as_ref().unwrap()["id"], 2);
    handle.join().unwrap();
}

#[test]
fn series_acquisition_remembers_season_and_episode_parents() {
    let (endpoint, handle) = server(vec![
        reply("/login", json!({"data":{"token":"fixture"}})),
        reply(
            "/series/1/extended?short=true",
            json!({"status":"success","data":{"id":1,"defaultSeasonType":1,
                "seasonTypes":[{"id":1,"type":"official"}],"seasons":[{"id":20,"number":1}]}}),
        ),
        reply(
            "/series/1/episodes/official?page=0",
            json!({"status":"success","data":{"series":{"id":1},"episodes":[{"id":12,"seriesId":1}]},"links":{"next":null}}),
        ),
    ]);
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, &["series"], &endpoint).unwrap();
    let series = provider
        .acquire(&[AcquisitionRequest::new(
            "series:1",
            TaskRequest {
                key: "series:1".into(),
                descriptor: TaskDescriptor::default(),
            },
        )])
        .unwrap()
        .remove(0)
        .unwrap();
    assert_eq!(series.parents, [("season:20".into(), "series:1".into())]);
    let order = provider
        .acquire(&[AcquisitionRequest::new("series:1", series.tasks[0].clone())])
        .unwrap()
        .remove(0)
        .unwrap();
    assert_eq!(order.parents, [("episode:12".into(), "series:1".into())]);
    handle.join().unwrap();
}

#[test]
fn short_movie_and_series_details_decode_gzip_and_preserve_mapping_fields() {
    for (domain, path) in [("movie", "movies"), ("series", "series")] {
        let record = json!({"id":1,"name":"Fixture","aliases":[{"name":"Alias"}],
            "firstAired":"2026-01-01","year":"2026","defaultSeasonType":1,
            "remoteIds":[{"id":"tt123","sourceName":"IMDB"}],
            "seasonTypes":[{"id":1,"type":"official"}],"seasons":[{"id":20,"number":1}]});
        let expected = record.clone();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let handle = thread::spawn(move || {
            let (mut login, _) = listener.accept().unwrap();
            testing::read_request(&mut login);
            testing::write_reply(
                &mut login,
                reply("", json!({"data":{"token":"fixture"}})),
                "0",
            );
            let (mut stream, _) = listener.accept().unwrap();
            let request = testing::read_request(&mut stream);
            assert!(request.contains(&format!("/{path}/1/extended?short=true")));
            assert!(
                request
                    .to_ascii_lowercase()
                    .contains("accept-encoding: gzip")
            );
            let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
            serde_json::to_writer(&mut encoder, &json!({"status":"success","data":record}))
                .unwrap();
            let body = encoder.finish().unwrap();
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Encoding: gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len()).unwrap();
            stream.write_all(&body).unwrap();
        });
        let mut provider =
            Tvdb::with_fixture_endpoint("fixture".into(), None, &[domain], &endpoint).unwrap();
        let actual = provider
            .fetch_payloads(&[FetchRequest {
                key: format!("{domain}:1"),
                descriptor: json!({}),
            }])
            .unwrap();
        assert_eq!(actual, [Some(expected)]);
        handle.join().unwrap();
    }
}

#[test]
fn detail_acquisition_recovers_a_truncated_response_body() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        let (mut login, _) = listener.accept().unwrap();
        testing::read_request(&mut login);
        testing::write_reply(
            &mut login,
            reply("", json!({"data":{"token":"fixture"}})),
            "0",
        );
        {
            let (mut partial, _) = listener.accept().unwrap();
            assert!(testing::read_request(&mut partial).contains("/episodes/12/extended"));
            partial.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 1000\r\nConnection: close\r\n\r\n{\"status\":").unwrap();
        }
        let (mut recovered, _) = listener.accept().unwrap();
        assert!(testing::read_request(&mut recovered).contains("/episodes/12/extended"));
        testing::write_reply(
            &mut recovered,
            reply(
                "",
                json!({"status":"success","data":{"id":12,"seriesId":1,"remoteIds":[{"id":"tt123","sourceName":"IMDB"}]}}),
            ),
            "0",
        );
    });
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, &["episode"], &endpoint).unwrap();
    let record = testing::fetch(&mut provider, "episode:12")
        .unwrap()
        .unwrap();
    assert_eq!(record["remoteIds"][0]["id"], "tt123");
    assert_eq!(provider.request_counter().unwrap().used(), 3);
    handle.join().unwrap();
}

#[test]
fn authentication_errors_are_reported_as_fatal() {
    for status in [401, 403] {
        let mut rejected = reply("/episodes/12/extended", json!({"status":"failure"}));
        rejected.status = status;
        let (endpoint, handle) = server(vec![
            reply("/login", json!({"data":{"token":"fixture"}})),
            rejected,
        ]);
        let mut provider =
            Tvdb::with_fixture_endpoint("fixture".into(), None, &["episode"], &endpoint).unwrap();
        let error = provider
            .acquire(&[AcquisitionRequest::new(
                "episode:12",
                TaskRequest {
                    key: "episode:12".into(),
                    descriptor: TaskDescriptor::default(),
                },
            )])
            .unwrap_err();
        assert!(provider.is_fatal_error(&error.context("Acquire episode")));
        assert_eq!(provider.request_counter().unwrap().used(), 2);
        handle.join().unwrap();
    }
}

#[test]
fn series_metadata_reuses_orders_and_changed_definitions_refresh_only_the_affected_order() {
    let database = Database::start();
    let domains = &["series"];
    let mut store = PostgresStore::connect(database.url.as_str(), "com.thetvdb", domains).unwrap();
    let mut series = json!({
        "id":1,"name":"Old title","defaultSeasonType":1,
        "seasonTypes":[{"id":1,"type":"official"},{"id":2,"type":"dvd"}],
        "seasons":[
            {"id":20,"seriesId":1,"number":1,"type":{"id":1,"type":"official"}},
            {"id":30,"seriesId":1,"number":1,"type":{"id":2,"type":"dvd"}}
        ]
    });
    let official = json!([{"id":10,"seriesId":1,"seasonNumber":1,"number":1}]);
    let dvd = json!([{"id":10,"seriesId":1,"seasonNumber":1,"number":4}]);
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
                ordered_fixture(1, official.clone()),
            ),
            reply(
                "/series/1/episodes/dvd?page=0",
                ordered_fixture(1, dvd.clone()),
            ),
        ],
    );

    series["name"] = json!("Corrected title");
    series["seasons"].as_array_mut().unwrap().reverse();
    let metadata = run_order_fixture(
        &mut store,
        domains,
        100001,
        vec![
            updates(json!({"recordType":"series","recordId":1,"methodInt":2})),
            reply(
                "/series/1/extended?short=true",
                json!({"status":"success","data":series}),
            ),
        ],
    );
    assert_eq!(metadata.requests, 2);
    let record = store.get("series:1").unwrap().unwrap();
    assert_eq!(record.payload["series"]["name"], "Corrected title");
    assert_eq!(record.payload["episode_orders"]["official"], official);
    assert_eq!(record.payload["episode_orders"]["dvd"], dvd);
    assert_eq!(
        record.payload["episode_order_complete"],
        json!({"official":true,"dvd":true})
    );

    series["seasons"][0]["number"] = json!(2);
    let changed_dvd = json!([{"id":10,"seriesId":1,"seasonNumber":2,"number":4}]);
    let structural = run_order_fixture(
        &mut store,
        domains,
        100002,
        vec![
            updates(json!({"recordType":"series","recordId":1,"methodInt":2})),
            reply(
                "/series/1/extended?short=true",
                json!({"status":"success","data":series}),
            ),
            reply(
                "/series/1/episodes/dvd?page=0",
                ordered_fixture(1, changed_dvd.clone()),
            ),
        ],
    );
    assert_eq!(structural.requests, 3);
    let record = store.get("series:1").unwrap().unwrap();
    assert_eq!(record.payload["episode_orders"]["official"], official);
    assert_eq!(record.payload["episode_orders"]["dvd"], changed_dvd);
    assert_eq!(
        record.payload["episode_order_complete"],
        json!({"official":true,"dvd":true})
    );
}

#[test]
fn a_routing_hint_cannot_supply_the_parent_of_a_live_episode() {
    let (endpoint, server) = server(vec![
        reply("/login", json!({"data":{"token":"fixture"}})),
        reply(
            "/episodes/10/extended",
            json!({"status":"success","data":{"id":10}}),
        ),
    ]);
    let provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, &["series", "episode"], &endpoint)
            .unwrap();
    let request = AcquisitionRequest::new(
        "episode:10",
        TaskRequest {
            key: "episode:10".into(),
            descriptor: TaskDescriptor {
                parent: Some("series:1".into()),
                ..TaskDescriptor::default()
            },
        },
    );
    let acquired = provider.acquire_task(&request).unwrap();
    server.join().unwrap();
    assert!(acquired.records[0].descriptor.parent.is_none());
    assert!(acquired.parents.is_empty());
    assert!(acquired.repair.is_some());
}

#[test]
fn known_episode_metadata_skips_parent_fetch_but_number_changes_verify_orders() {
    let database = Database::start();
    let domains = &["series", "episode"];
    let mut store = PostgresStore::connect(database.url.as_str(), "com.thetvdb", domains).unwrap();
    let season = json!({"id":20,"seriesId":1,"number":1,"type":{"id":1,"type":"official"}});
    let series = series_fixture(1, "official", json!([season]));
    let mut episode = json!({"id":10,"seriesId":1,"number":1,"seasonNumber":1,"name":"Old title","seasons":[season]});
    let bootstrap = run_order_fixture(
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
                ordered_fixture(1, json!([episode])),
            ),
            reply(
                "/episodes?page=0",
                json!({"status":"success","data":[{"id":10,"seriesId":1}],"links":{"next":null}}),
            ),
            reply(
                "/episodes/10/extended",
                json!({"status":"success","data":episode}),
            ),
        ],
    );
    assert_eq!(bootstrap.requests, 5);
    let parent_revision = store.get("series:1").unwrap().unwrap().revision;
    let update = json!({"recordType":"episodes","recordId":10,"seriesId":1,"methodInt":2});
    episode["name"] = json!("Corrected title");
    episode["remoteIds"] = json!([{"id":"tt1234","sourceName":"IMDB"}]);
    let metadata = run_order_fixture(
        &mut store,
        domains,
        100001,
        vec![
            updates(update.clone()),
            reply(
                "/episodes/10/extended",
                json!({"status":"success","data":episode}),
            ),
        ],
    );
    assert_eq!(metadata.requests, 2);
    let saved = store.get("episode:10").unwrap().unwrap();
    assert_eq!(saved.payload["name"], "Corrected title");
    assert_eq!(
        store.parents(&["episode:10".into()]).unwrap()["episode:10"],
        "series:1"
    );
    assert_eq!(saved.payload["remoteIds"][0]["id"], "tt1234");
    let parent = store.get("series:1").unwrap().unwrap();
    assert_eq!(parent.revision, parent_revision);
    assert!(
        parent.payload["episode_orders"]["official"][0]
            .get("name")
            .is_none()
    );
    assert_eq!(
        parent.payload["episode_order_details"]["official"]["10"]["name"],
        "Old title"
    );

    episode["number"] = json!(2);
    let structural = run_order_fixture(
        &mut store,
        domains,
        100002,
        vec![
            updates(update),
            reply(
                "/episodes/10/extended",
                json!({"status":"success","data":episode}),
            ),
            reply(
                "/series/1/extended?short=true",
                json!({"status":"success","data":series}),
            ),
            reply(
                "/series/1/episodes/official?page=0",
                ordered_fixture(1, json!([episode])),
            ),
        ],
    );
    assert_eq!(structural.requests, 4);
    assert_eq!(
        store.get("series:1").unwrap().unwrap().payload["episode_orders"]["official"][0]["number"],
        2
    );
}

#[test]
fn full_restart_acquires_the_current_order_after_a_partial_acquisition() {
    let database = Database::start();
    let mut store =
        PostgresStore::connect(database.url.as_str(), "com.thetvdb", &["series"]).unwrap();
    let (endpoint, handle) = server(vec![
        reply("/login", json!({"data":{"token":"fixture"}})),
        reply(
            "/series?page=0",
            json!({"status":"success","data":[{"id":1}],"links":{"next":null}}),
        ),
        reply(
            "/series/1/extended?short=true",
            json!({"status":"success","data":series_fixture(1,"official",json!([{"id":20,"number":1,"type":{"id":1,"type":"official"}}]))}),
        ),
        reply(
            "/series/1/episodes/official?page=0",
            json!({"status":"success","data":{"series":{"id":1},"episodes":[{"id":10,"seriesId":1,"seasonNumber":1,"number":1}]},"links":{"next":"?page=1"}}),
        ),
        Reply {
            status: 403,
            ..reply("/series/1/episodes/official?page=1", Value::Null)
        },
    ]);
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, &["series"], &endpoint).unwrap();
    let interrupted = sync(
        &mut provider,
        &mut store,
        SyncOptions::default(),
        100000,
        |_, _| {},
    );
    assert!(interrupted.is_err());
    let previous = status(&mut store).unwrap().scopes.remove(0).active.unwrap();
    assert_eq!(previous.report.fetched, 2);
    handle.join().unwrap();

    let (endpoint, handle) = server(vec![
        reply("/login", json!({"data":{"token":"fixture"}})),
        reply(
            "/series?page=0",
            json!({"status":"success","data":[{"id":1}],"links":{"next":null}}),
        ),
        reply(
            "/series/1/extended?short=true",
            json!({"status":"success","data":series_fixture(1,"dvd",json!([{"id":21,"number":1,"type":{"id":2,"type":"dvd"}}]))}),
        ),
        reply(
            "/series/1/episodes/dvd?page=0",
            ordered_fixture(
                1,
                json!([{"id":11,"seriesId":1,"seasonNumber":1,"number":7}]),
            ),
        ),
    ]);
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, &["series"], &endpoint).unwrap();
    let current = sync(
        &mut provider,
        &mut store,
        SyncOptions {
            full: true,
            restart: true,
        },
        200000,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();
    assert!(current.report.complete);
    assert_ne!(current.id, previous.id);
    assert_eq!(current.report.fetched, 2);
    let record = store.get("series:1").unwrap().unwrap();
    assert_eq!(record.payload["series"]["defaultSeasonType"], 2);
    assert_eq!(
        record.payload["episode_orders"],
        json!({"dvd":[{"id":11,"seriesId":1,"seasonNumber":1,"number":7}]})
    );
    assert_eq!(store.pending_work().unwrap(), 0);
}

#[test]
fn rejects_invalid_durable_stages_and_parts() {
    let (endpoint, handle) = server(vec![reply("/login", json!({"data":{"token":"fixture"}}))]);
    let mut provider =
        Tvdb::with_fixture_endpoint("fixture".into(), None, &["series"], &endpoint).unwrap();
    let task = TaskRequest {
        key: "series:1".into(),
        descriptor: TaskDescriptor {
            stage: Some(json!({"stage":"changed_episode","show":1,"seasons":[]})),
            ..TaskDescriptor::default()
        },
    };
    let result = provider
        .acquire(&[AcquisitionRequest::new("series:1", task)])
        .unwrap()
        .remove(0);
    assert!(
        result
            .unwrap_err()
            .to_string()
            .contains("Invalid TVDB task stage")
    );
    let piece = trakkin_mappings_source::Acquired {
        part: Some(json!({"kind":"order","order":"official","page":0,"episodes":{},"series":1})),
        ..Default::default()
    };
    assert!(
        provider
            .assemble("series:1", &[piece])
            .unwrap_err()
            .to_string()
            .contains("Invalid TVDB acquisition part")
    );
    assert_eq!(provider.request_counter().unwrap().used(), 1);
    handle.join().unwrap();
}
