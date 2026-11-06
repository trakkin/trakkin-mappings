use std::{
    net::TcpListener,
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use trakkin_mappings_source::{
    Source,
    registry::install,
    testing::{self, FetchPayloads, Reply, reply, server},
};

use super::fixtures::{
    airing_response, anime_provider, dirty_keys, discover_incremental, latest_response,
    media_response, payload,
};
use crate::{AniList, Media};

#[test]
fn each_query_and_rate_limit_retry_gets_its_own_pacing_slot() {
    install(&[crate::ANIME]);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        for reply in [
            latest_response(1),
            reply("AiringSchedules", airing_response(false, vec![])),
            Reply {
                status: 429,
                expected: "MediaBatch",
                body: b"{}".to_vec(),
            },
            reply("MediaBatch", media_response(&[json!({"id":1})])),
        ] {
            let (mut stream, _) = listener.accept().unwrap();
            let request = testing::read_request(&mut stream);
            assert!(request.contains(reply.expected), "{request}");
            let (_, body) = request.split_once("\r\n\r\n").unwrap();
            let body: Value = serde_json::from_str(body).unwrap();
            if body["operationName"] == "MediaBatch" {
                assert_eq!(body["variables"]["type"], "ANIME");
                assert_eq!(body["variables"]["ids"], json!([1]));
            }
            testing::write_reply(&mut stream, reply, "0");
        }
    });

    let interval = Duration::from_millis(10);
    let mut provider =
        AniList::with_endpoint_and_interval(Media::Anime, &endpoint, interval).unwrap();
    let started = Instant::now();
    let discovered = discover_incremental(&mut provider, 100, 200).unwrap();
    assert_eq!(dirty_keys(&discovered), vec!["media:1"]);
    assert_eq!(payload(&discovered, "media:1"), &json!({"id":1}));
    assert!(started.elapsed() >= interval * 3);
    handle.join().unwrap();
}

#[test]
fn mixed_fetches_preserve_request_order_after_failure() {
    install(&[crate::ANIME]);
    let (endpoint, handle) = server(vec![
        reply("\"ids\":[2,1]", json!({"errors":[{"status":403}]})),
        reply(
            "\"ids\":[2,1]",
            media_response(&[json!({"id":1}), json!({"id":2})]),
        ),
    ]);
    let mut provider = anime_provider(&endpoint);
    let requests: Vec<_> = [2, 1]
        .into_iter()
        .map(|id| trakkin_mappings_source::FetchRequest {
            key: format!("media:{id}"),
            descriptor: json!({}),
        })
        .collect();
    assert!(provider.fetch(&requests).is_err());
    assert_eq!(
        provider.fetch_payloads(&requests).unwrap(),
        vec![Some(json!({"id":2})), Some(json!({"id":1}))]
    );
    handle.join().unwrap();
}

#[test]
fn payload_pages_are_bounded_and_use_disjoint_first_pages() {
    install(&[crate::ANIME]);
    let media: Vec<_> = (1..=551).map(|media_id| json!({"id":media_id})).collect();
    let (endpoint, handle) = server(
        media
            .chunks(50)
            .map(|chunk| reply("MediaBatch", media_response(chunk)))
            .collect(),
    );
    let mut provider = anime_provider(&endpoint);
    assert_eq!(provider.fetch_batch_size(), 50);
    let keys: Vec<_> = (1..=551)
        .map(|media_id| format!("media:{media_id}"))
        .collect();
    assert_eq!(
        testing::fetch_many(&mut provider, &keys).unwrap().len(),
        551
    );
    handle.join().unwrap();
}

#[test]
fn single_and_bulk_fetches_preserve_native_relationships() {
    install(&[crate::ANIME]);
    let record = json!({
        "id":1, "type":"ANIME", "bannerImage":"https://example.org/banner.png",
        "nextAiringEpisode":{"id":123,"episode":2,"airingAt":1800000000},
        "externalLinks":[{"id":124,"site":"Official Site","url":"https://example.org"}],
        "relations":{"edges":[{"id":10,"relationType":"ADAPTATION","node":{"id":2,"type":"MANGA"}}]},
    });
    let (endpoint, handle) = server(vec![
        reply("MediaBatch", media_response(std::slice::from_ref(&record))),
        reply("MediaBatch", media_response(std::slice::from_ref(&record))),
    ]);
    let mut provider = anime_provider(&endpoint);
    assert_eq!(
        testing::fetch(&mut provider, "media:1").unwrap().unwrap(),
        record
    );
    assert_eq!(
        testing::fetch_many(&mut provider, &["media:1".into()]).unwrap()["media:1"],
        Some(record)
    );
    handle.join().unwrap();
}

#[test]
fn batch_omissions_require_individual_confirmation() {
    install(&[crate::ANIME]);
    let (endpoint, handle) = server(vec![
        reply("MediaBatch", media_response(&[json!({"id":2})])),
        Reply {
            status: 404,
            expected: "MediaDetail",
            body: serde_json::to_vec(&json!({"errors":[{"status":404}],"data":{"Media":null}}))
                .unwrap(),
        },
    ]);
    let mut provider = anime_provider(&endpoint);
    let records =
        testing::fetch_many(&mut provider, &["media:2".into(), "media:1".into()]).unwrap();
    assert!(records["media:1"].is_none());
    assert_eq!(records["media:2"], Some(json!({"id":2})));
    handle.join().unwrap();
}

#[test]
fn omitted_batch_record_can_still_exist() {
    install(&[crate::ANIME]);
    let (endpoint, handle) = server(vec![
        reply("MediaBatch", media_response(&[])),
        reply("MediaDetail", json!({"data":{"Media":{"id":1}}})),
    ]);
    let mut provider = anime_provider(&endpoint);
    assert_eq!(
        testing::fetch_many(&mut provider, &["media:1".into()]).unwrap()["media:1"],
        Some(json!({"id":1}))
    );
    handle.join().unwrap();
}

#[test]
fn pages_reject_errors_unexpected_ids_duplicates_and_missing_data() {
    install(&[crate::ANIME]);
    for body in [
        json!({"errors":[{"message":"failed"}],"data":{"Page":{"media":[]}}}),
        json!({"data":{"Page":{"media":[{"id":999}]}}}),
        json!({"data":{"Page":{"media":[{"id":1},{"id":1}]}}}),
        json!({"data":{"Page":{}}}),
    ] {
        let (endpoint, handle) = server(vec![reply("MediaBatch", body)]);
        let mut provider = anime_provider(&endpoint);
        assert!(testing::fetch_many(&mut provider, &["media:1".into()]).is_err());
        handle.join().unwrap();
    }
}

#[test]
fn complexity_rejection_fails_without_retry() {
    install(&[crate::ANIME]);
    let (endpoint, handle) = server(vec![Reply {
        status: 400,
        expected: "MediaBatch",
        body: serde_json::to_vec(
            &json!({"errors":[{"message":"Max query complexity exceeded"}],"data":null}),
        )
        .unwrap(),
    }]);
    let mut provider = anime_provider(&endpoint);
    let keys: Vec<_> = (1..=51)
        .map(|media_id| format!("media:{media_id}"))
        .collect();
    let error = testing::fetch_many(&mut provider, &keys).unwrap_err();
    assert!(error.is::<crate::client::QueryComplexity>());
    handle.join().unwrap();
}

#[test]
fn invalid_and_duplicate_fetch_keys_fail_without_requests() {
    install(&[crate::ANIME]);
    let mut provider = anime_provider("http://127.0.0.1:1");
    for key in [
        "movie:1",
        "media:0",
        "media:-1",
        "media:01",
        "media:2147483648",
    ] {
        assert!(testing::fetch(&mut provider, key).is_err());
        assert!(testing::fetch_many(&mut provider, &[key.into()]).is_err());
    }
    assert!(testing::fetch_many(&mut provider, &["media:1".into(), "media:1".into()]).is_err());
    assert!(testing::fetch_many(&mut provider, &[]).unwrap().is_empty());
}

#[test]
fn requires_confirmed_missing_media_before_tombstoning() {
    install(&[crate::ANIME]);
    let (endpoint, handle) = server(vec![
        reply("MediaBatch", media_response(&[])),
        Reply {
            status: 404,
            expected: "MediaDetail",
            body: serde_json::to_vec(&json!({"errors":[{"status":404}],"data":{"Media":null}}))
                .unwrap(),
        },
        reply("MediaBatch", media_response(&[])),
        Reply {
            status: 404,
            expected: "MediaDetail",
            body: serde_json::to_vec(&json!({"errors":[{"status":401}],"data":{"Media":null}}))
                .unwrap(),
        },
        reply("MediaBatch", media_response(&[])),
        reply(
            "MediaDetail",
            json!({"errors":[{"message":"failed"}],"data":{"Media":null}}),
        ),
        reply("MediaBatch", media_response(&[])),
        reply("MediaDetail", json!({"data":{"Media":{"id":999}}})),
    ]);
    let mut provider = anime_provider(&endpoint);
    assert!(testing::fetch(&mut provider, "media:1").unwrap().is_none());
    assert!(testing::fetch(&mut provider, "media:2").is_err());
    assert!(testing::fetch(&mut provider, "media:3").is_err());
    assert!(testing::fetch(&mut provider, "media:4").is_err());
    handle.join().unwrap();
}
