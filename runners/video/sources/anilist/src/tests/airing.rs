use serde_json::{Value, json};
use trakkin_mappings_source::{
    Mode, Source,
    registry::install,
    testing::{self, reply, server},
};

use super::fixtures::{
    airing_response, anime_provider, dirty_keys, discover_incremental, latest_response,
    media_response, payload,
};

#[test]
fn incremental_pages_refresh_existing_airings_before_cached_new_ids() {
    install(&[crate::ANIME]);
    let (endpoint, handle) = server(vec![
        latest_response(12),
        reply(
            "\"after\":790399",
            airing_response(
                false,
                vec![
                    json!({"mediaId":1,"airingAt":790400}),
                    json!({"mediaId":12,"airingAt":2000010}),
                    json!({"mediaId":1,"airingAt":2000000}),
                ],
            ),
        ),
        reply("\"ids\":[1]", media_response(&[json!({"id":1})])),
        reply("\"ids\":[11,12]", media_response(&[json!({"id":12})])),
    ]);
    let mut provider = anime_provider(&endpoint);
    provider.restore(&json!({"after":10})).unwrap();
    let existing = provider
        .discover(Mode::Incremental, Some(2000000), &Value::Null, 2000010)
        .unwrap();
    assert_eq!(dirty_keys(&existing), vec!["media:1"]);
    assert_eq!(provider.checkpoint(), json!({"after":10}));
    assert_eq!(
        testing::fetch(&mut provider, "media:1").unwrap(),
        Some(json!({"id":1}))
    );
    let new = provider
        .discover(
            Mode::Incremental,
            Some(2000000),
            &existing.next.unwrap(),
            2000010,
        )
        .unwrap();
    assert_eq!(dirty_keys(&new), vec!["media:12"]);
    assert!(new.next.is_none());
    assert_eq!(provider.checkpoint(), json!({"after":12}));
    assert_eq!(payload(&new, "media:12"), &json!({"id":12}));
    handle.join().unwrap();
}

#[test]
fn airing_refresh_does_not_advance_new_id_discovery() {
    install(&[crate::ANIME]);
    let (endpoint, handle) = server(vec![
        latest_response(12),
        reply(
            "AiringSchedules",
            airing_response(false, vec![json!({"mediaId":12,"airingAt":2000000})]),
        ),
        reply(
            "\"ids\":[11,12]",
            media_response(&[json!({"id":11}), json!({"id":12})]),
        ),
    ]);
    let mut provider = anime_provider(&endpoint);
    provider.restore(&json!({"after":10})).unwrap();
    let first = provider
        .discover(Mode::Incremental, Some(2000000), &Value::Null, 2000010)
        .unwrap();
    assert!(first.changes.is_empty());
    assert_eq!(provider.checkpoint(), json!({"after":10}));
    let second = provider
        .discover(
            Mode::Incremental,
            Some(2000000),
            &first.next.unwrap(),
            2000010,
        )
        .unwrap();
    assert_eq!(dirty_keys(&second), vec!["media:11", "media:12"]);
    assert_eq!(provider.checkpoint(), json!({"after":12}));
    assert!(second.next.is_none());
    handle.join().unwrap();
}

#[test]
fn sync_covers_long_gaps_since_previous_success() {
    install(&[crate::ANIME]);
    let (endpoint, handle) = server(vec![
        latest_response(1),
        reply(
            "\"after\":790399",
            airing_response(false, vec![json!({"mediaId":1,"airingAt":2000001})]),
        ),
    ]);
    let mut provider = anime_provider(&endpoint);
    provider.restore(&json!({"after":1})).unwrap();
    let page = provider
        .discover(Mode::Incremental, Some(2000000), &Value::Null, 4000000)
        .unwrap();
    assert_eq!(dirty_keys(&page), vec!["media:1"]);
    assert_eq!(provider.checkpoint(), json!({"after":1}));
    handle.join().unwrap();
}

#[test]
fn empty_checkpoint_starts_id_discovery_at_zero() {
    install(&[crate::ANIME]);
    let (endpoint, handle) = server(vec![
        latest_response(1),
        reply("AiringSchedules", airing_response(false, vec![])),
        reply("\"ids\":[1]", media_response(&[json!({"id":1})])),
    ]);
    let mut provider = anime_provider(&endpoint);
    provider.restore(&Value::Null).unwrap();
    let page = discover_incremental(&mut provider, 100, 200).unwrap();
    assert_eq!(dirty_keys(&page), vec!["media:1"]);
    assert_eq!(provider.checkpoint(), json!({"after":1}));
    handle.join().unwrap();
}

#[test]
fn airing_pages_deduplicate_ids_and_follow_successors() {
    install(&[crate::ANIME]);
    let (endpoint, handle) = server(vec![
        latest_response(2),
        reply(
            "\"page\":1",
            airing_response(true, vec![json!({"mediaId":1,"airingAt":100})]),
        ),
        reply(
            "\"page\":2",
            airing_response(
                false,
                vec![
                    json!({"mediaId":1,"airingAt":100}),
                    json!({"mediaId":2,"airingAt":200}),
                ],
            ),
        ),
    ]);
    let mut provider = anime_provider(&endpoint);
    provider.restore(&json!({"after":2})).unwrap();
    let page = provider
        .discover(Mode::Incremental, Some(100), &Value::Null, 200)
        .unwrap();
    assert_eq!(dirty_keys(&page), vec!["media:1", "media:2"]);
    assert!(page.next.is_none());
    handle.join().unwrap();
}

#[test]
fn airing_windows_split_before_exceeding_pagination_depth() {
    install(&[crate::ANIME]);
    let schedule = json!({"mediaId":1,"airingAt":5});
    let mut replies = vec![latest_response(2)];
    replies.extend((1..=100).map(|_| {
        reply(
            "AiringSchedules",
            airing_response(true, vec![schedule.clone()]),
        )
    }));
    replies.extend([
        reply("\"before\":6", airing_response(false, vec![schedule])),
        reply(
            "\"after\":5",
            airing_response(false, vec![json!({"mediaId":2,"airingAt":6})]),
        ),
    ]);
    let (endpoint, handle) = server(replies);
    let mut provider = anime_provider(&endpoint);
    provider.restore(&json!({"after":2})).unwrap();
    let page = provider
        .discover(Mode::Incremental, Some(0), &Value::Null, 10)
        .unwrap();
    assert_eq!(dirty_keys(&page), vec!["media:1", "media:2"]);
    handle.join().unwrap();
}

#[test]
fn unsplittable_airing_window_fails_instead_of_skipping_events() {
    install(&[crate::ANIME]);
    let schedule = json!({"mediaId":1,"airingAt":0});
    let mut replies = vec![latest_response(0)];
    replies.extend((1..=100).map(|_| {
        reply(
            "AiringSchedules",
            airing_response(true, vec![schedule.clone()]),
        )
    }));
    let (endpoint, handle) = server(replies);
    let mut provider = anime_provider(&endpoint);
    assert_eq!(
        provider
            .discover(Mode::Incremental, Some(0), &Value::Null, 0)
            .unwrap_err()
            .to_string(),
        "AniList airing events exceed pagination depth within one second"
    );
    handle.join().unwrap();
}

#[test]
fn malformed_or_out_of_window_airings_fail() {
    install(&[crate::ANIME]);
    for body in [
        json!({"data":{"Page":{"airingSchedules":[]}}}),
        json!({"data":{"Page":{"pageInfo":{"hasNextPage":true},"airingSchedules":[]}}}),
        airing_response(false, vec![json!({"mediaId":1,"airingAt":790399})]),
        airing_response(false, vec![json!({"mediaId":1,"airingAt":2000011})]),
        airing_response(false, vec![json!({"mediaId":1})]),
    ] {
        let (endpoint, handle) = server(vec![latest_response(0), reply("AiringSchedules", body)]);
        let mut provider = anime_provider(&endpoint);
        assert!(
            provider
                .discover(Mode::Incremental, Some(2000000), &Value::Null, 2000010)
                .is_err()
        );
        handle.join().unwrap();
    }
}
