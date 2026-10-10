use serde_json::{Value, json};
use trakkin_mappings_source::{
    RunProgress, Source, SyncOptions,
    registry::install,
    status,
    storage::PostgresStore,
    sync,
    testing::{Database, Reply, reply, server},
};

use super::fixtures::{
    BOOTSTRAP_AT, DAY, airing_response, anime_provider, latest_response, media_response,
};
use crate::AniList;

#[test]
fn refresh_budget_is_configurable_and_status_reports_overdue_deadlines() {
    install(&[crate::ANIME]);
    let database = Database::start();
    let mut store = PostgresStore::connect(
        database.url.as_str(),
        "co.anilist",
        crate::CATALOGUE.domains,
    )
    .unwrap();
    let records = [
        json!({"id":1,"status":"RELEASING"}),
        json!({"id":2,"status":"RELEASING"}),
    ];
    let (endpoint, handle) = server(vec![
        latest_response(2),
        reply("MediaBatch", media_response(&records)),
    ]);
    let mut provider = anime_provider(&endpoint);
    let deadline = |provider: &AniList, record: &Value| {
        let key = format!("media:{}", record["id"]);
        provider
            .record_refresh_policy(&key, record)
            .deadline(&key, 100)
            .unwrap()
    };
    let due = records
        .iter()
        .min_by_key(|record| deadline(&provider, record))
        .unwrap();
    sync(
        &mut provider,
        &mut store,
        SyncOptions::default(),
        100,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();
    let scope = status(&mut store).unwrap().scopes.remove(0);
    assert_eq!(scope.overdue_refresh_records, 2);
    assert_eq!(scope.oldest_refresh_due_at, Some(deadline(&provider, due)));

    let (endpoint, handle) = server(vec![
        latest_response(2),
        reply("AiringSchedules", airing_response(false, vec![])),
        reply("MediaBatch", media_response(std::slice::from_ref(due))),
    ]);
    assert!(anime_provider(&endpoint).with_refresh_limit(0).is_err());
    let mut provider = anime_provider(&endpoint).with_refresh_limit(1).unwrap();
    let report = sync(
        &mut provider,
        &mut store,
        SyncOptions::default(),
        100 + 7 * DAY,
        |_, _| {},
    )
    .unwrap()
    .report;
    handle.join().unwrap();
    assert_eq!(report.fetched, 1);
}

#[test]
fn maintenance_rechecks_active_records_and_skips_records_observed_by_the_airing_feed() {
    install(&[crate::ANIME]);
    let database = Database::start();
    let mut store = PostgresStore::connect(
        database.url.as_str(),
        "co.anilist",
        crate::CATALOGUE.domains,
    )
    .unwrap();
    let mut active = json!({"id":1,"type":"ANIME","status":"RELEASING","episodes":9});
    let anime = json!({"id":2,"type":"ANIME","status":"RELEASING"});
    let (endpoint, handle) = server(vec![
        latest_response(5),
        reply(
            "\"ids\":[1,2,3,4,5]",
            media_response(&[
                active.clone(),
                anime.clone(),
                json!({"id":3,"status":"FINISHED"}),
                json!({"id":4,"status":"NOT_YET_RELEASED"}),
                json!({"id":5,"status":"HIATUS"}),
            ]),
        ),
    ]);
    sync(
        &mut anime_provider(&endpoint),
        &mut store,
        SyncOptions::default(),
        BOOTSTRAP_AT,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();

    let now = BOOTSTRAP_AT + 7 * DAY;
    active["episodes"] = json!(10);
    let (endpoint, handle) = server(vec![
        latest_response(5),
        reply(
            "AiringSchedules",
            airing_response(false, vec![json!({"mediaId":2,"airingAt":now})]),
        ),
        reply("\"ids\":[2]", media_response(&[anime])),
        reply("\"ids\":[1]", media_response(&[active])),
    ]);
    let summary = sync(
        &mut anime_provider(&endpoint),
        &mut store,
        SyncOptions::default(),
        now,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();
    assert_eq!(summary.report.requests, 4);
    assert_eq!(summary.report.discovered, 1);
    assert_eq!(summary.report.fetched, 2);
    assert_eq!(summary.report.changed, 1);
    assert_eq!(
        store.get("media:1").unwrap().unwrap().payload["episodes"],
        10
    );
    assert_eq!(store.state().unwrap()["provider"]["after"], 5);
}

#[test]
fn bounded_maintenance_resumes_after_a_failed_batch_without_replaying_discovery() {
    install(&[crate::ANIME]);
    let database = Database::start();
    let mut store = PostgresStore::connect(
        database.url.as_str(),
        "co.anilist",
        crate::CATALOGUE.domains,
    )
    .unwrap();
    let records: Vec<_> = (1..=501)
        .map(|id| json!({"id":id,"status":"RELEASING"}))
        .collect();
    let batch_reply = |batch: &[Value]| reply("MediaBatch", media_response(batch));
    let mut bootstrap = vec![latest_response(501)];
    bootstrap.extend(records.chunks(50).map(batch_reply));
    let (endpoint, handle) = server(bootstrap);
    let mut provider = anime_provider(&endpoint);
    sync(
        &mut provider,
        &mut store,
        SyncOptions::default(),
        BOOTSTRAP_AT,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();
    let revision = store.revision().unwrap();
    let mut due = records;
    let key = |payload: &Value| format!("media:{}", payload["id"]);
    due.sort_by_key(|payload| {
        let key = key(payload);
        (
            provider
                .record_refresh_policy(&key, payload)
                .deadline(&key, BOOTSTRAP_AT),
            key,
        )
    });
    let responses = |batch: &[Value]| {
        let mut records = batch.to_vec();
        records.sort_unstable_by_key(|record| record["id"].as_u64().unwrap());
        batch_reply(&records)
    };

    let now = BOOTSTRAP_AT + 7 * DAY;
    let (endpoint, handle) = server(vec![
        latest_response(501),
        reply("AiringSchedules", airing_response(false, vec![])),
        responses(&due[..50]),
        reply("MediaBatch", json!({"errors":[{"message":"interrupted"}]})),
    ]);
    assert!(
        sync(
            &mut anime_provider(&endpoint),
            &mut store,
            SyncOptions::default(),
            now,
            |_, _| {}
        )
        .is_err()
    );
    handle.join().unwrap();
    let scope = status(&mut store).unwrap().scopes.remove(0);
    assert_eq!(scope.captured_through, Some(now));
    assert_eq!(scope.watermark, Some(BOOTSTRAP_AT));
    let active = scope.active.unwrap();
    assert!(active.report.feed_complete);
    assert_eq!(active.report.fetched, 50);
    assert_eq!(active.report.requests, 4);
    assert_eq!(
        active.report.request_endpoints["POST GraphQL MediaBatch"],
        2
    );
    assert!(matches!(
        active.progress,
        RunProgress::Refresh { remaining: 450 }
    ));

    let (endpoint, handle) = server(due[50..500].chunks(50).map(responses).collect());
    let summary = sync(
        &mut anime_provider(&endpoint),
        &mut store,
        SyncOptions::default(),
        now,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();
    assert_eq!(summary.id, active.id);
    assert!(summary.report.complete);
    assert_eq!(summary.report.discovered, 0);
    assert_eq!(summary.report.fetched, 500);
    assert_eq!(summary.report.requests, 13);
    assert_eq!(
        summary.report.request_endpoints["POST GraphQL MediaBatch"],
        11
    );
    assert_eq!(store.revision().unwrap(), revision);

    let (endpoint, handle) = server(vec![
        latest_response(501),
        reply("AiringSchedules", airing_response(false, vec![])),
        batch_reply(&[]),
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
        SyncOptions::default(),
        now,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();
    assert_eq!(summary.report.fetched, 1);
    assert!(store.get(&key(&due[500])).unwrap().unwrap().deleted);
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
fn maintenance_rechecks_only_records_whose_refresh_is_due() {
    install(&[crate::ANIME]);
    let database = Database::start();
    let mut store = PostgresStore::connect(
        database.url.as_str(),
        "co.anilist",
        crate::CATALOGUE.domains,
    )
    .unwrap();
    let mut anime = json!({"id":1,"status":"RELEASING","episodes":9});
    let (endpoint, handle) = server(vec![
        latest_response(5),
        reply(
            "\"ids\":[1,2,3,4,5]",
            media_response(&[
                anime.clone(),
                json!({"id":2,"status":"FINISHED"}),
                json!({"id":3,"status":"FINISHED"}),
                json!({"id":4,"status":"NOT_YET_RELEASED"}),
                json!({"id":5,"status":"HIATUS"}),
            ]),
        ),
    ]);
    sync(
        &mut anime_provider(&endpoint),
        &mut store,
        SyncOptions::default(),
        BOOTSTRAP_AT,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();

    let now = BOOTSTRAP_AT + 7 * DAY;
    anime["episodes"] = json!(10);
    let (endpoint, handle) = server(vec![
        latest_response(5),
        reply("AiringSchedules", airing_response(false, vec![])),
        reply("\"ids\":[1]", media_response(&[anime])),
    ]);
    let summary = sync(
        &mut anime_provider(&endpoint),
        &mut store,
        SyncOptions::default(),
        now,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();
    assert_eq!(summary.report.requests, 3);
    assert_eq!(summary.report.discovered, 0);
    assert_eq!(summary.report.fetched, 1);
    assert_eq!(summary.report.changed, 1);
    assert_eq!(
        store.get("media:1").unwrap().unwrap().payload["episodes"],
        10
    );
    assert_eq!(store.state().unwrap()["provider"]["after"], 5);
}
