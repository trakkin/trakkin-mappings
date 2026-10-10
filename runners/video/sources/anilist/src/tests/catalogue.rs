use std::panic::{AssertUnwindSafe, catch_unwind};

use serde_json::{Value, json};
use trakkin_mappings_source::{
    Discovery, Mode, Phase, Source, SyncOptions,
    registry::install,
    status,
    storage::PostgresStore,
    sync,
    testing::{self, Database, Reply, reply, server},
};

use super::fixtures::{
    airing_response, anime_provider, dirty_keys, discover_incremental, latest_response,
    media_response, payload,
};
use crate::{AniList, IDS_PER_PAGE};

#[test]
fn full_sync_replays_a_cached_partial_page_without_recounting_committed_records() {
    install(&[crate::ANIME]);
    let database = Database::start();
    let options = SyncOptions::default();
    let first: Vec<_> = (1..=50).map(|id| json!({"id":id})).collect();
    let last: Vec<_> = (51..=65).map(|id| json!({"id":id})).collect();
    let (endpoint, handle) = server(vec![
        latest_response(65),
        reply("\"ids\":[1,2", media_response(&first)),
    ]);
    let mut provider = anime_provider(&endpoint);
    let mut store = PostgresStore::connect(
        database.url.as_str(),
        "co.anilist",
        crate::CATALOGUE.domains,
    )
    .unwrap();
    let interrupted = catch_unwind(AssertUnwindSafe(|| {
        sync(&mut provider, &mut store, options, 100, |phase, report| {
            if phase == Phase::Committed && report.fetched == 50 {
                panic!("fixture interruption");
            }
        })
    }));
    assert!(interrupted.is_err());
    handle.join().unwrap();
    let pending = status(&mut store).unwrap().scopes.remove(0).active.unwrap();
    assert_eq!(pending.report.fetched, 50);
    assert_eq!(store.inspect("", 100, false).unwrap().len(), 50);
    drop(provider);
    let (endpoint, handle) = server(vec![reply("\"ids\":[51,52", media_response(&last))]);
    let mut provider = anime_provider(&endpoint);
    let summary = sync(&mut provider, &mut store, options, 200, |_, _| {}).unwrap();
    assert_eq!(summary.id, pending.id);
    assert_eq!(summary.started_at, 100);
    assert!(summary.report.complete);
    assert_eq!(summary.report.discovered, 65);
    assert_eq!(summary.report.fetched, 65);
    assert_eq!(store.inspect("", 100, false).unwrap().len(), 65);
    assert_eq!(status(&mut store).unwrap().scopes[0].watermark, Some(100));
    handle.join().unwrap();
}

#[test]
fn cached_full_discovery_still_confirms_deletions_during_reconciliation() {
    install(&[crate::ANIME]);
    let database = Database::start();
    let mut store = PostgresStore::connect(
        database.url.as_str(),
        "co.anilist",
        crate::CATALOGUE.domains,
    )
    .unwrap();
    let (endpoint, handle) = server(vec![
        latest_response(2),
        reply(
            "\"ids\":[1,2]",
            media_response(&[json!({"id":1}), json!({"id":2})]),
        ),
    ]);
    sync(
        &mut anime_provider(&endpoint),
        &mut store,
        SyncOptions::default(),
        100,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();
    let (endpoint, handle) = server(vec![
        latest_response(3),
        reply(
            "\"ids\":[1,2,3]",
            media_response(&[json!({"id":2}), json!({"id":3})]),
        ),
        reply("\"ids\":[1]", media_response(&[])),
        Reply {
            status: 404,
            expected: "MediaDetail",
            body: serde_json::to_vec(&json!({"errors":[{"status":404}],"data":{"Media":null}}))
                .unwrap(),
        },
    ]);
    let summary = sync(
        &mut anime_provider(&endpoint),
        &mut store,
        SyncOptions {
            full: true,
            ..Default::default()
        },
        200,
        |_, _| {},
    )
    .unwrap();
    assert!(summary.report.complete);
    assert!(store.get("media:1").unwrap().unwrap().deleted);
    assert!(!store.get("media:2").unwrap().unwrap().deleted);
    assert!(!store.get("media:3").unwrap().unwrap().deleted);
    handle.join().unwrap();
}

#[test]
fn invalid_checkpoints_cursors_and_time_windows_fail_without_requests() {
    install(&[crate::ANIME]);
    let mut provider = anime_provider("http://127.0.0.1:1");
    for checkpoint in [
        json!({}),
        json!({"after":-1}),
        json!({"after":2147483648_u64}),
        json!({"after":1,"through":2}),
        json!({"unexpected":1}),
        json!("invalid"),
    ] {
        assert!(provider.restore(&checkpoint).is_err());
    }
    for cursor in [
        json!({}),
        json!({"after":10}),
        json!({"through":20}),
        json!({"after":0,"through":null}),
        json!({"after":-1}),
        json!({"after":2147483648_u64}),
        json!({"page":1}),
        json!({"after":10,"through":10}),
        json!({"after":10,"through":9}),
    ] {
        assert!(provider.discover(Mode::Full, None, &cursor, 100).is_err());
    }
    for (watermark, until) in [(-1, 100), (100, 99), (100, i32::MAX as i64)] {
        assert!(
            provider
                .discover(Mode::Incremental, Some(watermark), &Value::Null, until)
                .is_err()
        );
    }
    assert!(
        provider
            .discover(Mode::Incremental, Some(100), &json!({"page":1}), 200)
            .is_err()
    );
}

#[test]
fn catalogue_keeps_scanning_across_sparse_and_empty_windows() {
    install(&[crate::ANIME]);
    let (endpoint, handle) = server(vec![
        latest_response(10001),
        reply(
            "\"ids\":[1,2",
            media_response(&[json!({"id":1}), json!({"id":50})]),
        ),
        reply("\"ids\":[5001,5002", media_response(&[])),
        reply("\"ids\":[10001]", media_response(&[json!({"id":10001})])),
    ]);
    let mut provider = anime_provider(&endpoint);
    let first = provider
        .discover(Mode::Full, None, &Value::Null, 100)
        .unwrap();
    assert_eq!(dirty_keys(&first), vec!["media:1", "media:50"]);
    assert_eq!(payload(&first, "media:50")["id"], 50);
    assert_eq!(payload(&first, "media:1")["id"], 1);
    let empty = provider
        .discover(Mode::Full, None, &first.next.unwrap(), 100)
        .unwrap();
    assert!(empty.changes.is_empty());
    let last = provider
        .discover(Mode::Full, None, &empty.next.unwrap(), 100)
        .unwrap();
    assert_eq!(dirty_keys(&last), vec!["media:10001"]);
    assert!(last.next.is_none());
    assert_eq!(provider.checkpoint()["after"], 10001);
    handle.join().unwrap();
}

#[test]
fn full_pages_advance_to_the_last_record_regardless_of_the_successor_flag() {
    install(&[crate::ANIME]);
    for has_next in [true, false] {
        let mut records: Vec<_> = (1..=49).map(|id| json!({"id":id})).collect();
        records.push(json!({"id":68}));
        let mut body = media_response(&records);
        body["data"]["Page"]["pageInfo"]["hasNextPage"] = json!(has_next);
        let (endpoint, handle) = server(vec![
            latest_response(70),
            reply("MediaBatch", body),
            reply("\"ids\":[69,70]", media_response(&[json!({"id":70})])),
        ]);
        let mut provider = anime_provider(&endpoint);
        let first = provider
            .discover(Mode::Full, None, &Value::Null, 100)
            .unwrap();
        assert_eq!(first.changes.len(), 50);
        assert_eq!(payload(&first, "media:68")["id"], 68);
        let last = provider
            .discover(Mode::Full, None, &first.next.unwrap(), 100)
            .unwrap();
        assert_eq!(dirty_keys(&last), vec!["media:70"]);
        assert!(last.next.is_none());
        handle.join().unwrap();
    }
}

#[test]
fn full_final_pages_can_finish_through_an_empty_trailing_query() {
    install(&[crate::ANIME]);
    let cover = json!({"extraLarge":"https://s4.anilist.co/cover.jpg","color":"#123456"});
    let records: Vec<_> = (1..=50)
        .map(|id| json!({"id":id,"coverImage":cover}))
        .collect();
    let (endpoint, handle) = server(vec![
        latest_response(52),
        reply("MediaBatch", media_response(&records)),
        reply("\"ids\":[51,52]", media_response(&[])),
    ]);
    let mut provider = anime_provider(&endpoint);
    let first = provider
        .discover(Mode::Full, None, &Value::Null, 100)
        .unwrap();
    assert_eq!(first.changes.len(), 50);
    assert_eq!(payload(&first, "media:1")["coverImage"], cover);
    let last = provider
        .discover(Mode::Full, None, &first.next.unwrap(), 100)
        .unwrap();
    assert!(last.changes.is_empty());
    assert!(last.next.is_none());
    assert_eq!(provider.checkpoint()["after"], 52);
    handle.join().unwrap();
}

#[test]
fn advancing_discovery_preserves_the_observation_on_the_previous_page() {
    install(&[crate::ANIME]);
    let first: Vec<_> = (1..=50).map(|id| json!({"id":id})).collect();
    let changed = json!({"id":1,"title":{"romaji":"Updated"}});
    let (endpoint, handle) = server(vec![
        latest_response(51),
        reply("\"ids\":[1,2", media_response(&first)),
        reply("\"ids\":[51]", media_response(&[json!({"id":51})])),
        reply(
            "\"ids\":[1]",
            media_response(std::slice::from_ref(&changed)),
        ),
    ]);
    let mut provider = anime_provider(&endpoint);
    let page = provider
        .discover(Mode::Full, None, &Value::Null, 100)
        .unwrap();
    let next = provider
        .discover(Mode::Full, None, page.next.as_ref().unwrap(), 100)
        .unwrap();
    assert_eq!(payload(&page, "media:1"), &json!({"id":1}));
    assert_eq!(
        testing::fetch(&mut provider, "media:1").unwrap(),
        Some(changed)
    );
    assert_eq!(payload(&next, "media:51"), &json!({"id":51}));
    handle.join().unwrap();
}

#[test]
fn catalogue_covers_dense_windows_past_the_page_depth_limit() {
    install(&[crate::ANIME]);
    let mut replies = vec![latest_response(14050)];
    for first in (1..=14050).step_by(50) {
        let media: Vec<_> = (first..first + 50).map(|id| json!({"id":id})).collect();
        replies.push(reply("MediaBatch", media_response(&media)));
    }
    let (endpoint, handle) = server(replies);
    let mut provider = anime_provider(&endpoint);
    let mut cursor = Value::Null;
    let mut discovered = 0;
    loop {
        let page = provider.discover(Mode::Full, None, &cursor, 100).unwrap();
        assert_eq!(page.changes.len(), 50);
        discovered += page.changes.len();
        assert!(
            page.changes
                .iter()
                .all(|change| matches!(change.action, Discovery::Observe { .. }))
        );
        let Some(next) = page.next else { break };
        cursor = next;
    }
    assert_eq!(discovered, 14050);
    assert_eq!(provider.checkpoint()["after"], 14050);
    handle.join().unwrap();
}

#[test]
fn catalogue_freezes_upper_boundary_without_losing_later_ids() {
    install(&[crate::ANIME]);
    let (endpoint, handle) = server(vec![
        latest_response(1),
        reply("\"ids\":[1]", media_response(&[json!({"id":1})])),
        latest_response(2),
        reply("AiringSchedules", airing_response(false, vec![])),
        reply("\"ids\":[2]", media_response(&[json!({"id":2})])),
    ]);
    let mut provider = anime_provider(&endpoint);
    let first = provider
        .discover(Mode::Full, None, &Value::Null, 100)
        .unwrap();
    assert_eq!(dirty_keys(&first), vec!["media:1"]);
    assert_eq!(provider.checkpoint()["after"], 1);
    let second = discover_incremental(&mut provider, 100, 200).unwrap();
    assert_eq!(dirty_keys(&second), vec!["media:2"]);
    handle.join().unwrap();
}

#[test]
fn checkpoint_round_trip_continues_incremental_discovery() {
    install(&[crate::ANIME]);
    let (endpoint, handle) = server(vec![
        latest_response(1),
        reply("AiringSchedules", airing_response(false, vec![])),
        reply("\"ids\":[1]", media_response(&[json!({"id":1})])),
        latest_response(2),
        reply("AiringSchedules", airing_response(false, vec![])),
        reply("\"ids\":[2]", media_response(&[json!({"id":2})])),
    ]);
    let mut provider = anime_provider(&endpoint);
    provider.restore(&Value::Null).unwrap();
    let page = discover_incremental(&mut provider, 100, 200).unwrap();
    assert_eq!(dirty_keys(&page), vec!["media:1"]);

    let checkpoint = provider.checkpoint();
    assert_eq!(checkpoint["after"], 1);
    drop(provider);
    let mut provider = anime_provider(&endpoint);
    provider.restore(&checkpoint).unwrap();
    let page = discover_incremental(&mut provider, 200, 300).unwrap();
    assert_eq!(dirty_keys(&page), vec!["media:2"]);
    assert_eq!(provider.checkpoint()["after"], 2);
    handle.join().unwrap();
}

#[test]
fn empty_catalogue_finishes_without_requesting_an_id_page() {
    install(&[crate::ANIME]);
    let (endpoint, handle) = server(vec![latest_response(0)]);
    let mut provider = anime_provider(&endpoint);
    let page = provider
        .discover(Mode::Full, None, &Value::Null, 100)
        .unwrap();
    assert!(page.changes.is_empty());
    assert!(page.next.is_none());
    assert_eq!(provider.checkpoint()["after"], 0);
    handle.join().unwrap();
}

#[test]
fn invalid_catalogue_boundaries_fail_without_advancing_the_checkpoint() {
    install(&[crate::ANIME]);
    for body in [
        json!({"data":{}}),
        json!({"data":{"Media":{}}}),
        json!({"data":{"Media":{"id":0}}}),
        json!({"data":{"Media":{"id":2147483648_u64}}}),
        json!({"data":{"Media":{"id":1}},"errors":[{"status":403}]}),
    ] {
        let (endpoint, handle) = server(vec![reply("LatestId", body)]);
        let mut provider = anime_provider(&endpoint);
        provider.restore(&json!({"after":10})).unwrap();
        assert!(
            provider
                .discover(Mode::Full, None, &Value::Null, 100)
                .is_err()
        );
        assert_eq!(provider.checkpoint()["after"], 10);
        handle.join().unwrap();
    }
}

#[test]
fn catalogue_rejects_missing_pages_and_invalid_records() {
    install(&[crate::ANIME]);
    let mut unexpected = media_response(&[]);
    unexpected["data"]["Page"]["media"] = json!([{"id":5001}]);
    for body in [
        json!({"data":{}}),
        unexpected,
        media_response(&[json!({"id":1}), json!({"id":1})]),
        media_response(&[json!({"id":2}), json!({"id":1})]),
        media_response(&(1..=51).map(|id| json!({"id":id})).collect::<Vec<_>>()),
        json!({"data":{"Page":{"media":[{"id":1}]}}}),
        json!({"data":{"Page":{"media":[],"pageInfo":{"hasNextPage":null}}}}),
        json!({"data":{"Page":{"media":[],"pageInfo":{"hasNextPage":true}}}}),
        json!({"data":{"Page":{"media":[{"id":1}],"pageInfo":{"hasNextPage":true}}}}),
        json!({"errors":[{"status":403}],"data":{"Page":{"media":[],"pageInfo":{"hasNextPage":false}}}}),
    ] {
        let (endpoint, handle) = server(vec![latest_response(6000), reply("Page(", body)]);
        let mut provider = anime_provider(&endpoint);
        assert!(
            provider
                .discover(Mode::Full, None, &Value::Null, 100)
                .is_err()
        );
        assert_eq!(provider.checkpoint()["after"], 0);
        handle.join().unwrap();
    }
}

#[test]
#[ignore = "Requires the live AniList API"]
fn live_catalogue_returns_distinct_records_with_the_requested_fields() {
    let now = chrono::Utc::now().timestamp();
    let mut provider = AniList::new().unwrap();
    let mut cursor = Some(Value::Null);
    let mut seen = std::collections::BTreeSet::new();
    while seen.len() <= IDS_PER_PAGE {
        let current = cursor.expect("catalogue ended before a second page of records");
        let page = provider.discover(Mode::Full, None, &current, now).unwrap();
        for change in &page.changes {
            let key = change.key();
            let record = payload(&page, key);
            assert_eq!(key, format!("media:{}", record["id"].as_u64().unwrap()));
            assert_eq!(record["type"], "ANIME");
            for field in ["title", "relations", "externalLinks"] {
                assert!(record.get(field).is_some(), "{field}");
            }
            assert!(record.get("nextAiringEpisode").is_some());
            assert!(seen.insert(key.to_owned()));
        }
        cursor = page.next;
    }
}
