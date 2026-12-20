use serde_json::{Value, json};
use trakkin_mappings_cli::testing::success;
use trakkin_mappings_corpus::{
    Corpus, DISCOVERED,
    testing::{Repository, git},
};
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
fn generated_challenges_survive_idle_runs_and_require_current_review() {
    trakkin_mappings_source::registry::install(RUNNER.sources);
    for decision in ["--adopt", "--retire"] {
        let database = Database::start();
        let url = database.url.as_str();
        let fixture = Repository::init();
        initialize_collection(&fixture);
        publish_catalogs(url);
        let directory = fixture.root();
        let run = |options: &[&str]| {
            RUNNER
                .command()
                .env("TRAKKIN_MAPPINGS_RULES", "discovery")
                .args([
                    "discovery",
                    "commit",
                    "--database-url",
                    url,
                    "--corpus",
                    directory.to_str().unwrap(),
                ])
                .args(options)
                .output()
                .unwrap()
        };
        let original = success(run(&[]));
        let head = git(directory, &["rev-parse", "HEAD"]);
        let change = |title: &str| {
            publish_source(
                url,
                "org.themoviedb",
                &["movie"],
                &[("movie:8", json!({"id":8,"title":title}), json!({}))],
            )
        };
        let challenge = |report: &Value| {
            assert_eq!(report["challenged"], 1, "{report}");
            assert_eq!(report["withdraw"], 0);
            let row = report["changes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["action"] == "challenge")
                .unwrap();
            assert_eq!(row["proof"], "live");
            assert!(
                row["challenge"]["statement"]
                    .as_str()
                    .unwrap()
                    .contains("movie/8")
            );
            assert_eq!(row["challenge"]["revisions"].as_object().unwrap().len(), 2);
            (
                row["id"].as_str().unwrap().parse().unwrap(),
                row["challenge"]["version"].as_str().unwrap().to_owned(),
            )
        };
        change("Lost identifier");
        let (id, old) = challenge(&success(run(&[])));
        let idle = success(run(&[]));
        assert_eq!(idle["incremental"], true);
        assert!(idle["items"].as_u64().unwrap() < original["items"].as_u64().unwrap());
        assert_eq!(challenge(&idle).1, old);
        change("Changed evidence");
        let stale = run(&[decision, &old]);
        assert!(!stale.status.success());
        assert!(String::from_utf8_lossy(&stale.stderr).contains("no longer open"));
        assert_eq!(git(directory, &["rev-parse", "HEAD"]), head);
        let (_, current) = challenge(&success(run(&[])));
        assert_ne!(old, current);
        let mut reviewed = success(run(&[decision, &current]));
        if decision == "--retire" {
            assert_eq!(reviewed["awaiting_review"], true);
            assert_eq!(git(directory, &["rev-parse", "HEAD"]), head);
        }
        if reviewed["awaiting_review"] == true {
            reviewed = success(run(&[
                decision,
                &current,
                "--approve",
                reviewed["patch_digest"].as_str().unwrap(),
            ]));
        }
        assert!(reviewed["commit"].is_string(), "{reviewed}");
        let mut corpus = Corpus::local_inferred(fixture.git.clone(), "refs/heads/main").unwrap();
        let snapshot = corpus.refresh().unwrap();
        if decision == "--retire" {
            assert!(snapshot.get(&id).is_none());
        } else {
            assert!(
                snapshot
                    .get(&id)
                    .unwrap()
                    .record
                    .metadata()
                    .annotation(DISCOVERED)
                    .is_none()
            );
        }
        let next = success(run(&[]));
        assert_eq!(next["challenged"], 0);
        assert!(next["commit"].is_null());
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
