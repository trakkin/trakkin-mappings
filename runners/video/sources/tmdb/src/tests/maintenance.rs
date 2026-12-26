use std::collections::BTreeMap;

use serde_json::{Value, json};
use trakkin_mappings_source::{
    Acquired, AcquisitionIntent, AcquisitionRequest, ChangeWindow, Source, SyncOptions,
    TaskDescriptor, TaskRequest, content_hash,
    storage::{Batch, Commit, PostgresStore, Update},
    sync,
    testing::{Database, Reply, reply, server},
};

use super::fixtures::export;
use crate::Tmdb;

fn show() -> Value {
    json!({"id":1,"name":"Updated","number_of_seasons":2,"number_of_episodes":2,"seasons":[
        {"id":10,"season_number":1,"episode_count":1,"name":"First","vote_average":7.0},
        {"id":20,"season_number":2,"episode_count":1,"name":"Second","vote_average":8.0}
    ],"external_ids":{"tvdb_id":42},"alternative_titles":{"results":[{"title":"Alternate"}]},
    "translations":{"translations":[{"iso_639_1":"ja","data":{"name":"Translated"}}]}})
}

fn signature(record: &Value) -> String {
    let mut seasons: Vec<_> = record["seasons"].as_array().unwrap().iter().map(|season| {
        json!({"id":season["id"],"season_number":season["season_number"],"episode_count":season["episode_count"]})
    }).collect();
    seasons.sort_by_key(|season| {
        (
            season["season_number"].as_u64().unwrap(),
            season["id"].as_u64().unwrap(),
        )
    });
    content_hash(&json!({"seasons":seasons,"number_of_seasons":record["number_of_seasons"],"number_of_episodes":record["number_of_episodes"]})).unwrap()
}

fn request(key: &str, stage: Option<Value>) -> AcquisitionRequest {
    AcquisitionRequest::new(
        "tv:1",
        TaskRequest {
            key: key.into(),
            descriptor: TaskDescriptor {
                stage,
                parent: (key != "tv:1").then(|| "tv:1".into()),
                ..TaskDescriptor::default()
            },
        },
    )
}

fn known(record: &Value) -> AcquisitionRequest {
    let mut request = request("tv:1", None);
    request.stored = Some(json!({}));
    request
        .task
        .descriptor
        .requirements
        .windows
        .insert(ChangeWindow {
            from: Some(86400),
            until: 259200,
        });
    request
        .task
        .descriptor
        .metadata
        .insert("hierarchy".into(), json!(signature(record)));
    request
}

fn acquire(provider: &mut Tmdb, request: AcquisitionRequest) -> Acquired {
    provider.acquire(&[request]).unwrap().remove(0).unwrap()
}

#[test]
fn actual_metadata_changes_keep_aliases_and_ignore_nonstructural_season_fields() {
    for key in [
        "images",
        "imdb_id",
        "tvdb_id",
        "tvrage_id",
        "network",
        "genres",
    ] {
        let baseline = show();
        let mut current = baseline.clone();
        current["seasons"][0]["vote_average"] = json!(9.0);
        current["seasons"][0]["poster_path"] = json!("new.jpg");
        current["seasons"].as_array_mut().unwrap().reverse();
        current["changes"] = json!({"changes":[{"key":key}]});
        let (endpoint, handle) = server(vec![reply(
            "append_to_response=external_ids%2Calternative_titles%2Ctranslations%2Cchanges",
            current,
        )]);
        let mut provider = Tmdb::with_fixture_endpoints(
            "fixture".into(),
            &["tv", "season", "episode"],
            &endpoint,
            &endpoint,
        )
        .unwrap();
        let piece = acquire(&mut provider, known(&baseline));
        handle.join().unwrap();
        assert!(!piece.reconcile);
        assert!(piece.tasks.is_empty());
        let native = piece.records[0].value.as_ref().unwrap();
        assert_eq!(
            native["alternative_titles"]["results"][0]["title"],
            "Alternate"
        );
        assert_eq!(
            native["translations"]["translations"][0]["data"]["name"],
            "Translated"
        );
        assert!(native.get("changes").is_none());
    }
}

#[test]
fn full_show_acquisition_uses_the_appended_group_listing() {
    let mut current = show();
    current["episode_groups"] = json!({"id":1,"results":[{"id":"alternate","name":"DVD"}]});
    let (endpoint, handle) = server(vec![reply(
        "append_to_response=external_ids%2Calternative_titles%2Ctranslations%2Cepisode_groups",
        current,
    )]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), Tmdb::DOMAINS, &endpoint, &endpoint)
            .unwrap();
    let piece = acquire(&mut provider, request("tv:1", None));
    handle.join().unwrap();
    assert!(piece.reconcile);
    assert_eq!(piece.tasks.len(), 3);
    assert!(
        piece
            .tasks
            .iter()
            .any(|task| task.key == "episode_group:alternate")
    );
    assert_eq!(
        piece.records[0].value.as_ref().unwrap()["episode_groups"]["results"][0]["id"],
        "alternate"
    );
}

fn group_detail(id: &str, name: &str) -> Value {
    json!({"id":id,"name":name,"groups":[{"id":"section","episodes":[{"id":100,"show_id":1}]}]})
}

fn tv_changes_reply() -> Reply {
    reply("/tv/changes", json!({"results":[{"id":1}],"total_pages":1}))
}

#[test]
fn group_updates_do_not_reacquire_canonical_seasons_or_unchanged_group_details() {
    let database = Database::start();
    let domains = ["tv", "season", "episode", "episode_group"];
    let mut store =
        PostgresStore::connect(database.url.as_str(), "org.themoviedb", &domains).unwrap();
    let keep = json!({"id":"keep","name":"DVD"});
    let mut edited = json!({"id":"edited","name":"Production"});
    let mut current = show();
    current["episode_groups"] =
        json!({"results":[keep, edited, {"id":"removed"}, {"id":"unlisted"}]});
    let (endpoint, handle) = server(vec![
        export("tv_series_ids_01_02_1970", &[1]),
        export("adult_tv_series_ids_01_02_1970", &[1]),
        reply("/tv/1?", current.clone()),
        reply(
            "/tv/1/season/1?",
            json!({"id":10,"season_number":1,"episodes":[{"id":100,"episode_number":1}]}),
        ),
        reply(
            "/tv/1/season/2?",
            json!({"id":20,"season_number":2,"episodes":[{"id":200,"episode_number":1}]}),
        ),
        reply(
            "/tv/1/season/1/episode/1?",
            json!({"id":100,"season_number":1,"episode_number":1}),
        ),
        reply(
            "/tv/1/season/2/episode/1?",
            json!({"id":200,"season_number":2,"episode_number":1}),
        ),
        reply("/tv/episode_group/keep", group_detail("keep", "DVD")),
        reply(
            "/tv/episode_group/edited",
            group_detail("edited", "Production"),
        ),
        reply(
            "/tv/episode_group/removed",
            group_detail("removed", "Removed"),
        ),
        reply(
            "/tv/episode_group/unlisted",
            group_detail("unlisted", "Unlisted"),
        ),
    ]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &domains, &endpoint, &endpoint).unwrap();
    sync(
        &mut provider,
        &mut store,
        SyncOptions::default(),
        172800,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();
    let season_revision = store.get("season:10").unwrap().unwrap().revision;

    edited["name"] = json!("Production order");
    current["episode_groups"]["results"] = json!([edited, {"id":"added"}, keep]);
    current["changes"] = json!({"changes":[{"key":"episode_groups","items":[
        {"action":"updated","value":{"id":"edited"}},
        {"action":"added","value":{"id":"added"}},
        {"action":"deleted","original_value":{"id":"removed"}},
    ]}]});
    let (endpoint, handle) = server(vec![
        tv_changes_reply(),
        reply("/tv/1?", current.clone()),
        reply(
            "/tv/episode_group/edited",
            group_detail("edited", "Production order"),
        ),
        reply(
            "/tv/episode_group/added",
            group_detail("added", "Another order"),
        ),
        Reply {
            status: 404,
            ..reply("/tv/episode_group/removed", Value::Null)
        },
        reply(
            "/tv/episode_group/unlisted",
            group_detail("unlisted", "Not in this listing"),
        ),
    ]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &domains, &endpoint, &endpoint).unwrap();
    let report = sync(
        &mut provider,
        &mut store,
        SyncOptions::default(),
        172801,
        |_, _| {},
    )
    .unwrap()
    .report;
    handle.join().unwrap();
    assert_eq!(report.requests, 6);
    assert_eq!(
        store.get("season:10").unwrap().unwrap().revision,
        season_revision
    );
    assert!(store.get("episode_group:removed").unwrap().unwrap().deleted);
    let group = store.get("episode_group:unlisted").unwrap().unwrap();
    assert_eq!(group.payload["name"], "Not in this listing");
    assert_eq!(group.metadata["parent"], "tv:1");
    assert_eq!(
        store.get("episode_group:edited").unwrap().unwrap().payload["name"],
        "Production order"
    );
    current["changes"] = json!({"changes":[{"key":"episode_group","items":[{"action":"updated","value":{"group_id":"section"}}]}]});
    let (endpoint, handle) = server(vec![
        tv_changes_reply(),
        reply("/tv/1?", current),
        reply(
            "/tv/episode_group/edited",
            group_detail("edited", "Production order"),
        ),
        reply(
            "/tv/episode_group/added",
            group_detail("added", "Another order"),
        ),
        reply("/tv/episode_group/keep", group_detail("keep", "DVD")),
        reply(
            "/tv/episode_group/unlisted",
            group_detail("unlisted", "Unlisted"),
        ),
    ]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &domains, &endpoint, &endpoint).unwrap();
    let report = sync(
        &mut provider,
        &mut store,
        SyncOptions::default(),
        172802,
        |_, _| {},
    )
    .unwrap()
    .report;
    handle.join().unwrap();
    assert_eq!(report.requests, 6);
    assert_eq!(
        store.get("season:10").unwrap().unwrap().revision,
        season_revision
    );
}

#[test]
fn full_reconciliation_refreshes_unlisted_groups_only_when_ownership_agrees() {
    let database = Database::start();
    let domains = ["tv", "episode_group"];
    let mut store =
        PostgresStore::connect(database.url.as_str(), "org.themoviedb", &domains).unwrap();
    store.begin().unwrap();
    store
        .commit(Commit {
            state: &json!({"version":1,"watermark":172800}),
            batch: &Batch {
                updates: BTreeMap::from([
                    (
                        "episode_group:unlisted".into(),
                        Update::record(
                            &group_detail("unlisted", "Saved"),
                            json!({"parent":"tv:1","domain":"episode_group"}),
                        )
                        .unwrap(),
                    ),
                    (
                        "episode_group:removed".into(),
                        Update::record(
                            &group_detail("removed", "Saved"),
                            json!({"parent":"tv:1","domain":"episode_group"}),
                        )
                        .unwrap(),
                    ),
                ]),
            },
            seen: &[],
            run_id: "seed",
        })
        .unwrap();
    let (endpoint, handle) = server(vec![
        export("tv_series_ids_01_02_1970", &[1]),
        export("adult_tv_series_ids_01_02_1970", &[1]),
        reply(
            "/tv/1?",
            json!({"id":1,"seasons":[],"episode_groups":{"results":[]}}),
        ),
        reply(
            "/tv/episode_group/unlisted",
            group_detail("unlisted", "Different"),
        ),
        Reply {
            status: 404,
            ..reply("/tv/episode_group/removed", Value::Null)
        },
    ]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &domains, &endpoint, &endpoint).unwrap();
    let report = sync(
        &mut provider,
        &mut store,
        SyncOptions {
            full: true,
            ..SyncOptions::default()
        },
        172801,
        |_, _| {},
    )
    .unwrap()
    .report;
    handle.join().unwrap();
    assert_eq!(report.requests, 5);
    let unlisted = store.get("episode_group:unlisted").unwrap().unwrap();
    assert_eq!(unlisted.payload["name"], "Different");
    let retained_revision = unlisted.revision;
    assert!(store.get("episode_group:removed").unwrap().unwrap().deleted);

    let mut conflicting = group_detail("unlisted", "Still live");
    conflicting["groups"][0]["episodes"][0]["show_id"] = json!(2);
    let (endpoint, handle) = server(vec![
        tv_changes_reply(),
        Reply {
            status: 404,
            ..reply("/tv/1?", Value::Null)
        },
        reply("/tv/episode_group/unlisted", conflicting),
    ]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &domains, &endpoint, &endpoint).unwrap();
    let report = sync(
        &mut provider,
        &mut store,
        SyncOptions::default(),
        172802,
        |_, _| {},
    )
    .unwrap()
    .report;
    handle.join().unwrap();
    assert_eq!(report.requests, 3);
    assert!(store.get("tv:1").unwrap().unwrap().deleted);
    assert_eq!(
        store
            .get("episode_group:unlisted")
            .unwrap()
            .unwrap()
            .revision,
        retained_revision
    );
}

#[test]
fn maintenance_refreshes_only_the_changed_season() {
    let mut current = show();
    current["changes"] = json!({"changes":[{"key":"season","items":[{"value":{"season_id":10}}]}]});
    let (endpoint, handle) = server(vec![reply("/tv/1?", current.clone())]);
    let mut provider = Tmdb::with_fixture_endpoints(
        "fixture".into(),
        &["tv", "season", "episode"],
        &endpoint,
        &endpoint,
    )
    .unwrap();
    let piece = acquire(&mut provider, known(&current));
    handle.join().unwrap();
    assert!(!piece.reconcile);
    assert_eq!(piece.tasks.len(), 1);
    assert_eq!(piece.tasks[0].key, "season:10");
    assert_eq!(
        piece.tasks[0].descriptor.stage,
        Some(json!({"stage":"season","show":1,"number":1,"id":10,"partial":true}))
    );
}

#[test]
fn later_metadata_changes_do_not_hide_an_earlier_episode_move() {
    let mut current = show();
    let mut descriptor = known(&current);
    descriptor.task.descriptor.requirements.windows = [
        ChangeWindow {
            from: Some(86_400),
            until: 2 * 86_400,
        },
        ChangeWindow {
            from: Some(30 * 86_400),
            until: 31 * 86_400,
        },
    ]
    .into();
    current["changes"] = json!({"changes":[{"key":"episode","items":[{
        "original_value":{"episode_id":100,"season_number":1},
        "value":{"episode_id":100,"season_number":2}
    }]}]});
    let (endpoint, handle) = server(vec![
        reply(
            "/tv/1?append_to_response=external_ids%2Calternative_titles%2Ctranslations%2Cchanges&start_date=1970-01-02&end_date=1970-01-03",
            current,
        ),
        reply(
            "/tv/1/changes?start_date=1970-01-31&end_date=1970-02-01",
            json!({"changes":[{"key":"episode","items":[
                {"value":{"episode_id":100}}, {"value":{"episode_id":200}}
            ]}]}),
        ),
    ]);
    let mut provider = Tmdb::with_fixture_endpoints(
        "fixture".into(),
        &["tv", "season", "episode"],
        &endpoint,
        &endpoint,
    )
    .unwrap();
    let acquired = acquire(&mut provider, descriptor);
    handle.join().unwrap();
    assert!(!acquired.reconcile);
    assert_eq!(
        acquired
            .tasks
            .iter()
            .map(|task| task.key.as_str())
            .collect::<Vec<_>>(),
        ["episode:100", "episode:200"]
    );
    let mut moved = known_episode_change();
    moved.task = acquired.tasks.into_iter().next().unwrap();
    let follow_up = acquire(&mut provider, moved);
    assert_eq!(follow_up.tasks[0].key, "season:10");
}

#[test]
fn changed_native_episodes_resolve_to_their_stored_seasons() {
    let mut provider = Tmdb::with_fixture_endpoints(
        "fixture".into(),
        &["tv", "season", "episode"],
        "http://127.0.0.1:1",
        "http://127.0.0.1:1",
    )
    .unwrap();
    let mut base = request(
        "episode:100",
        Some(json!({"stage":"changed_episode","show":1,"seasons":[{"id":10,"number":1}]})),
    );
    base.stored = Some(json!({"parent":"tv:1","season_id":10,"address":"episode:1/1/2"}));
    let piece = acquire(&mut provider, base.clone());
    assert_eq!(piece.tasks.len(), 1);
    assert_eq!(piece.tasks[0].key, "season:10");
    base.task.descriptor.require(AcquisitionIntent::Membership);
    assert_eq!(
        acquire(&mut provider, base.clone()).tasks[0].key,
        "season:10"
    );

    base.task.descriptor.requirements.intents.clear();
    base.task.descriptor.require(AcquisitionIntent::Metadata);
    base.task.descriptor.stage.as_mut().unwrap()["scheduled_seasons"] = json!([10]);
    let already_scheduled = acquire(&mut provider, base.clone());
    assert!(already_scheduled.tasks.is_empty());
    assert!(already_scheduled.records.is_empty());

    base.stored = None;
    base.task.key = "episode:101".into();
    let fallback = acquire(&mut provider, base);
    assert_eq!(fallback.related.len(), 1);
    assert_eq!(fallback.related[0].root, "tv:1");
    assert!(fallback.related[0].descriptor.requires_full());
    assert!(fallback.related[0].descriptor.trigger.parent_move.is_some());
    assert_eq!(provider.request_counter().unwrap().used(), 0);
}

fn known_episode_change() -> AcquisitionRequest {
    let mut task = request(
        "episode:100",
        Some(json!({"stage":"changed_episode","show":1,"seasons":[{"id":10,"number":1}]})),
    );
    task.stored = Some(json!({"parent":"tv:1","season_id":10,"address":"episode:1/1/2"}));
    task.task.descriptor.require(AcquisitionIntent::Metadata);
    task
}

#[test]
fn direct_episode_absence_or_identity_mismatch_requires_parent_verification() {
    for (status, payload) in [
        (404, Value::Null),
        (200, json!({"id":101,"season_number":1,"episode_number":2})),
        (200, json!({"id":100,"season_number":2,"episode_number":2})),
        (
            200,
            json!({"id":100,"show_id":2,"season_number":1,"episode_number":2}),
        ),
    ] {
        let (endpoint, handle) = server(vec![Reply {
            status,
            ..reply("/tv/1/season/1/episode/2?", payload)
        }]);
        let mut provider = Tmdb::with_fixture_endpoints(
            "fixture".into(),
            &["tv", "season", "episode"],
            &endpoint,
            &endpoint,
        )
        .unwrap();
        let piece = acquire(&mut provider, known_episode_change());
        handle.join().unwrap();
        assert!(piece.records.is_empty());
        assert!(piece.part.is_none());
        assert!(piece.tasks.is_empty());
        assert_eq!(piece.related[0].root, "tv:1");
        assert!(piece.related[0].descriptor.requires_full());
    }
}

#[test]
fn direct_episode_without_external_ids_is_not_materialized() {
    let (endpoint, handle) = server(vec![reply(
        "/tv/1/season/1/episode/2?",
        json!({"id":100,"season_number":1,"episode_number":2,"name":"Incomplete response"}),
    )]);
    let mut provider = Tmdb::with_fixture_endpoints(
        "fixture".into(),
        &["tv", "season", "episode"],
        &endpoint,
        &endpoint,
    )
    .unwrap();
    let error = provider
        .acquire(&[known_episode_change()])
        .unwrap()
        .remove(0)
        .unwrap_err();
    handle.join().unwrap();
    assert!(error.to_string().contains("TMDB episode external IDs"));
}

#[test]
fn conservative_refreshes_keep_full_membership_reconciliation() {
    for scenario in [
        "unknown",
        "forced",
        "long",
        "structural",
        "season_absent",
        "episode_paths_inline",
        "incomplete_group_history",
    ] {
        let mut current = show();
        let mut descriptor = known(&current);
        current["changes"] = json!({"changes":[{"key":"name"}]});
        match scenario {
            "unknown" => current["changes"] = json!({"changes":[{"key":"future_field"}]}),
            "forced" => descriptor.task.descriptor.require(AcquisitionIntent::Full),
            "long" => {
                descriptor.task.descriptor.requirements.windows = [ChangeWindow {
                    from: Some(86400),
                    until: 30 * 86400,
                }]
                .into()
            }
            "structural" => current["seasons"][0]["episode_count"] = json!(2),
            "season_absent" => {
                current["changes"] =
                    json!({"changes":[{"key":"season","items":[{"value":{"season_id":999}}]}]})
            }
            "incomplete_group_history" => {
                current["episode_groups"] = json!({"results":[]});
                current["changes"] = json!({"total_pages":2,"changes":[{"key":"episode_group"}]});
            }
            _ => {}
        }
        let domains: &[&str] = match scenario {
            "episode_paths_inline" => &["tv", "episode"],
            "incomplete_group_history" => &["tv", "season", "episode", "episode_group"],
            _ => &["tv", "season", "episode"],
        };
        let (endpoint, handle) = server(vec![reply("/tv/1?", current)]);
        let mut provider =
            Tmdb::with_fixture_endpoints("fixture".into(), domains, &endpoint, &endpoint).unwrap();
        let piece = acquire(&mut provider, descriptor);
        handle.join().unwrap();
        assert!(piece.reconcile, "{scenario}");
        assert_eq!(piece.tasks.len(), 2, "{scenario}");
    }
}

#[test]
fn repair_reacquires_seasons_even_when_the_hierarchy_and_change_history_are_unchanged() {
    let current = show();
    let domains = &["tv", "season", "episode"];
    for explicit in [false, true] {
        let mut request = known(&current);
        request.stored = Some(json!({"hierarchy":signature(&current)}));
        if explicit {
            request.task.descriptor.require(AcquisitionIntent::Full);
        }
        let mut reply_body = current.clone();
        reply_body["changes"] = json!({"changes":[{"key":"name"}]});
        let (endpoint, handle) = server(vec![reply("/tv/1?", reply_body)]);
        let mut provider =
            Tmdb::with_fixture_endpoints("fixture".into(), domains, &endpoint, &endpoint).unwrap();
        let piece = acquire(&mut provider, request);
        handle.join().unwrap();
        assert_eq!(piece.reconcile, explicit);
        assert_eq!(piece.tasks.len(), if explicit { 2 } else { 0 });
    }
}

#[test]
fn incomplete_season_history_falls_back_to_all_episode_details() {
    let episodes: Vec<_> = (1..=3)
        .map(|number| {
            json!({
                "id":100 + number,"episode_number":number,"season_number":1,"show_id":1,
            })
        })
        .collect();
    for (status, history) in [
        (404, Value::Null),
        (
            200,
            json!({"total_pages":2,"changes":[{"key":"episode","items":[{"action":"updated","value":{"episode_id":101,"episode_number":1}}]}]}),
        ),
        (
            200,
            json!({"changes":[{"key":"episode","items":[{"action":"updated","value":{"episode_id":101}}]}]}),
        ),
    ] {
        let (endpoint, handle) = server(vec![
            reply(
                "/tv/1/season/1?",
                json!({"id":10,"season_number":1,"episodes":episodes}),
            ),
            Reply {
                status,
                ..reply("/tv/season/10/changes?", history)
            },
        ]);
        let mut provider = Tmdb::with_fixture_endpoints(
            "fixture".into(),
            &["tv", "season", "episode"],
            &endpoint,
            &endpoint,
        )
        .unwrap();
        let mut task = request(
            "season:10",
            Some(json!({"stage":"season","show":1,"number":1,"id":10,"partial":true})),
        );
        task.task
            .descriptor
            .requirements
            .windows
            .insert(ChangeWindow {
                from: Some(0),
                until: 172800,
            });
        task.members = Some((101..=103).map(|id| format!("episode:{id}")).collect());
        let signatures: BTreeMap<_, _> = episodes
            .iter()
            .map(|episode| (episode["id"].to_string(), content_hash(episode).unwrap()))
            .collect();
        task.stored =
            Some(json!({"parent":"tv:1","address":"season:1/1","episode_listing_v1":signatures}));
        let piece = acquire(&mut provider, task);
        handle.join().unwrap();
        assert!(piece.related.is_empty());
        assert_eq!(piece.tasks.len(), 3);
        assert!(
            piece
                .tasks
                .iter()
                .all(|task| task.key.starts_with("@episode:"))
        );
        assert!(piece.part.unwrap().get("reused").is_none());
    }
}

#[test]
fn empty_season_history_reuses_episodes_with_matching_listing_signatures() {
    let episodes: Vec<_> = (1..=3)
        .map(|number| {
            json!({
                "id":100 + number,"episode_number":number,"season_number":1,"show_id":1,
            })
        })
        .collect();
    let (endpoint, handle) = server(vec![
        reply(
            "/tv/1/season/1?",
            json!({"id":10,"season_number":1,"episodes":episodes}),
        ),
        reply("/tv/season/10/changes?", json!({"changes":[]})),
    ]);
    let mut provider = Tmdb::with_fixture_endpoints(
        "fixture".into(),
        &["tv", "season", "episode"],
        &endpoint,
        &endpoint,
    )
    .unwrap();
    let mut task = request(
        "season:10",
        Some(json!({"stage":"season","show":1,"number":1,"id":10,"partial":true})),
    );
    task.task
        .descriptor
        .requirements
        .windows
        .insert(ChangeWindow {
            from: Some(0),
            until: 172800,
        });
    task.members = Some((101..=103).map(|id| format!("episode:{id}")).collect());
    let signatures: BTreeMap<_, _> = episodes
        .iter()
        .map(|episode| (episode["id"].to_string(), content_hash(episode).unwrap()))
        .collect();
    task.stored =
        Some(json!({"parent":"tv:1","address":"season:1/1","episode_listing_v1":signatures}));
    let piece = acquire(&mut provider, task);
    handle.join().unwrap();
    assert!(piece.related.is_empty());
    assert!(piece.tasks.is_empty());
    assert_eq!(piece.part.unwrap()["reused"], json!([101, 102, 103]));
}

#[test]
fn empty_show_change_history_refreshes_known_seasons_selectively() {
    let mut current = show();
    current["changes"] = json!({"changes":[]});
    let (endpoint, handle) = server(vec![reply("/tv/1?", current.clone())]);
    let mut provider = Tmdb::with_fixture_endpoints(
        "fixture".into(),
        &["tv", "season", "episode"],
        &endpoint,
        &endpoint,
    )
    .unwrap();
    let piece = acquire(&mut provider, known(&current));
    handle.join().unwrap();
    assert!(!piece.reconcile);
    assert_eq!(
        piece
            .tasks
            .iter()
            .map(|task| task.key.as_str())
            .collect::<Vec<_>>(),
        ["season:10", "season:20"]
    );
    for (task, (number, id)) in piece.tasks.iter().zip([(1, 10), (2, 20)]) {
        assert_eq!(
            task.descriptor.stage,
            Some(json!({"stage":"season","show":1,"number":number,"id":id,"partial":true}))
        );
        assert!(!task.descriptor.requirements.windows.is_empty());
    }
}

#[test]
fn missing_appended_group_listing_is_treated_as_an_empty_inventory() {
    let (endpoint, handle) = server(vec![reply(
        "append_to_response=external_ids%2Calternative_titles%2Ctranslations%2Cepisode_groups",
        show(),
    )]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), Tmdb::DOMAINS, &endpoint, &endpoint)
            .unwrap();
    let piece = acquire(&mut provider, request("tv:1", None));
    handle.join().unwrap();
    assert!(piece.reconcile);
    assert_eq!(
        piece
            .tasks
            .iter()
            .map(|task| task.key.as_str())
            .collect::<Vec<_>>(),
        ["season:10", "season:20"]
    );
    assert_eq!(
        piece.records[0].descriptor.metadata["group_signatures"],
        json!({})
    );
}

#[test]
fn newly_listed_episode_saved_under_another_season_requires_show_reconciliation() {
    let endpoint = "http://127.0.0.1:1";
    let mut provider = Tmdb::with_fixture_endpoints(
        "fixture".into(),
        &["tv", "season", "episode"],
        endpoint,
        endpoint,
    )
    .unwrap();
    let mut task = request(
        "@episode:1:1:4",
        Some(json!({"stage":"episode","show":1,"season":1,
        "number":4,"season_id":10,"id":101,"partial":true,"listed_parent_matches":true})),
    );
    assert_eq!(
        provider.acquisition_record_key(&task.task).as_deref(),
        Some("episode:101")
    );
    task.stored = Some(json!({"parent":"tv:1","season_id":20,"address":"episode:1/2/3"}));
    let piece = acquire(&mut provider, task);
    assert!(piece.records.is_empty());
    assert!(piece.related[0].descriptor.requires_full());
    assert_eq!(provider.request_counter().unwrap().used(), 0);
}

#[test]
fn changed_season_absence_schedules_a_required_parent_traversal() {
    let (endpoint, handle) = server(vec![Reply {
        status: 404,
        ..reply("/tv/1/season/1?", Value::Null)
    }]);
    let mut provider = Tmdb::with_fixture_endpoints(
        "fixture".into(),
        &["tv", "season", "episode"],
        &endpoint,
        &endpoint,
    )
    .unwrap();
    let mut task = request(
        "season:10",
        Some(json!({"stage":"season","show":1,"number":1,"id":10,"partial":true})),
    );
    task.members = Some(vec!["episode:100".into()]);
    let piece = acquire(&mut provider, task);
    handle.join().unwrap();
    assert_eq!(piece.related[0].root, "tv:1");
    assert!(piece.related[0].descriptor.requires_full());
    assert!(piece.records.is_empty());
}

fn seeded_store(database: &Database) -> PostgresStore {
    let baseline = show();
    let domains = ["tv", "season", "episode"];
    let mut store =
        PostgresStore::connect(database.url.as_str(), "org.themoviedb", &domains).unwrap();
    store.begin().unwrap();
    store.commit(Commit {
        state:&json!({"version":1,"watermark":172800}),
        batch:&Batch { updates:BTreeMap::from([
            ("tv:1".into(), Update::record(&baseline, json!({"hierarchy":signature(&baseline)})).unwrap()),
            ("season:10".into(), Update::record(&json!({"id":10,"season_number":1,"episodes":[{"id":100,"episode_number":1}]}), json!({"parent":"tv:1","address":"season:1/1"})).unwrap()),
            ("season:20".into(), Update::record(&json!({"id":20,"season_number":2,"episodes":[{"id":200,"episode_number":1}]}), json!({"parent":"tv:1","address":"season:1/2"})).unwrap()),
            ("episode:100".into(), Update::record(&json!({"id":100,"season_number":1,"episode_number":1}), json!({"parent":"tv:1","season_id":10,"address":"episode:1/1/1"})).unwrap()),
            ("episode:200".into(), Update::record(&json!({"id":200,"season_number":2,"episode_number":1}), json!({"parent":"tv:1","season_id":20,"address":"episode:1/2/1"})).unwrap()),
        ])}, seen:&[],run_id:"seed"
    }).unwrap();
    store
}

#[test]
fn selective_season_and_episode_updates_retain_untouched_siblings() {
    for changed in ["season", "episode"] {
        let database = Database::start();
        let domains = ["tv", "season", "episode"];
        let mut store = seeded_store(&database);
        let mut current = show();
        let value = if changed == "season" {
            json!({"season_id":10})
        } else {
            json!({"episode_id":100})
        };
        current["changes"] =
            json!({"changes":[{"key":changed,"items":[{"action":"updated","value":value}]}]});
        let mut replies = vec![
            reply("/tv/changes", json!({"results":[{"id":1}],"total_pages":1})),
            reply("/tv/1?", current),
            reply(
                "/tv/1/season/1/episode/1?",
                json!({"id":100,"episode_number":1,"season_number":1,"name":"Updated episode","external_ids":{"tvdb_id":123,"imdb_id":null}}),
            ),
            export("/tv_series_ids_01_03_1970.json.gz", &[1]),
            export("/adult_tv_series_ids_01_03_1970.json.gz", &[1]),
        ];
        if changed == "season" {
            replies.push(reply(
                "/tv/1/season/1?",
                json!({"id":10,"season_number":1,"episodes":[{"id":100,"episode_number":1,"season_number":1,"show_id":1}]}),
            ));
        }
        let (endpoint, handle) = server(replies);
        let mut provider =
            Tmdb::with_fixture_endpoints("fixture".into(), &domains, &endpoint, &endpoint).unwrap();
        let result = sync(
            &mut provider,
            &mut store,
            SyncOptions::default(),
            259200,
            |_, _| {},
        )
        .unwrap();
        handle.join().unwrap();
        assert!(result.report.complete);
        assert_eq!(
            result.report.requests,
            if changed == "season" { 6 } else { 5 }
        );
        let updated = store.get("episode:100").unwrap().unwrap();
        assert_eq!(updated.payload["name"], "Updated episode");
        assert_eq!(updated.payload["external_ids"]["tvdb_id"], 123);
        assert!(!store.get("episode:200").unwrap().unwrap().deleted);
        assert!(!store.get("season:20").unwrap().unwrap().deleted);
        let season = store.get("season:10").unwrap().unwrap();
        assert_eq!(season.payload["episodes"][0]["id"], 100);
        assert!(season.payload["episodes"][0].get("name").is_none());
        assert!(season.payload["episodes"][0].get("external_ids").is_none());
    }
}

#[test]
fn equal_count_episode_moves_complete_a_required_parent_traversal() {
    let database = Database::start();
    let domains = ["tv", "season", "episode"];
    let mut store = seeded_store(&database);
    let mut current = show();
    current["changes"] =
        json!({"changes":[{"key":"episode","items":[{"value":{"episode_id":100}}]}]});
    let first = json!({"id":10,"season_number":1,"episodes":[{"id":200,"episode_number":1,"season_number":1,"show_id":1}]});
    let second = json!({"id":20,"season_number":2,"episodes":[{"id":100,"episode_number":1,"season_number":2,"show_id":1}]});
    let (endpoint, handle) = server(vec![
        reply("/tv/changes", json!({"results":[{"id":1}],"total_pages":1})),
        reply("/tv/1?", current.clone()),
        reply(
            "/tv/1/season/1/episode/1?",
            json!({"id":200,"episode_number":1,"season_number":1}),
        ),
        reply("/tv/1?", current),
        reply("/tv/1/season/1?", first),
        reply("/tv/1/season/2?", second),
        reply(
            "/tv/1/season/1/episode/1?",
            json!({"id":200,"episode_number":1,"season_number":1}),
        ),
        reply(
            "/tv/1/season/2/episode/1?",
            json!({"id":100,"episode_number":1,"season_number":2}),
        ),
        export("/tv_series_ids_01_03_1970.json.gz", &[1]),
        export("/adult_tv_series_ids_01_03_1970.json.gz", &[1]),
    ]);
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &domains, &endpoint, &endpoint).unwrap();
    let result = sync(
        &mut provider,
        &mut store,
        SyncOptions::default(),
        259200,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();
    assert!(result.report.complete);
    assert_eq!(result.report.requests, 10);
    let moved = store.get("episode:100").unwrap().unwrap();
    assert!(!moved.deleted);
    assert_eq!(moved.metadata["address"], "episode:1/2/1");
    assert_eq!(
        store.get("episode:200").unwrap().unwrap().metadata["address"],
        "episode:1/1/1"
    );
    assert_eq!(
        store.get("season:20").unwrap().unwrap().payload["episodes"][0]["id"],
        100
    );
}

#[test]
fn changed_episode_identity_requires_a_complete_parent_before_reconciliation() {
    for status in [200, 404] {
        let (endpoint, handle) = server(vec![Reply {
            status,
            ..reply(
                "/tv/1/season/1/episode/1?",
                json!({"id":101,"season_number":1,"episode_number":1}),
            )
        }]);
        let mut provider = Tmdb::with_fixture_endpoints(
            "fixture".into(),
            &["tv", "season", "episode"],
            &endpoint,
            &endpoint,
        )
        .unwrap();
        let piece = acquire(
            &mut provider,
            request(
                "@episode:1:1:1",
                Some(json!({"stage":"episode","show":1,"season":1,"number":1,
                    "season_id":10,"id":100,"partial":true,"listed_parent_matches":true})),
            ),
        );
        handle.join().unwrap();
        assert_eq!(piece.related[0].root, "tv:1");
        assert!(piece.related[0].descriptor.requires_full());
        assert!(piece.records.is_empty());
    }
}

#[test]
fn rejects_invalid_durable_stages_and_parts() {
    let endpoint = "http://127.0.0.1:1";
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &["tv"], endpoint, endpoint).unwrap();
    for stage in [
        Value::Null,
        json!({"stage":"order"}),
        json!({"stage":"season","show":1,"number":1,"id":10,"partial":true,"typo":null}),
    ] {
        let result = provider
            .acquire(&[request("tv:1", Some(stage))])
            .unwrap()
            .remove(0);
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("Invalid TMDB task stage")
        );
    }
    let piece = Acquired {
        part: Some(json!({"kind":"series","record":{"id":1}})),
        ..Acquired::default()
    };
    assert!(
        provider
            .assemble("tv:1", &[piece])
            .unwrap_err()
            .to_string()
            .contains("Invalid TMDB acquisition part")
    );
    assert_eq!(provider.request_counter().unwrap().used(), 0);
}
