use std::{
    fs,
    process::{Command, Output},
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use trakkin_mappings_corpus::testing::{Repository, git};
use trakkin_mappings_index::Index;
use trakkin_mappings_language::parse;
use trakkin_mappings_maintenance::{Job, Origin, Queue, Status};
use trakkin_mappings_source::testing::Database;

const SOURCE: &str = "a://one => b://one\n";
const SHARD: &str = "mappings/a+b/ab/c.trk";
const RULES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests");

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
fn checks_candidate_and_plans_metadata_changes_without_writing() {
    let repo = fixture();
    let base = repo.commit().to_string();
    let checked = success(run(&repo, "check", &[]));
    assert_eq!(checked["revision"], base);
    assert_eq!(checked["assertion_count"], 1);
    let parsed = parse(SOURCE).unwrap();
    let record = &parsed.records()[0];
    let id = record.assertion_id();
    repo.write(
        "draft.json",
        json!({"edits": [{
            "action": "replace",
            "id": id,
            "expected": record.revision(),
            "text": format!("# Updated citation\n#[source \"dataset:v1\"]\n{SOURCE}"),
        }]})
        .to_string(),
    );
    let draft = repo.path("draft.json");
    let plan = success(run(&repo, "plan", &[draft.to_str().unwrap()]));
    assert_eq!(plan["base"], base);
    assert_eq!(
        plan["records"][0]["before"]["fingerprint"],
        plan["records"][0]["after"]["fingerprint"]
    );
    assert_eq!(fs::read_to_string(repo.path(SHARD)).unwrap(), SOURCE);
    fs::remove_file(draft).unwrap();

    repo.run(&["checkout", "-b", "candidate"]);
    repo.write(SHARD, plan["files"][0]["content"].as_str().unwrap());
    let candidate = repo.commit().to_string();
    let checked = success(run(&repo, "check", &["--candidate", &candidate]));
    assert_eq!(checked["revision"], candidate);
    assert_eq!(checked["accepted_base"], base);
    assert_eq!(
        success(run(&repo, "show", &[&id.to_string()]))["source"],
        SOURCE
    );

    repo.run(&["checkout", "main"]);
    repo.run(&["merge", "--ff-only", "candidate"]);
    let diff = success(run(&repo, "diff", &["--base", &base]));
    assert_eq!(diff["records"][0], plan["records"][0]);
    assert_eq!(
        success(run(
            &repo,
            "show",
            &[&id.to_string(), "--at", &base, "--path", SHARD]
        ))["source"],
        SOURCE
    );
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
        let index = Index::new(pool);
        let status = index.status().await.unwrap().unwrap();
        assert_eq!(status.visible.unwrap().as_str(), valid);
        assert_eq!(status.observed.unwrap().as_str(), invalid);
        assert_eq!(status.assertion_count, 1);
    });
    repo.write(SHARD, "# First repair\na://one => b://one\n");
    let first_repair = repo.commit().to_string();
    let repository = repo.git.clone();
    let mut staged =
        trakkin_mappings_corpus::Corpus::local(repository, "refs/heads/main", "fixture").unwrap();
    assert_eq!(staged.refresh().unwrap().commit().as_str(), first_repair);
    runtime.block_on(async {
        let pool = sqlx::PgPool::connect(database.url.as_str()).await.unwrap();
        let index = Index::new(pool);
        let expected = valid.parse().unwrap();
        let revision = staged.compact_revision(None, None).unwrap();
        let job = index
            .stage_rebuild(&revision, Some(&expected))
            .await
            .unwrap();
        assert!(!index.rebuild_step(&staged, &revision, &job).await.unwrap());
    });
    repo.write(SHARD, SOURCE);
    let repaired = repo.commit().to_string();
    let rebuilt = success(run(&repo, "rebuild", &args));
    assert_eq!(rebuilt["revision"], repaired);
    assert_eq!(rebuilt["retired"], 1);
    runtime.block_on(async {
        let pool = sqlx::PgPool::connect(database.url.as_str()).await.unwrap();
        let generations: Vec<i64> =
            sqlx::query_scalar("SELECT DISTINCT generation FROM corpus.assertion")
                .fetch_all(&pool)
                .await
                .unwrap();
        let visible: i64 = sqlx::query_scalar("SELECT generation FROM corpus.state")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(generations, [visible]);
    });
    assert_eq!(success(run(&repo, "index", &args))["retired"], 0);
    assert!(
        repo.run(&["for-each-ref", "refs/trakkin/rebuild"])
            .trim()
            .is_empty()
    );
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
            let index = Index::new(pool);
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
fn an_update_waits_for_a_running_publication_and_absorbs_later_requests() {
    let database = Database::start();
    let repo = fixture();
    let revision = repo.commit().to_string();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let pool = runtime
        .block_on(sqlx::PgPool::connect(database.url.as_str()))
        .unwrap();
    runtime
        .block_on(trakkin_mappings_maintenance::install(&pool))
        .unwrap();
    let queue = Queue::new(pool.clone());
    let overview = || runtime.block_on(queue.overview(0, None)).unwrap();
    let held = runtime.block_on(Index::new(pool).coordinate()).unwrap();
    thread::scope(|scope| {
        let update =
            scope.spawn(|| run(&repo, "index", &["--database-url", database.url.as_str()]));
        let deadline = Instant::now() + Duration::from_secs(10);
        while !overview().active.iter().any(|run| {
            run.progress.as_deref() == Some("Waiting for another job or publication to finish")
        }) {
            assert!(!update.is_finished() && Instant::now() < deadline);
            thread::sleep(Duration::from_millis(25));
        }
        let duplicate = runtime
            .block_on(queue.submit(Job::Corpus, None, Origin::Admin))
            .unwrap();
        assert!(duplicate.is_none());
        drop(held);
        assert_eq!(success(update.join().unwrap())["revision"], revision);
    });
    let recent = overview().recent;
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].status, Status::Succeeded);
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
fn discovery_does_not_trust_queries_in_the_working_directory() {
    let output = Command::new(env!("CARGO_BIN_EXE_trakkin-mappings"))
        .current_dir(RULES)
        .env_remove("TRAKKIN_MAPPINGS_RULES")
        .args([
            "discovery",
            "propose",
            "--database-url",
            "postgres://invalid",
        ])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Select trusted discovery software"));
}

#[test]
fn discovery_only_accepts_revisions_on_the_selected_branch() {
    let repo = fixture();
    let directory = repo.root();
    let reviewed = repo.commit().to_string();
    git(directory, &["branch", "releases/stable"]);
    repo.write("README.md", "Not yet reviewed");
    let unreviewed = repo.commit().to_string();
    assert_eq!(
        success(run(&repo, "check", &["--branch", "releases/stable"]))["revision"],
        reviewed
    );
    let result = Command::new(env!("CARGO_BIN_EXE_trakkin-mappings"))
        .current_dir(RULES)
        .env("TRAKKIN_MAPPINGS_RULES", "discovery")
        .args([
            "discovery",
            "evaluate",
            "--database-url",
            "postgres://invalid",
            "--corpus",
        ])
        .arg(directory)
        .args(["--branch", "releases/stable", "--revision", &unreviewed])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains("Revision is not on branch releases/stable")
    );
}

#[test]
fn discovery_commits_only_to_a_local_checkout() {
    let output = Command::new(env!("CARGO_BIN_EXE_trakkin-mappings"))
        .current_dir(RULES)
        .env("TRAKKIN_MAPPINGS_RULES", "discovery")
        .args([
            "discovery",
            "commit",
            "--database-url",
            "postgres://invalid",
        ])
        .args(["--corpus", "https://example.invalid/corpus.git"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("local checkout"));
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
