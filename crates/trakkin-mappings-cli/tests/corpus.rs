use std::process::{Command, Output};

use serde_json::Value;
use trakkin_mappings_corpus::testing::{Repository, git};
use trakkin_mappings_index::testing::Database;
use trakkin_mappings_language::parse;

const SOURCE: &str = "a://one => b://one\n";
const SHARD: &str = "mappings/a+b/ab/c.trk";

fn fixture() -> Repository {
    let repo = Repository::init();
    repo.write(
        "manifest.toml",
        r#"version = 1
instance = "fixture"
licenses = ["CC0-1.0"]
[namespaces]
a = {}
b = {}
"#,
    );
    repo.write(SHARD, SOURCE);
    repo
}

fn run(repo: &Repository, command: &str, arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_trakkin-mappings"))
        .env_remove("TRAKKIN_MAPPINGS_DATABASE_URL")
        .args([
            "corpus",
            command,
            "--corpus",
            repo.root().to_str().unwrap(),
            "--instance",
            "fixture",
        ])
        .args(arguments)
        .output()
        .unwrap()
}

fn success(output: Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn checks_a_corpus_and_shows_its_mappings() {
    let repo = fixture();
    let revision = repo.commit().to_string();
    let checked = success(run(&repo, "check", &[]));
    assert_eq!(checked["revision"], revision);
    assert_eq!(checked["assertion_count"], 1);
    let id = parse(SOURCE).unwrap().records()[0].assertion_id();
    let shown = success(run(&repo, "show", &[&id.to_string()]));
    assert_eq!(shown["source"], SOURCE);
    assert_eq!(shown["path"], SHARD);

    repo.write(SHARD, "not a relationship\n");
    repo.commit();
    assert!(!run(&repo, "check", &[]).status.success());
}

#[test]
fn indexes_across_process_restarts_and_retains_the_last_valid_projection() {
    let database = Database::start();
    let repo = fixture();
    let args = ["--database-url", database.url.as_str()];
    let first = repo.commit().to_string();
    assert_eq!(success(run(&repo, "index", &args))["revision"], first);

    let same_statement = format!("# Updated citation\n{SOURCE}");
    repo.write(SHARD, &same_statement);
    let valid = repo.commit().to_string();
    assert_eq!(success(run(&repo, "index", &args))["revision"], valid);

    repo.write(SHARD, "not a relationship\n");
    let invalid = repo.commit().to_string();
    assert!(!run(&repo, "index", &args).status.success());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let pool = sqlx::PgPool::connect(database.url.as_str()).await.unwrap();
        let index = trakkin_mappings_index::Index::new(pool);
        let status = index.status().await.unwrap().unwrap();
        assert_eq!(status.visible.unwrap().as_str(), valid);
        assert_eq!(status.observed.unwrap().as_str(), invalid);
        assert_eq!(status.assertion_count, 1);
    });
    repo.write(SHARD, SOURCE);
    let repaired = repo.commit().to_string();
    assert_eq!(success(run(&repo, "rebuild", &args))["revision"], repaired);
    assert_eq!(success(run(&repo, "index", &args))["revision"], repaired);
}

#[test]
fn a_new_evaluator_hides_the_old_index_until_it_is_rebuilt() {
    let database = Database::start();
    let repo = fixture();
    let args = ["--database-url", database.url.as_str()];
    let revision = repo.commit().to_string();
    success(run(&repo, "index", &args));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let status = || {
        runtime.block_on(async {
            let pool = sqlx::PgPool::connect(database.url.as_str()).await.unwrap();
            let index = trakkin_mappings_index::Index::new(pool);
            index.status().await.unwrap().unwrap()
        })
    };
    let current = status().assertion_count;
    runtime.block_on(async {
        let pool = sqlx::PgPool::connect(database.url.as_str()).await.unwrap();
        sqlx::query("UPDATE corpus.state SET evaluator = 0")
            .execute(&pool)
            .await
            .unwrap();
    });
    let stale = status();
    assert!(stale.visible.is_none());
    assert_eq!(stale.assertion_count, 0);

    assert_eq!(success(run(&repo, "index", &args))["revision"], revision);
    let rebuilt = status();
    assert_eq!(rebuilt.visible.unwrap().as_str(), revision);
    assert_eq!(rebuilt.assertion_count, current);
}

#[test]
fn corpus_index_only_runs_once() {
    let parse = |arguments: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_trakkin-mappings"))
            .args(["corpus", "index", "--database-url", "postgres://invalid"])
            .args(arguments)
            .output()
            .unwrap()
    };
    for arguments in [&["--interval", "5"][..], &["--watch"]] {
        let output = parse(arguments);
        assert_eq!(output.status.code(), Some(2), "{arguments:?}");
    }
}

#[test]
fn index_remembers_its_corpus_and_moves_only_when_rebound() {
    let database = Database::start();
    let repo = fixture();
    let revision = repo.commit().to_string();
    let url = database.url.as_str();
    let index = |arguments: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_trakkin-mappings"))
            .args(["corpus", "index", "--database-url", url])
            .args(arguments)
            .output()
            .unwrap()
    };
    let unbound = index(&[]);
    assert!(!unbound.status.success());
    assert!(String::from_utf8_lossy(&unbound.stderr).contains("--corpus"));

    let original = repo.root().to_str().unwrap();
    let first = success(index(&["--corpus", original]));
    assert_eq!(first["revision"], revision);
    let recorded = first["corpus"].as_str().unwrap().to_owned();
    assert!(recorded.ends_with("(branch main)"));
    assert_eq!(success(index(&[]))["corpus"], recorded);

    let moved = tempfile::tempdir().unwrap();
    let clone = moved.path().join("moved");
    git(
        moved.path(),
        &["clone", "--quiet", "--branch", "main", original, "moved"],
    );
    let clone = clone.to_str().unwrap();
    let refused = index(&["--corpus", clone]);
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("--rebind"));
    let rebound = success(index(&["--corpus", clone, "--rebind"]));
    assert_eq!(rebound["revision"], revision);
    assert_ne!(rebound["corpus"], recorded);
    assert_eq!(success(index(&[]))["corpus"], rebound["corpus"]);
}
