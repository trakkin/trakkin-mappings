use std::collections::BTreeMap;

use serde_json::{Value, json};
use trakkin_mappings_source::{
    Acquired, AcquisitionRequest, Source, SyncOptions, TaskDescriptor, TaskRequest,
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

fn acquire(provider: &mut Tmdb, request: AcquisitionRequest) -> Acquired {
    provider.acquire(&[request]).unwrap().remove(0).unwrap()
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
}

#[test]
fn rejects_invalid_durable_stages_and_parts() {
    let endpoint = "http://127.0.0.1:1";
    let mut provider =
        Tmdb::with_fixture_endpoints("fixture".into(), &["tv"], endpoint, endpoint).unwrap();
    for stage in [
        Value::Null,
        json!({"stage":"order"}),
        json!({"stage":"season","show":1,"number":1,"id":10,"typo":null}),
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
            .assemble("tv:1", &[piece], &mut Default::default())
            .unwrap_err()
            .to_string()
            .contains("Invalid TMDB acquisition part")
    );
    assert_eq!(provider.request_counter().unwrap().used(), 0);
}
