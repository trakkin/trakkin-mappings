use serde_json::{Value, json};
use trakkin_mappings_source::{
    Mode, Phase, Source, SyncOptions,
    registry::install,
    storage::PostgresStore,
    sync,
    testing::{self, Database, Reply, reply, server},
};

use super::fixtures::{
    BOOTSTRAP_AT, DAY, airing_evidence, airing_response, anime_provider, dirty_keys,
    discover_incremental, latest_response, media_response, payload,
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

#[test]
fn airing_limits_split_only_evidence_and_do_not_block_media_pages() {
    install(&[crate::ANIME]);
    let database = Database::start();
    let mut store = PostgresStore::connect(
        database.url.as_str(),
        "co.anilist",
        crate::CATALOGUE.domains,
    )
    .unwrap();
    let records: Vec<_> = (1..=4)
        .map(|id| {
            json!({
                "id":id,"type":"ANIME","status":if id==4 {"FINISHED"} else {"RELEASING"},
            })
        })
        .collect();
    let complexity = |expected| Reply {
        status: 400,
        expected,
        body: serde_json::to_vec(&json!({"errors":[{"message":"Query is too complex"}]})).unwrap(),
    };
    let (endpoint, handle) = server(vec![
        latest_response(4),
        reply("MediaBatch", media_response(&records)),
        complexity("\"ids\":[1,2,3]"),
        airing_evidence(
            1,
            false,
            vec![json!({"id":101,"episode":1,"airingAt":1000})],
        ),
        complexity("\"ids\":[2,3]"),
        complexity("\"ids\":[2]"),
        reply(
            "\"ids\":[3]",
            json!({"errors":[{"message":"temporary evidence failure"}]}),
        ),
    ]);
    let report = sync(
        &mut anime_provider(&endpoint),
        &mut store,
        SyncOptions::default(),
        100,
        |_, _| {},
    )
    .unwrap()
    .report;
    handle.join().unwrap();
    assert!(report.complete);
    assert_eq!(report.request_endpoints["POST GraphQL AiringEvidence"], 5);
    assert_eq!(
        store.get("media:1").unwrap().unwrap().metadata["airing_prefix"],
        1
    );
    for id in [2, 3] {
        let record = store.get(&format!("media:{id}")).unwrap().unwrap();
        assert!(!record.deleted);
        assert_eq!(record.metadata["airing_evidence"], "unavailable");
        assert!(record.metadata["airing_prefix"].is_null());
    }
    let finished = store.get("media:4").unwrap().unwrap();
    assert_eq!(finished.payload, records[3]);
    assert!(finished.metadata["airing_evidence"].is_null());
}

#[test]
fn failed_airing_evidence_retains_the_established_prefix_until_a_retry_reassesses_it() {
    install(&[crate::ANIME]);
    let database = Database::start();
    let mut store = PostgresStore::connect(
        database.url.as_str(),
        "co.anilist",
        crate::CATALOGUE.domains,
    )
    .unwrap();
    let anime = json!({"id":1,"type":"ANIME","status":"RELEASING","episodes":24});
    let media = || reply("MediaBatch", media_response(std::slice::from_ref(&anime)));
    let evidence = |count| {
        airing_evidence(
            1,
            false,
            (1..=count)
                .map(|episode| json!({"id":episode,"episode":episode,"airingAt":1000+episode}))
                .collect(),
        )
    };
    let mut run = |now, replies| {
        let (endpoint, handle) = server(replies);
        let summary = sync(
            &mut anime_provider(&endpoint),
            &mut store,
            SyncOptions::default(),
            now,
            |_, _| {},
        )
        .unwrap();
        handle.join().unwrap();
        assert!(summary.report.complete);
        let record = store.get("media:1").unwrap().unwrap();
        let due = store.entries(&["media:1".into()]).unwrap()["media:1"]
            .refresh_after
            .unwrap();
        (record, due, summary.report)
    };
    let event = |at| {
        reply(
            "AiringSchedules",
            airing_response(false, vec![json!({"mediaId":1,"airingAt":at})]),
        )
    };
    let no_events = || reply("AiringSchedules", airing_response(false, vec![]));
    let failure = || {
        reply(
            "AiringEvidence",
            json!({"errors":[{"message":"temporary evidence failure"}]}),
        )
    };
    let fingerprint = |record| {
        trakkin_mappings_source::projection::structural_fingerprint("co.anilist", record).unwrap()
    };
    let (established, _, _) = run(
        BOOTSTRAP_AT,
        vec![latest_response(1), media(), evidence(12)],
    );
    assert_eq!(established.metadata["airing_prefix"], 12);
    let failed_at = BOOTSTRAP_AT + 100;
    let (historical, retry, report) = run(
        failed_at,
        vec![latest_response(1), event(failed_at), media(), failure()],
    );
    assert_eq!(historical.payload, anime);
    assert_eq!(historical.metadata["airing_evidence"], "historical");
    assert_eq!(historical.metadata["airing_prefix"], 12);
    assert_eq!(
        historical.metadata["airing_evidence_revision"],
        established.revision
    );
    let reference = "co.anilist://media/1".parse().unwrap();
    let observation =
        trakkin_mappings_source::projection::Observation::project(&reference, &historical).unwrap();
    assert_eq!(
        serde_json::to_value(observation).unwrap()["released"],
        json!({"status":"historical", "units":12, "revision":established.revision})
    );
    assert_eq!(fingerprint(&historical), fingerprint(&established));
    assert_eq!(
        (
            report.changed,
            report.supplemental_failures,
            report.supplemental_recoveries
        ),
        (1, 1, 0)
    );
    assert!((failed_at + 1..=failed_at + 6 * 3600).contains(&retry));

    let (still_historical, retry, report) = run(
        retry,
        vec![latest_response(1), no_events(), media(), failure()],
    );
    assert_eq!(
        still_historical.metadata["airing_evidence_revision"],
        established.revision
    );
    assert_eq!(still_historical.revision, historical.revision);
    assert_eq!(
        (
            report.changed,
            report.supplemental_failures,
            report.supplemental_recoveries
        ),
        (0, 1, 0)
    );
    let (recovered, _, report) = run(
        retry,
        vec![latest_response(1), no_events(), media(), evidence(12)],
    );
    assert!(recovered.metadata["airing_evidence"].is_null());
    assert!(recovered.metadata["airing_evidence_revision"].is_null());
    assert_eq!(fingerprint(&recovered), fingerprint(&established));
    assert_eq!(
        (
            report.changed,
            report.supplemental_failures,
            report.supplemental_recoveries
        ),
        (1, 0, 1)
    );

    let reassessed_at = retry + 100;
    let (reassessed, _, _) = run(
        reassessed_at,
        vec![
            latest_response(1),
            event(reassessed_at),
            media(),
            evidence(9),
        ],
    );
    assert_eq!(reassessed.metadata["airing_prefix"], 9);
    assert_ne!(fingerprint(&reassessed), fingerprint(&established));
    let corrected_at = reassessed_at + 100;
    let mut corrected = anime.clone();
    corrected["episodes"] = json!(8);
    let (conflicting, _, _) = run(
        corrected_at,
        vec![
            latest_response(1),
            event(corrected_at),
            reply("MediaBatch", media_response(&[corrected])),
            failure(),
        ],
    );
    assert_eq!(conflicting.metadata["airing_evidence"], "unavailable");
    assert!(conflicting.metadata["airing_prefix"].is_null());
    assert!(conflicting.metadata["airing_evidence_revision"].is_null());
    let recorded = store
        .changes(&Default::default(), Some(established.revision), 10)
        .unwrap();
    assert_eq!(recorded.records.len(), 1);
    assert_eq!(recorded.records[0].payload, established.payload);
}

#[test]
fn verification_separates_airing_availability_from_primary_payload_changes() {
    install(&[crate::ANIME]);
    let database = Database::start();
    let mut store = PostgresStore::connect(
        database.url.as_str(),
        "co.anilist",
        crate::CATALOGUE.domains,
    )
    .unwrap();
    let anime = json!({"id":1,"type":"ANIME","status":"RELEASING","episodes":12});
    let media = |record: &Value| reply("MediaBatch", media_response(std::slice::from_ref(record)));
    let available = || airing_evidence(1, false, vec![json!({"id":1,"episode":1,"airingAt":1})]);
    let unavailable = || {
        reply(
            "AiringEvidence",
            json!({"errors":[{"message":"airing check failed"}]}),
        )
    };
    let mut run = |days, replies| {
        let (endpoint, handle) = server(replies);
        let report = sync(
            &mut anime_provider(&endpoint),
            &mut store,
            SyncOptions::default(),
            BOOTSTRAP_AT + days * DAY,
            |_, _| {},
        )
        .unwrap()
        .report;
        handle.join().unwrap();
        assert!(report.complete);
        report
    };
    run(0, vec![latest_response(1), media(&anime), available()]);
    let rolling = |record, evidence| {
        vec![
            latest_response(1),
            reply("AiringSchedules", airing_response(false, vec![])),
            media(record),
            evidence,
        ]
    };
    let lost = run(1, rolling(&anime, unavailable()));
    assert_eq!(lost.changed, 1);
    assert_eq!(lost.supplemental_failures, 1);
    assert_eq!(lost.verification_availability_changes, 1);
    assert_eq!(lost.verification_changes, 0);

    let recovered = run(2, rolling(&anime, available()));
    assert_eq!(recovered.supplemental_recoveries, 1);
    assert_eq!(recovered.verification_availability_changes, 1);
    assert_eq!(recovered.verification_changes, 0);

    let mut corrected = anime.clone();
    corrected["title"]["romaji"] = json!("Corrected title");
    let changed = run(3, rolling(&corrected, unavailable()));
    assert_eq!(changed.supplemental_failures, 1);
    assert_eq!(changed.verification_availability_changes, 0);
    assert_eq!(changed.verification_changes, 1);
}

#[test]
fn stable_airing_payload_can_advance_the_persisted_prefix_without_timestamp_revisions() {
    install(&[crate::ANIME]);
    let database = Database::start();
    let mut store = PostgresStore::connect(
        database.url.as_str(),
        "co.anilist",
        crate::CATALOGUE.domains,
    )
    .unwrap();
    let past: Vec<_> = (1..=50)
        .map(|episode| json!({"id":episode,"episode":episode,"airingAt":1000+episode}))
        .collect();
    let future = 3000;
    let record = json!({"id":1,"type":"ANIME","status":"RELEASING","episodes":60,
        "nextAiringEpisode":{"id":52,"episode":52,"airingAt":future+86_400}});
    let replies = || {
        vec![
            latest_response(1),
            reply("MediaBatch", media_response(std::slice::from_ref(&record))),
            airing_evidence(1, true, past.clone()),
            airing_evidence(
                1,
                false,
                vec![json!({"id":51,"episode":51,"airingAt":future})],
            ),
        ]
    };
    let options = SyncOptions {
        full: true,
        restart: false,
    };
    let (endpoint, handle) = server(replies());
    let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        sync(
            &mut anime_provider(&endpoint).with_clock(|| 2000),
            &mut store,
            options,
            100,
            |phase, _| {
                if phase == Phase::Committing {
                    panic!("interrupt after staging native evidence");
                }
            },
        )
    }));
    assert!(interrupted.is_err());
    handle.join().unwrap();
    assert!(store.get("media:1").unwrap().is_none());
    let resume = |store: &mut PostgresStore, now, replies| {
        let (endpoint, handle) = server(replies);
        sync(
            &mut anime_provider(&endpoint).with_clock(|| 4000),
            store,
            options,
            now,
            |_, _| {},
        )
        .unwrap();
        handle.join().unwrap();
        store.get("media:1").unwrap().unwrap()
    };
    let before = resume(&mut store, 150, vec![]);
    assert_eq!(before.metadata["airing_prefix"], 50);
    let now = 150 + DAY;
    let mut rolling = replies();
    rolling.insert(1, reply("AiringSchedules", airing_response(false, vec![])));
    let (endpoint, handle) = server(rolling);
    let report = sync(
        &mut anime_provider(&endpoint).with_clock(|| 4000),
        &mut store,
        SyncOptions::default(),
        now,
        |_, _| {},
    )
    .unwrap()
    .report;
    handle.join().unwrap();
    assert_eq!(report.changed, 0);
    assert_eq!(report.unchanged, 0);
    assert_eq!(report.metadata_structure_changes, 1);
    assert_eq!(report.verification_changes, 1);
    assert_eq!(
        report.acquisition_reasons["catalogue_reconciliation"].changed,
        1
    );
    let after = store.get("media:1").unwrap().unwrap();
    assert_eq!(after.payload, before.payload);
    assert_eq!(after.hash, before.hash);
    assert_eq!(after.metadata["airing_prefix"], 51);
    assert!(after.revision > before.revision);
    let fingerprint = |record| {
        trakkin_mappings_source::projection::structural_fingerprint("co.anilist", record).unwrap()
    };
    assert_ne!(fingerprint(&before), fingerprint(&after));
    assert_eq!(
        resume(&mut store, now + 100, replies()).revision,
        after.revision
    );
}
