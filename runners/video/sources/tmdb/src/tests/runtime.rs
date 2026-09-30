use std::collections::BTreeMap;

use serde_json::{Value, json};
use trakkin_mappings_source::{
    SyncOptions,
    storage::{Batch, Commit, PostgresStore, Update},
    sync,
    testing::{self, Database, reply, server},
};

use crate::Tmdb;

fn seed(database: &Database, domains: &[&str], records: BTreeMap<String, Update>) -> PostgresStore {
    let mut store =
        PostgresStore::connect(database.url.as_str(), "org.themoviedb", domains).unwrap();
    store.begin().unwrap();
    store
        .commit(Commit {
            state: &json!({"version":1,"watermark":172800}),
            batch: &Batch { updates: records },
            seen: &[],
            run_id: "seed",
        })
        .unwrap();
    store
}

#[test]
fn movie_details_retain_alternative_titles_translations_and_external_ids() {
    let payload: Value = json!({
        "id":1,"title":"English title","original_title":"Original title",
        "alternative_titles":{"titles":[{"iso_3166_1":"US","title":"Alternative title"}]},
        "translations":{"translations":[{"iso_639_1":"fr","data":{"title":"Titre français"}}]},
        "external_ids":{"imdb_id":"tt0000001","wikidata_id":"Q1"}
    });
    let (endpoint, handle) = server(vec![reply(
        "/movie/1?append_to_response=external_ids%2Calternative_titles%2Ctranslations",
        payload.clone(),
    )]);
    let mut provider = Tmdb::with_endpoints("fixture".into(), &endpoint, &endpoint).unwrap();
    assert_eq!(
        testing::fetch(&mut provider, "movie:1").unwrap(),
        Some(payload)
    );
    handle.join().unwrap();
}

#[test]
fn sync_preserves_embedded_nulls_in_native_payloads() {
    let database = Database::start();
    let mut store = seed(&database, &["movie"], BTreeMap::new());
    let payload = json!({
        "id":1,
        "title":"Before\u{0000}After",
        "overview":"Unicode 日本語 \u{1f3ac} and a literal \\u0000",
        "translations":{"translations":[{"data":{"title":"Un\u{0000}titre"}}]},
        "external_ids":{"imdb_id":"tt0000001"},
        "custom\u{0000}key":["\u{0000}",null,"\\u0000"]
    });
    let (endpoint, handle) = server(vec![
        reply(
            "/movie/changes?",
            json!({"results":[{"id":1}],"total_pages":1}),
        ),
        reply("/movie/1?", payload.clone()),
    ]);
    let mut provider = Tmdb::with_endpoints("fixture".into(), &endpoint, &endpoint).unwrap();
    let result = sync(
        &mut provider,
        &mut store,
        SyncOptions::default(),
        200000,
        |_, _| {},
    )
    .unwrap();
    handle.join().unwrap();
    assert!(result.report.complete);
    assert_eq!(result.report.changed, 1);
    assert_eq!(result.report.requests, 2);
    let record = store.get("movie:1").unwrap().unwrap();
    assert_eq!(record.payload, payload);
    assert_eq!(
        record.hash,
        trakkin_mappings_source::content_hash(&payload).unwrap()
    );
    assert_eq!(store.validate().unwrap(), 1);
}
