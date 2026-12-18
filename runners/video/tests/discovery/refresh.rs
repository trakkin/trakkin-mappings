use serde_json::json;
use trakkin_mappings_corpus::testing::Repository;
use trakkin_mappings_source::{
    storage::rebuild_native,
    testing::{Database, publish_source},
};

use super::{initialize_collection, proposals, publish_catalogs};
use crate::RUNNER;

#[test]
fn identifier_refresh_reconsiders_both_link_buckets_and_matches_rebuild() {
    trakkin_mappings_source::registry::install(RUNNER.sources);
    let database = Database::start();
    let url = database.url.as_str();
    let fixture = Repository::init();
    initialize_collection(&fixture);
    publish_catalogs(url);
    let cli = RUNNER.cli(url);
    cli(&[
        "corpus",
        "index",
        "--corpus",
        fixture.root().to_str().unwrap(),
    ]);
    let propose = || cli(&["discovery", "propose"]);
    let original = propose();
    assert_eq!(original["identifiers_rebuilt"], true);
    assert_eq!(original["rules"]["identifier"]["candidates"], 2);
    for (id, n) in [("tt0000011", 1), ("tt0000009", 2)] {
        publish_source(
            url,
            "org.themoviedb",
            &["movie"],
            &[(
                "movie:8",
                json!({"id":8,"title":"Rivage lointain","imdb_id":id}),
                json!({}),
            )],
        );
        let incremental = propose();
        assert_eq!(incremental["identifiers_rebuilt"], false);
        assert_eq!(incremental["identifier_pairs_refreshed"], n - 1);
        assert_eq!(incremental["incremental"], true);
        assert!(incremental["items"].as_u64().unwrap() < original["items"].as_u64().unwrap());
        assert_eq!(incremental["rules"]["identifier"]["candidates"], n - 1);
        let queued = proposals::versions(url);
        rebuild_native(url, "org.themoviedb").unwrap();
        let full = propose();
        assert_eq!(full["identifiers_rebuilt"], true);
        assert_eq!(full["rules"]["identifier"]["candidates"], n);
        assert_eq!(incremental["digest"], full["digest"]);
        assert_eq!(queued, proposals::versions(url));
        assert!(
            incremental["changes"].as_array().unwrap().len()
                < full["changes"].as_array().unwrap().len()
        );
    }
}

#[test]
fn title_and_date_changes_recompute_competitors_without_touching_unrelated_groups() {
    trakkin_mappings_source::registry::install(RUNNER.sources);
    let database = Database::start();
    let url = database.url.as_str();
    let fixture = Repository::init();
    initialize_collection(&fixture);
    publish_catalogs(url);
    let cli = RUNNER.cli(url);
    cli(&[
        "corpus",
        "index",
        "--corpus",
        fixture.root().to_str().unwrap(),
    ]);
    let original = cli(&["discovery", "propose"]);
    let mut changed = Vec::new();
    for (title, date) in [
        ("Different", "2020-05-02"),
        ("ファースト・ラン", "2025-01-01"),
    ] {
        publish_source(
            url,
            "com.thetvdb",
            &["series"],
            &[(
                "series:3",
                json!({
                    "series":{"id":3,"name":title,"firstAired":date,"seasonTypes":[{"id":1,"type":"native"}]},
                    "episode_orders":{"native":[{"id":4,"seasonNumber":1,"number":1},{"id":5,"seasonNumber":2,"number":1}]},
                    "episode_order_complete":{"native":true}
                }),
                json!({}),
            )],
        );
        let delta = cli(&["discovery", "propose"]);
        let queued = proposals::versions(url);
        let rebuilt = cli(&["discovery", "propose", "--full"]);
        assert_eq!(delta["incremental"], true);
        assert_eq!(rebuilt["incremental"], false);
        assert!(delta["items"].as_u64().unwrap() < rebuilt["items"].as_u64().unwrap());
        assert_eq!(delta["digest"], rebuilt["digest"]);
        assert_eq!(queued, proposals::versions(url));
        changed.push(delta["digest"].clone());
    }
    assert_ne!(changed[0], original["digest"]);
    assert_eq!(changed[1], original["digest"]);
    let head = cli(&["discovery", "propose"])["pins"]["com.thetvdb"]
        .as_i64()
        .unwrap();
    publish_source(
        url,
        "com.thetvdb",
        &["series"],
        &[(
            "series:3",
            json!({"series":{"id":3,"name":"Changed after checkpoint"}}),
            json!({}),
        )],
    );
    cli(&[
        "source",
        "prune",
        "com.thetvdb",
        "--through",
        &(head + 1).to_string(),
    ]);
    let expired = cli(&["discovery", "propose"]);
    assert_eq!(expired["incremental"], false);
    assert_eq!(expired["identifiers_rebuilt"], true);
    assert_eq!(
        expired["digest"],
        cli(&["discovery", "propose", "--full"])["digest"]
    );
}
