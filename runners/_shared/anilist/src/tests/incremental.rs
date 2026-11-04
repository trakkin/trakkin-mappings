use serde_json::json;
use trakkin_mappings_source::{
    Mode, SyncOptions,
    registry::install,
    status,
    storage::PostgresStore,
    sync,
    testing::{Database, reply, server},
};

use super::fixtures::{airing_response, anime_provider, latest_response, media_response};

#[test]
fn incremental_sync_resumes_new_id_pages_without_repeating_airings_or_the_head_lookup() {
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

    let new: Vec<_> = (3..=52).map(|id| json!({"id":id})).collect();
    let (endpoint, handle) = server(vec![
        latest_response(120),
        reply(
            "AiringSchedules",
            airing_response(false, vec![json!({"mediaId":1,"airingAt":150})]),
        ),
        reply("\"ids\":[1]", media_response(&[json!({"id":1})])),
        reply("\"ids\":[3,4", media_response(&new)),
        reply(
            "\"ids\":[53,54",
            json!({"errors":[{"message":"fixture interruption"}]}),
        ),
    ]);
    let mut provider = anime_provider(&endpoint);
    assert!(
        sync(
            &mut provider,
            &mut store,
            SyncOptions::default(),
            200,
            |_, _| {}
        )
        .is_err()
    );
    handle.join().unwrap();
    let pending = status(&mut store).unwrap().scopes.remove(0).active.unwrap();
    assert_eq!(pending.report.fetched, 51);
    drop(provider);

    let middle: Vec<_> = (53..=102).map(|id| json!({"id":id})).collect();
    let last: Vec<_> = (103..=120).map(|id| json!({"id":id})).collect();
    let (endpoint, handle) = server(vec![
        reply("\"ids\":[53,54", media_response(&middle)),
        reply("\"ids\":[103,104", media_response(&last)),
    ]);
    let summary = sync(
        &mut anime_provider(&endpoint),
        &mut store,
        SyncOptions::default(),
        300,
        |_, _| {},
    )
    .unwrap();
    assert_eq!(summary.id, pending.id);
    assert_eq!(summary.mode, Mode::Incremental);
    assert_eq!(summary.started_at, 200);
    assert_eq!(summary.report.fetched, 119);
    assert!(summary.report.complete);
    assert_eq!(store.inspect("", 200, false).unwrap().len(), 120);
    handle.join().unwrap();
}
