use std::{
    collections::BTreeMap,
    process::{Command, Output},
};

use serde_json::{Value, json};
use trakkin_mappings_source::{
    registry::SourceDefinition,
    storage::{Batch, Commit, PostgresStore, Update},
    testing::{Database, publish},
};

pub struct Runner {
    pub directory: &'static str,
    pub binary: &'static str,
    pub sources: &'static [SourceDefinition],
}

impl Runner {
    pub fn command(&self) -> Command {
        let mut command = Command::new(self.binary);
        command.current_dir(self.directory);
        for (key, _) in std::env::vars_os() {
            if key.as_encoded_bytes().starts_with(b"TRAKKIN_MAPPINGS_") {
                command.env_remove(key);
            }
        }
        command
    }

    pub fn cli(&self, url: &str) -> impl Fn(&[&str]) -> Value {
        move |arguments| {
            success(
                self.command()
                    .env("TRAKKIN_MAPPINGS_RULES", "discovery")
                    .args(arguments)
                    .args(["--database-url", url])
                    .output()
                    .unwrap(),
            )
        }
    }

    pub fn source(&self) -> Command {
        let mut command = self.command();
        command.arg("source");
        command
    }

    pub fn check_reads(&self) {
        let database = Database::start();
        let url = database.url.as_str();
        let read = |args: &[&str]| -> Value {
            let output = self
                .source()
                .env("TRAKKIN_MAPPINGS_DATABASE_URL", url)
                .args(args)
                .output()
                .unwrap();
            success(output)
        };

        for source in self.sources {
            let namespace = source.namespace;
            let records = source.projection.fixtures();
            let key = records[0].0;
            let mut store = PostgresStore::connect(url, namespace, source.domains).unwrap();
            store.begin().unwrap();

            let missing = self
                .source()
                .env("TRAKKIN_MAPPINGS_DATABASE_URL", url)
                .args(["show", namespace, key])
                .output()
                .unwrap();
            assert!(!missing.status.success());
            assert!(String::from_utf8_lossy(&missing.stderr).contains(key));

            publish(&mut store, &records);
            let live = read(&["show", namespace, key]);
            assert_eq!(live["record"]["payload"], records[0].1);
            assert_eq!(live["record"]["deleted"], false);

            let deletion = Update::deletion(&json!({"reason": "missing"}), json!({})).unwrap();
            store
                .commit(Commit {
                    state: &json!({"version": 1, "watermark": 100}),
                    batch: &Batch {
                        updates: BTreeMap::from([(key.to_owned(), deletion)]),
                    },
                    seen: &[],
                    run_id: "cli-fixture",
                })
                .unwrap();
            let status = read(&["status", namespace]);
            assert_eq!(status["source"], namespace);
            assert_eq!(status["scopes"][0]["watermark"], 100);
            let gone = read(&["show", namespace, key]);
            assert_eq!(gone["record"]["key"], key);
            assert_eq!(gone["record"]["deleted"], true);
        }
    }

    pub fn check_coordination(&self) {
        let database = Database::start();
        let sync = |args: &[&str]| {
            let output = self
                .source()
                .env("TRAKKIN_MAPPINGS_DATABASE_URL", database.url.as_str())
                .env(
                    "TRAKKIN_MAPPINGS_COORDINATION_DATABASE_URL",
                    "postgres://localhost:invalid",
                )
                .arg("sync")
                .args(args)
                .output()
                .unwrap();
            assert!(!output.status.success());
            output
        };

        for source in self.sources {
            let output = sync(&[source.namespace]);
            let error = String::from_utf8_lossy(&output.stderr);
            assert!(error.contains(source.coordination_key()), "{error}");
        }
        for args in [&[][..], &["--workers", "1"], &["--workers", "8"]] {
            let output = sync(args);
            let summary: Value = serde_json::from_slice(&output.stdout).unwrap();
            let runs = summary["sources"].as_array().unwrap();
            assert_eq!(runs.len(), self.sources.len());
            for (run, source) in runs.iter().zip(self.sources) {
                assert_eq!(run["source"], source.namespace);
                assert!(run["error"].is_string());
            }
        }
    }
}

pub fn success(output: Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}
