use std::panic::{AssertUnwindSafe, catch_unwind};

use serde_json::{Value, json};
use trakkin_mappings_source::{
    Mode, Phase, RunProgress, Source, SyncOptions,
    registry::install,
    status,
    storage::{Batch, Commit, PostgresStore},
    sync,
    testing::{Database, Reply, reply, server},
};

use super::fixtures::{
    BOOTSTRAP_AT, DAY, airing_evidence, airing_response, anime_provider, latest_response,
    media_response,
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

    postpone_rolling(&mut store, 100 + 7 * DAY);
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
fn incremental_maintenance_restores_old_ids() {
    install(&[crate::ANIME]);
    let database = Database::start();
    let mut store = PostgresStore::connect(
        database.url.as_str(),
        "co.anilist",
        crate::CATALOGUE.domains,
    )
    .unwrap();
    let restored = json!({"id":1,"type":"ANIME","status":"FINISHED"});
    let (endpoint, handle) = server(vec![
        latest_response(1),
        reply(
            "MediaBatch",
            media_response(std::slice::from_ref(&restored)),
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
        latest_response(0),
        reply(
            "AiringSchedules",
            airing_response(false, vec![json!({"mediaId":1,"airingAt":101})]),
        ),
        reply("MediaBatch", media_response(&[])),
        Reply {
            expected: "MediaDetail",
            status: 404,
            body: br#"{"data":{"Media":null},"errors":[{"status":404}]}"#.to_vec(),
        },
    ]);
    let provider = &mut anime_provider(&endpoint);
    sync(provider, &mut store, SyncOptions::default(), 101, |_, _| {}).unwrap();
    handle.join().unwrap();
    assert!(store.get("media:1").unwrap().unwrap().deleted);

    let (endpoint, handle) = server(vec![
        latest_response(1),
        reply("AiringSchedules", airing_response(false, vec![])),
        reply(
            "\"ids\":[1]",
            media_response(std::slice::from_ref(&restored)),
        ),
    ]);
    let now = 100 + DAY;
    let report = sync(
        &mut anime_provider(&endpoint),
        &mut store,
        SyncOptions::default(),
        now,
        |_, _| {},
    )
    .unwrap()
    .report;
    handle.join().unwrap();
    assert_eq!(report.fetched, 1);
    let record = store.get("media:1").unwrap().unwrap();
    assert!(!record.deleted);
    assert_eq!(record.payload, restored);
    assert_eq!(store.state().unwrap()["provider"]["after"], 1);
}

fn postpone_rolling(store: &mut PostgresStore, completed_at: i64) {
    let mut state = store.state().unwrap();
    state["provider"]["rolling"]["completed_at"] = json!(completed_at);
    store.begin().unwrap();
    store
        .commit(Commit {
            state: &state,
            batch: &Batch::default(),
            seen: &[],
            run_id: "",
        })
        .unwrap();
    store.finish().unwrap();
}

#[test]
fn rolling_daily_budget_scales_with_high_water_mark_and_reconciliation_interval() {
    install(&[crate::ANIME]);
    for (days, expected) in [(180, 1700), (90, 3350)] {
        let (endpoint, handle) = server(vec![
            latest_response(300_000),
            reply("AiringSchedules", airing_response(false, vec![])),
        ]);
        let mut provider = anime_provider(&endpoint)
            .with_reconciliation_days(days)
            .unwrap();
        provider
            .restore(&json!({"after":300000,"rolling":{"after":1000,"completed_at":100}}))
            .unwrap();
        let page = provider
            .discover(Mode::Incremental, Some(100), &Value::Null, 100 + DAY)
            .unwrap();
        assert_eq!(
            page.next.unwrap()["rolling"],
            json!({"after":1000,"through":1000 + expected})
        );
        handle.join().unwrap();
    }
    assert!(
        anime_provider("http://127.0.0.1:1")
            .with_reconciliation_days(0)
            .is_err()
    );
}

#[test]
fn rolling_window_persists_an_old_id_observation_before_materialization() {
    install(&[crate::ANIME]);

    let database = Database::start();
    let mut store = PostgresStore::connect(
        database.url.as_str(),
        "co.anilist",
        crate::CATALOGUE.domains,
    )
    .unwrap();
    let options = SyncOptions::default();
    let latest = json!({"id":3,"status":"FINISHED"});
    let older = json!({"id":1,"status":"FINISHED","description":"Native\u{0}description","title":{"romaji":"Earlier release"}});
    let (endpoint, handle) = server(vec![
        latest_response(3),
        reply(
            "\"ids\":[1,2,3]",
            media_response(std::slice::from_ref(&latest)),
        ),
    ]);
    sync(
        &mut anime_provider(&endpoint),
        &mut store,
        options,
        100,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();
    assert!(store.get("media:1").unwrap().is_none());
    let (endpoint, handle) = server(vec![
        latest_response(3),
        reply("AiringSchedules", airing_response(false, vec![])),
    ]);
    sync(
        &mut anime_provider(&endpoint),
        &mut store,
        options,
        100 + DAY / 2,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();

    let (endpoint, handle) = server(vec![
        latest_response(3),
        reply("AiringSchedules", airing_response(false, vec![])),
        reply("\"ids\":[1,2,3]", media_response(&[older.clone(), latest])),
    ]);
    let now = 100 + DAY;
    let interrupted = catch_unwind(AssertUnwindSafe(|| {
        sync(
            &mut anime_provider(&endpoint),
            &mut store,
            options,
            now,
            |phase, report| {
                if phase == Phase::Fetching && report.requests == 3 {
                    panic!("fixture interruption");
                }
            },
        )
    }));
    assert!(interrupted.is_err());
    handle.join().unwrap();
    assert!(store.get("media:1").unwrap().is_none());
    assert!(store.state().unwrap()["run"].get("batch").is_none());
    assert!(matches!(
        status(&mut store).unwrap().scopes[0]
            .active
            .as_ref()
            .unwrap()
            .progress,
        RunProgress::Batch { .. }
    ));
    let resumed = sync(
        &mut anime_provider("http://127.0.0.1:1"),
        &mut store,
        options,
        now + DAY,
        |_, _| {},
    )
    .unwrap();
    assert_eq!(resumed.report.requests, 3);
    assert_eq!(resumed.report.request_endpoints["POST GraphQL LatestId"], 1);
    assert_eq!(
        resumed.report.request_endpoints["POST GraphQL AiringSchedules"],
        1
    );
    assert_eq!(
        resumed.report.request_endpoints["POST GraphQL MediaBatch"],
        1
    );
    assert_eq!(
        resumed.report.request_reasons["catalogue_reconciliation"],
        1
    );
    assert_eq!(resumed.report.verification_changes, 1);
    assert_eq!(
        resumed.report.acquisition_reasons["catalogue_reconciliation"].changed,
        1
    );
    assert_eq!(store.get("media:1").unwrap().unwrap().payload, older);
    assert!(store.get("media:2").unwrap().is_none());
    let state = store.state().unwrap();
    assert_eq!(
        state["provider"],
        json!({"after":3,"rolling":{"after":3,"completed_at":now}})
    );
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
        reply(
            "AiringEvidence",
            json!({"data":{"Page":{"media":([1, 2].map(|id| json!({"id":id,"airingSchedule":{"pageInfo":{"hasNextPage":false},"nodes":[]}})))}}}),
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
    postpone_rolling(&mut store, now);
    active["episodes"] = json!(10);
    let (endpoint, handle) = server(vec![
        latest_response(5),
        reply(
            "AiringSchedules",
            airing_response(false, vec![json!({"mediaId":2,"airingAt":now})]),
        ),
        reply("\"ids\":[2]", media_response(&[anime])),
        airing_evidence(2, false, vec![]),
        reply("\"ids\":[1]", media_response(&[active])),
        airing_evidence(1, false, vec![]),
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
    assert_eq!(summary.report.requests, 6);
    assert_eq!(
        summary.report.request_endpoints["POST GraphQL AiringEvidence"],
        2
    );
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
    postpone_rolling(&mut store, now);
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
    postpone_rolling(&mut store, now);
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
