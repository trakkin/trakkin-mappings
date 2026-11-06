use serde_json::{Value, json};
use trakkin_mappings_source::{
    Source,
    testing::{self, FetchPayloads, Reply, fetch, read_request, reply, write_reply},
};

use super::fixtures::{
    batch, detail_request, episode_page, missing_detail, missing_in_batch, provider, record,
    requests, server,
};
use crate::{Media, MyAnimeList};

#[test]
fn authentication_route_errors_and_partial_details_never_become_deletions() {
    for (status, body) in [
        (401, json!({"message":"fixture-server-key"})),
        (404, json!({"type":"ROUTE_NOT_FOUND"})),
        (404, json!({"type":"NotFoundException"})),
        (200, json!({"data":{"mal_id":1,"title":"Partial"}})),
    ] {
        let (endpoint, handle) = server(vec![Reply {
            status,
            body: serde_json::to_vec(&body).unwrap(),
            expected: "/anime/bulk?ids=1&",
        }]);
        let mut source = provider(&endpoint, Media::Anime);
        let error = fetch(&mut source, "anime:1").unwrap_err();
        assert!(!format!("{error:#}").contains("fixture-server-key"));
        handle.join().unwrap();
    }
    let mut source = provider("http://127.0.0.1:1", Media::Anime);
    for key in ["anime:0", "anime:01", "manga:1", "invalid:1"] {
        assert!(fetch(&mut source, key).is_err());
    }
}

#[test]
fn detail_batches_preserve_full_mapping_fields_and_request_order() {
    for media in [Media::Anime, Media::Manga] {
        let domain = media.domain();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let handle = std::thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let (requested_domain, identifiers) = detail_request(&read_request(&mut stream));
                assert_eq!(requested_domain, domain);
                let mut body = batch(domain, &identifiers);
                body["data"].as_array_mut().unwrap().reverse();
                let enrich = |record: &mut Value| {
                    record["approved"] = json!(true);
                    record["external"] =
                        json!([{"name":"AniList","url":format!("https://anilist.co/{domain}/8")}]);
                    record["relations"] = json!([{"relation":"Sequel","entry":[{"mal_id":42,"type":"anime","name":"Next","media_type":"TV","images":{"jpg":{}}}]}]);
                    record["score"] = json!(9);
                    record["images"] =
                        json!({"webp":{"large_image_url":"https://example.test/large.webp"}});
                };
                for row in body["data"].as_array_mut().unwrap() {
                    enrich(&mut row["full"]);
                }
                write_reply(&mut stream, reply("", body), "0");
            }
        });
        let keys: Vec<_> = (1..=32)
            .rev()
            .map(|identifier| format!("{domain}:{identifier}"))
            .collect();
        let mut source = provider(&endpoint, media);
        let records = source
            .fetch_payloads(&requests(
                &keys.iter().map(String::as_str).collect::<Vec<_>>(),
            ))
            .unwrap();
        for (record, identifier) in records.iter().zip((1..=32).rev()) {
            let record = record.as_ref().unwrap();
            assert_eq!(record["mal_id"], identifier);
            assert_eq!(record["approved"], true);
            assert_eq!(
                record["external"][0]["url"],
                format!("https://anilist.co/{domain}/8")
            );
            assert_eq!(record["relations"][0]["entry"][0]["media_type"], "TV");
            assert!(record["relations"][0]["entry"][0].get("images").is_none());
            assert!(record.get("score").is_none());
            assert_eq!(
                record["images"]["webp"]["large_image_url"],
                "https://example.test/large.webp"
            );
        }
        assert_eq!(source.request_counter().unwrap().used(), 2);
        handle.join().unwrap();
    }
}

#[test]
fn missing_batch_ids_are_confirmed_individually() {
    let (endpoint, handle) = testing::server(vec![
        reply(
            "/anime/bulk?ids=",
            missing_in_batch("anime", &[1, 3], &[2, 4]),
        ),
        reply("/anime/bulk?ids=2&", batch("anime", &[2])),
        reply("/anime/bulk?ids=4&", missing_in_batch("anime", &[], &[4])),
        missing_detail("/anime/4/full HTTP"),
    ]);
    let mut source = provider(&endpoint, Media::Anime);
    let records = source
        .fetch_payloads(&requests(&["anime:1", "anime:2", "anime:3", "anime:4"]))
        .unwrap();
    assert_eq!(
        records
            .iter()
            .map(|record| record
                .as_ref()
                .map(|record| record["mal_id"].as_u64().unwrap()))
            .collect::<Vec<_>>(),
        [Some(1), Some(2), Some(3), None]
    );
    assert_eq!(source.request_counter().unwrap().used(), 4);
    assert_eq!(records[0].as_ref().unwrap()["episode_records"], json!([]));
    assert_eq!(records[1].as_ref().unwrap()["episode_records"], json!([]));
    handle.join().unwrap();
}

#[test]
fn manga_fallback_confirms_missing_titles_without_requesting_episodes() {
    let (endpoint, handle) = testing::server(vec![
        reply("/manga/bulk?ids=", missing_in_batch("manga", &[1], &[2, 3])),
        reply(
            "/manga/2/full HTTP",
            json!({"data":{"mal_id":2,"title":"Novel","chapters":12,"volumes":3,"approved":true,"relations":[]}}),
        ),
        missing_detail("/manga/3/full HTTP"),
    ]);
    let records = provider(&endpoint, Media::Manga)
        .fetch_payloads(&requests(&["manga:1", "manga:2", "manga:3"]))
        .unwrap();
    assert_eq!(records[0].as_ref().unwrap()["mal_id"], 1);
    let novel = records[1].as_ref().unwrap();
    assert_eq!(novel["chapters"], 12);
    assert_eq!(novel["volumes"], 3);
    assert!(records[2].is_none());
    handle.join().unwrap();
}

#[test]
fn an_all_missing_bulk_batch_still_requires_individual_confirmation() {
    let (endpoint, handle) = testing::server(vec![
        reply(
            "/anime/bulk?ids=",
            missing_in_batch("anime", &[], &[1, 2, 3]),
        ),
        reply("/anime/bulk?ids=1&", missing_in_batch("anime", &[], &[1])),
        missing_detail("/anime/1/full HTTP"),
        reply("/anime/bulk?ids=2&", missing_in_batch("anime", &[], &[2])),
        reply("/anime/2/full HTTP", record(2)),
        reply(
            "/anime/2/episodes?page=1",
            episode_page(2, true, json!([{"mal_id":2,"title":"Second"}])),
        ),
        reply(
            "/anime/2/episodes?page=2",
            episode_page(
                2,
                false,
                json!([{"mal_id":1,"title":"First"},{"mal_id":0,"title":"Prologue"}]),
            ),
        ),
        reply("/anime/bulk?ids=3&", missing_in_batch("anime", &[], &[3])),
        missing_detail("/anime/3/full HTTP"),
    ]);
    let mut source = provider(&endpoint, Media::Anime);
    let records = source
        .fetch_payloads(&requests(&["anime:1", "anime:2", "anime:3"]))
        .unwrap();
    assert!(records[0].is_none());
    assert_eq!(records[1].as_ref().unwrap()["mal_id"], 2);
    assert!(records[2].is_none());
    assert_eq!(
        records[1].as_ref().unwrap()["episode_records"],
        json!([{"mal_id":0,"title":"Prologue"},{"mal_id":1,"title":"First"},{"mal_id":2,"title":"Second"}])
    );
    assert_eq!(records[1].as_ref().unwrap()["episodes"], 12);
    assert_eq!(source.request_counter().unwrap().used(), 9);
    handle.join().unwrap();
}

#[test]
fn singleton_fallback_rejects_invalid_episode_pages_before_returning_live_details() {
    for final_page in [
        episode_page(2, false, json!([])),
        episode_page(3, true, json!([{"mal_id":2}])),
        episode_page(2, false, json!([{"mal_id":1}])),
        json!({"data":[{"mal_id":2}]}),
    ] {
        let (endpoint, handle) = testing::server(vec![
            reply("/anime/bulk?ids=1&", missing_in_batch("anime", &[], &[1])),
            reply("/anime/1/full HTTP", record(1)),
            reply(
                "/anime/1/episodes?page=1",
                episode_page(2, true, json!([{"mal_id":1}])),
            ),
            reply("/anime/1/episodes?page=2", final_page),
        ]);
        let mut source = provider(&endpoint, Media::Anime);
        assert!(fetch(&mut source, "anime:1").is_err());
        handle.join().unwrap();
    }
}

#[test]
fn malformed_detail_batches_fail_without_fallbacks() {
    let valid = batch("anime", &[1, 2, 3]);
    let mut invalid = Vec::new();
    let mut body = valid.clone();
    body.as_object_mut().unwrap().remove("data");
    invalid.push((200, body));

    for data in [
        Value::Null,
        json!([]),
        batch("anime", &[1, 2])["data"].clone(),
        batch("anime", &[1, 2, 2])["data"].clone(),
        batch("anime", &[1, 2, 4])["data"].clone(),
        json!([Value::Null]),
    ] {
        let mut body = valid.clone();
        body["data"] = data;
        invalid.push((200, body));
    }
    for missing in [
        Value::Null,
        json!([2]),
        json!([4]),
        json!(["3"]),
        json!([-3]),
        json!([3, 3]),
    ] {
        let mut body = batch("anime", &[1, 2]);
        body["missing_ids"] = missing;
        invalid.push((200, body));
    }
    for full in [
        record(4)["data"].clone(),
        json!({"mal_id":1,"title":"Partial","approved":true}),
        json!({"mal_id":1,"title":"Missing approval","relations":[]}),
        Value::Null,
    ] {
        let mut body = valid.clone();
        body["data"][0]["full"] = full;
        invalid.push((200, body));
    }
    for collection in [
        Value::Null,
        json!({}),
        json!([{"title":"Without an ID"}]),
        json!([{"mal_id":-1}]),
        json!([{"mal_id":"0"}]),
        json!([{"mal_id":0},{"mal_id":0}]),
        json!([{"mal_id":1},{"mal_id":1}]),
    ] {
        let mut body = valid.clone();
        body["data"][0]["episodes"] = collection;
        invalid.push((200, body));
    }
    let mut body = valid.clone();
    body["data"][0].as_object_mut().unwrap().remove("episodes");
    invalid.push((200, body));
    invalid.push((404, json!({"type":"ROUTE_NOT_FOUND"})));
    invalid.push((401, json!({"message":"fixture-server-key"})));
    for (status, body) in invalid {
        let (endpoint, handle) = testing::server(vec![Reply {
            status,
            expected: "/anime/bulk?ids=1%2C2%2C3&",
            body: serde_json::to_vec(&body).unwrap(),
        }]);
        let mut source = provider(&endpoint, Media::Anime);
        let error = source
            .fetch_payloads(&requests(&["anime:1", "anime:2", "anime:3"]))
            .unwrap_err();
        assert!(!format!("{error:#}").contains("fixture-server-key"));
        assert_eq!(source.request_counter().unwrap().used(), 1);
        handle.join().unwrap();
    }
}

#[test]
fn bulk_episode_order_is_stable_and_ids_are_scoped_to_the_anime() {
    let mut body = batch("anime", &[1, 2]);
    body.as_object_mut().unwrap().remove("missing_ids");
    let prologue = json!({"mal_id":0,"title":"Prologue"});
    let episode = json!({"mal_id":1,"title":"First","filler":false});
    let late_episode = json!({"mal_id":3,"title":"Third","recap":true});
    body["data"][0]["episodes"] = json!([late_episode, episode, prologue]);
    body["data"][1]["episodes"] = json!([episode]);
    let (endpoint, handle) = testing::server(vec![reply("/anime/bulk?ids=1%2C2&", body)]);
    let mut source = provider(&endpoint, Media::Anime);
    let records = source
        .fetch_payloads(&requests(&["anime:1", "anime:2"]))
        .unwrap();
    assert_eq!(
        records[0].as_ref().unwrap()["episode_records"],
        json!([prologue, episode, late_episode])
    );
    assert_eq!(
        records[1].as_ref().unwrap()["episode_records"],
        json!([episode])
    );
    assert_eq!(source.request_counter().unwrap().used(), 1);
    handle.join().unwrap();
}

#[test]
fn invalid_detail_batches_never_issue_requests() {
    let mut source = provider("http://127.0.0.1:1", Media::Anime);
    assert!(source.fetch_payloads(&[]).unwrap().is_empty());
    for keys in [
        ["anime:1", "anime:1"],
        ["anime:1", "anime:0"],
        ["anime:1", "manga:2"],
        ["anime:1", "anime:02"],
    ] {
        assert!(source.fetch_payloads(&requests(&keys)).is_err());
        assert_eq!(source.request_counter().unwrap().used(), 0);
    }
}

#[test]
#[ignore = "Requires the live Tenrai API and TRAKKIN_MAPPINGS_SOURCE_TENRAI_SERVER_KEY"]
fn live_detail_batches_return_requested_records() {
    let key = std::env::var("TRAKKIN_MAPPINGS_SOURCE_TENRAI_SERVER_KEY").unwrap();
    let mut source = MyAnimeList::new(&key, Media::Anime).unwrap();
    let keys = [
        1, 5, 6, 7, 8, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33,
        43,
    ]
    .map(|identifier| format!("anime:{identifier}"));
    let budget = source.request_counter().unwrap();
    let records = source
        .fetch_payloads(&requests(
            &keys.iter().map(String::as_str).collect::<Vec<_>>(),
        ))
        .unwrap();
    assert_eq!(records.len(), 25);
    for (key, record) in keys.iter().zip(records) {
        let record = record.unwrap();
        assert_eq!(
            record["mal_id"].as_u64().unwrap(),
            key.split_once(':').unwrap().1.parse::<u64>().unwrap()
        );
        assert!(record["relations"].is_array());
    }
    eprintln!("Acquired 25 records with {} HTTP attempts", budget.used());
}

#[test]
#[ignore = "Requires the live Tenrai API and TRAKKIN_MAPPINGS_SOURCE_TENRAI_SERVER_KEY"]
fn live_bulk_matches_individual_details_and_episode_records() {
    let server_key = trakkin_mappings_source::registry::required_env(
        "TRAKKIN_MAPPINGS_SOURCE_TENRAI_SERVER_KEY",
    )
    .unwrap();
    let source = MyAnimeList::new(&server_key, Media::Anime).unwrap();
    source.runtime.block_on(async {
        let missing = i32::MAX as u64;
        let mut anime = source.details(&[1, 21, 11021, missing]).await.unwrap();
        assert!(anime.pop().unwrap().is_none());
        let with_prologue = anime.pop().unwrap().unwrap();
        let long_running = anime.pop().unwrap().unwrap();
        assert!(long_running["episode_records"].as_array().unwrap().len() > 100);
        let mut short = anime.pop().unwrap().unwrap();
        let episodes = short
            .as_object_mut()
            .unwrap()
            .remove("episode_records")
            .unwrap();
        assert_eq!(short, source.detail(1).await.unwrap().unwrap());

        let single = source.anime_episodes(1).await.unwrap();
        let fields = [
            "mal_id",
            "title",
            "title_japanese",
            "title_romanji",
            "aired",
            "duration",
            "filler",
            "recap",
        ];
        let relevant = |rows: &Value| -> Vec<Vec<Value>> {
            rows.as_array()
                .unwrap()
                .iter()
                .map(|row| fields.iter().map(|field| row[*field].clone()).collect())
                .collect()
        };
        assert!(!episodes.as_array().unwrap().is_empty());
        assert_eq!(relevant(&episodes), relevant(&single));
        let paginated = source.anime_episodes(21).await.unwrap();
        assert_eq!(
            relevant(&long_running["episode_records"]),
            relevant(&paginated)
        );
        assert_eq!(
            relevant(&with_prologue["episode_records"]),
            relevant(&source.anime_episodes(11021).await.unwrap())
        );
    });
}
