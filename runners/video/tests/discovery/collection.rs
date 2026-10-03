use std::fs;

use serde_json::json;
use trakkin_mappings_cli::testing::success;
use trakkin_mappings_corpus::{
    Corpus, DISCOVERED, Edit, Patch, PatchLimits,
    testing::{Repository, git},
};
use trakkin_mappings_source::{
    storage::{Batch, Commit, PostgresStore, Update, index_native, rebuild_native},
    testing::Database,
};

use super::{initialize_collection, publish_catalogs, rules, server::Server};
use crate::RUNNER;

#[test]
fn discovery_writes_stable_local_edges_and_respects_rejections() {
    trakkin_mappings_source::registry::install(RUNNER.sources);

    let database = Database::start();
    let url = database.url.as_str();
    let fixture = Repository::init();
    let directory = fixture.root();
    initialize_collection(&fixture);
    publish_catalogs(url);
    let tmdb = "org.themoviedb";

    let runtime = super::runtime();
    let pool = runtime.block_on(sqlx::PgPool::connect(url)).unwrap();
    let cli = RUNNER.cli(url);
    let commit = || {
        cli(&[
            "discovery",
            "commit",
            "--corpus",
            directory.to_str().unwrap(),
        ])
    };
    let execute = |sql: &'static str| runtime.block_on(sqlx::raw_sql(sql).execute(&pool)).unwrap();
    let applied = commit();
    assert_eq!(
        applied["commit"],
        git(directory, &["rev-parse", "HEAD"]).trim()
    );
    assert_eq!(applied["add"], 4);
    assert!(git(directory, &["status", "--porcelain"]).is_empty());
    let trailers = git(directory, &["log", "-1", "--format=%(trailers:only)"]);
    for (key, field) in [("Engine", "engine"), ("Rules", "ruleset")] {
        let value = applied[field].as_str().unwrap();
        assert!(
            trailers
                .lines()
                .any(|line| line == format!("Trakkin-Discovery-{key}: {value}"))
        );
    }
    let rerun = commit();
    assert_eq!(rerun["add"], 0);
    assert_eq!(rerun["replace"], 0);
    assert_eq!(rerun["withdraw"], 0);
    assert!(rerun["commit"].is_null());
    execute(
        "DELETE FROM ingestion.item WHERE source='co.anilist'; UPDATE ingestion.native_projection SET state='invalid' WHERE source='co.anilist'",
    );
    let invalid = commit();
    assert!(invalid["commit"].is_null(), "{invalid}");
    assert!(
        invalid["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|change| change["action"] == "defer" && change["proof"] == "invalid")
    );
    rebuild_native(url, "co.anilist").unwrap();
    assert!(commit()["commit"].is_null());
    let mut writer = PostgresStore::connect(url, tmdb, &["tv", "season"]).unwrap();
    writer.begin().unwrap();
    writer
        .capture(
            &json!({}),
            "pending-fixture",
            &[trakkin_mappings_source::WorkRequest {
                root: "tv:4".into(),
                descriptor: Default::default(),
            }],
        )
        .unwrap();
    writer.finish().unwrap();
    let pending = commit();
    assert_eq!(pending["withdraw"], 0);
    assert!(pending["commit"].is_null());
    assert!(
        pending["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|change| change["action"] == "defer" && change["proof"] == "pending"),
        "{pending}"
    );
    assert!(pending["deferred"].as_u64().unwrap() > 0);
    execute("UPDATE ingestion.acquisitions SET pending=false WHERE root='tv:4'");
    let mut corpus = Corpus::local_inferred(fixture.git.clone(), "refs/heads/main").unwrap();
    let applied = corpus.refresh().unwrap();
    let annotations: Vec<_> = applied
        .assertions(None, 10)
        .filter_map(|(_, row)| {
            row.record
                .metadata()
                .annotation(DISCOVERED)
                .map(|annotation| annotation.to_string())
        })
        .collect();
    assert!(
        annotations
            .iter()
            .any(|annotation| annotation == r#"#[discovered identifier "resources.44"]"#),
        "{annotations:?}"
    );
    let (id, discovered) = applied
        .assertions(None, 10)
        .find(|(_, row)| {
            row.record
                .metadata()
                .annotation(DISCOVERED)
                .is_some_and(|annotation| {
                    annotation.to_string() == r#"#[discovered identifier "net.myanimelist"]"#
                })
        })
        .unwrap();
    let reject = format!(
        "# Separated by a curator\n{}\n",
        discovered
            .record
            .authored_statement()
            .replace(" <=> ", " !<=> ")
    );
    let patch = Patch {
        edits: vec![
            Edit::Remove {
                id: id.clone(),
                expected: discovered.record.revision().clone(),
            },
            Edit::Add { text: reject },
        ],
    };
    corpus
        .commit_local(
            &applied,
            &patch,
            PatchLimits::default(),
            "Curator rejection",
        )
        .unwrap();
    let rejected = commit();
    assert_eq!(
        (
            &rejected["add"],
            &rejected["withdraw"],
            &rejected["unavailable"]
        ),
        (&json!(0), &json!(0), &json!(0)),
        "{rejected}"
    );
    assert_eq!(
        rejected["accepted"]["identifier co.anilist \u{2194} net.anidb"]["count"],
        1
    );
    let rerun = commit();
    assert_eq!(rerun["add"], 0);
    assert!(rerun["commit"].is_null());

    let strict = tempfile::tempdir().unwrap();
    let config = fs::read_to_string(rules().join("discovery/rules.toml")).unwrap();
    fs::create_dir(strict.path().join("discovery")).unwrap();
    fs::write(
        strict.path().join("discovery/rules.toml"),
        config.replace("generic/match.sql", "titles.sql"),
    )
    .unwrap();
    fs::write(
        strict.path().join("discovery/titles.sql"),
        "SELECT a.reference AS left_ref, b.reference AS right_ref,
             ARRAY['title'] AS fields, 'propose' AS tier
         FROM scoped_title AS l
         INNER JOIN scoped_title AS r USING (normalized)
         INNER JOIN scoped_item AS a ON (l.source, l.key) = (a.source, a.key)
         INNER JOIN scoped_item AS b ON (r.source, r.key) = (b.source, b.key)
         WHERE l.source < r.source",
    )
    .unwrap();
    let strict_commit = || {
        success(
            RUNNER
                .command()
                .current_dir(strict.path())
                .env("TRAKKIN_MAPPINGS_RULES", "discovery")
                .args([
                    "discovery",
                    "commit",
                    "--corpus",
                    directory.to_str().unwrap(),
                    "--database-url",
                    url,
                ])
                .output()
                .unwrap(),
        )
    };
    let demoted = strict_commit();
    let demotions = demoted["changes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|change| change["action"] == "demote")
        .collect::<Vec<_>>();
    assert!(!demotions.is_empty(), "{demoted}");
    assert_eq!(demoted["withdraw"], demotions.len());
    let revision = demoted["commit"].as_str().unwrap();
    let indexed = cli(&["corpus", "index", "--corpus", directory.to_str().unwrap()]);
    assert_eq!(indexed["revision"], revision);
    let web = runtime.block_on(Server::start(url));
    runtime.block_on(web.check_search());
    drop(web);
    execute("UPDATE ingestion.projection_cursor SET rebuilding=TRUE");
    let refused = RUNNER
        .command()
        .env("TRAKKIN_MAPPINGS_RULES", "discovery")
        .args([
            "discovery",
            "commit",
            "--corpus",
            directory.to_str().unwrap(),
            "--database-url",
            url,
        ])
        .output()
        .unwrap();
    assert!(!refused.status.success());
    execute("UPDATE ingestion.projection_cursor SET rebuilding=FALSE");
    let repeated = strict_commit();
    assert!(repeated["commit"].is_null(), "{repeated}");
    assert_eq!(repeated["withdraw"], 0);
    {
        let mut deletion = PostgresStore::connect(url, "net.anidb", &["anime"]).unwrap();
        deletion.begin().unwrap();
        deletion
            .commit(Commit {
                state: &json!({}),
                seen: &[],
                run_id: "retire",
                batch: &Batch {
                    updates: std::collections::BTreeMap::from([(
                        "anime:9".into(),
                        Update::deletion(&json!({"id":9}), json!({})).unwrap(),
                    )]),
                },
            })
            .unwrap();
        deletion.finish().unwrap();
        let newer = strict_commit();
        assert_eq!(newer["withdraw"], 0, "{newer}");
        assert!(
            newer["changes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["action"] == "defer" && c["proof"] == "newer"),
            "{newer}"
        );
        index_native(url, "net.anidb").unwrap();
        let retirement = strict_commit();
        assert_eq!(retirement["withdraw"], 1, "{retirement}");
        assert_eq!(
            git(directory, &["rev-parse", "HEAD"]).trim(),
            retirement["commit"]
        );
        assert!(
            retirement["changes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["action"] == "retire" && c["proof"] == "deleted")
        );
        let again = strict_commit();
        assert!(again["commit"].is_null());
    }
    let (adopted, discovered) = applied
        .assertions(None, 10)
        .find(|(id, _)| {
            demotions
                .iter()
                .any(|change| change["id"] == id.to_string())
        })
        .unwrap();
    let curated = discovered
        .text
        .lines()
        .filter(|line| !line.starts_with("#[discovered "))
        .collect::<Vec<_>>()
        .join("\n");
    let head = corpus.refresh().unwrap();
    corpus
        .commit_local(
            &head,
            &Patch {
                edits: vec![Edit::Add {
                    text: format!("# Validated by curator\n{curated}\n"),
                }],
            },
            PatchLimits::default(),
            "feat(corpus): adopt discovered mapping",
        )
        .unwrap();
    git(
        directory,
        &[
            "commit",
            "--allow-empty",
            "-m",
            "test(corpus): move reviewer branch",
        ],
    );
    let after = strict_commit();
    assert_eq!(after["base"], git(directory, &["rev-parse", "HEAD"]).trim());
    assert!(after["commit"].is_null());
    let again = strict_commit();
    assert_eq!(after["digest"], again["digest"]);
    assert!(
        !after["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == adopted.to_string() && c["action"] != "protect")
    );
    let curated = corpus.refresh().unwrap();
    let record = curated.get(adopted).unwrap();
    assert!(record.text.contains("Validated by curator"));
    assert!(record.record.metadata().annotation(DISCOVERED).is_none());
    git(directory, &["reset", "--quiet", "--hard"]);
    let manifest = fs::read_to_string(directory.join("manifest.toml")).unwrap();
    fixture.write(
        "manifest.toml",
        manifest.replace(r#"classes = ["video"]"#, r#"classes = ["game"]"#),
    );
    fixture.commit();
    cli(&["corpus", "index", "--corpus", directory.to_str().unwrap()]);
    let external = strict_commit();
    assert_eq!(external["items"], 0);
}
