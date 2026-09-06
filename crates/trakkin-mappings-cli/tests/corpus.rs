use std::process::{Command, Output};

use serde_json::Value;
use trakkin_mappings_corpus::testing::Repository;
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
