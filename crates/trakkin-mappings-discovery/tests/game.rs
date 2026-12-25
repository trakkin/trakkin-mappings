use std::{fs, process::Command};

use anyhow::Result;
use serde_json::{Value, json};
use trakkin_mappings_corpus::{Corpus, GitRepository};
use trakkin_mappings_discovery::{Options, Sink, run};
use trakkin_mappings_language::Identifier;
use trakkin_mappings_source::{
    projection::{MediaClass, Observation, Projection, TargetDescriptor, TitleKind, Unit},
    registry::{Definitions, SourceDefinition},
    storage::{ObservationReader, PostgresStore, Record, index_native},
    testing::{Database, fixture, publish},
};

static SOURCES: [SourceDefinition; 2] = [
    SourceDefinition {
        projection: &Games,
        projection_id: "game",
        ..fixture::source("example.arcade")
    },
    SourceDefinition {
        projection: &Games,
        projection_id: "game",
        ..fixture::source("example.desktop")
    },
];

struct Games;

impl Projection for Games {
    fn describe<'a>(
        &self,
        observation: &mut Observation<'a>,
        payload: &'a Value,
        _: &'a str,
        _: &str,
    ) -> Result<()> {
        observation.kind = Some("game");
        observation.first_date = payload["released"].as_str().map(str::to_owned);
        observation.title("title", TitleKind::English, payload["title"].as_str());
        Ok(())
    }
    fn type_label(&self, _kind: &str) -> &'static str {
        "Game"
    }

    fn media_class(&self, _: &str) -> Option<MediaClass> {
        "game".parse().ok()
    }
    fn targets(&self, _: &str) -> &'static [&'static str] {
        &[]
    }
    fn target(&self, _: &str, _: &str) -> Option<TargetDescriptor> {
        None
    }
    fn structure(
        &self,
        _: &mut ObservationReader<'_>,
        _: &Observation<'_>,
        _: &Record,
        _: &Identifier,
    ) -> Result<(bool, Vec<Unit>)> {
        anyhow::bail!("no structural targets")
    }
    fn fixtures(&self) -> Vec<(&'static str, Value, Value)> {
        let game = json!({"id": 1, "title": "Quiet Harbor", "released": "2024-05-02"});
        vec![("item:1", game, json!({}))]
    }
}

#[test]
fn works_without_units_are_matched_by_name_and_date() -> Result<()> {
    let data = tempfile::tempdir()?;
    fs::write(
        data.path().join("manifest.toml"),
        r#"version = 1
instance = "games"
licenses = ["CC0-1.0"]
classes = ["game"]
[namespaces."example.arcade".references]
'item/[0-9]+' = {}
[namespaces."example.desktop".references]
'item/[0-9]+' = {}
"#,
    )?;
    for args in [
        &["init", "--object-format=sha1", "-b", "main"][..],
        &["config", "user.name", "Test"],
        &["config", "user.email", "test@example.invalid"],
        &["add", "-A"],
        &["commit", "-m", "fixture"],
    ] {
        assert!(
            Command::new("git")
                .current_dir(data.path())
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .output()?
                .status
                .success()
        );
    }
    let mut corpus = Corpus::local_inferred(GitRepository::open(data.path())?, "refs/heads/main")?;
    let snapshot = corpus.refresh()?;
    let database = Database::start();
    let url = database.url.as_str();
    let definitions = Definitions::new(Some("games"), &SOURCES)?;
    definitions.run(|| -> Result<()> {
        for source in &SOURCES {
            let mut store = PostgresStore::connect(url, source.namespace, source.domains)?;
            store.begin()?;
            publish(&mut store, &Games.fixtures());
            store.finish()?;
            index_native(url, source.namespace)?;
        }
        Ok(())
    })?;
    let options = Options {
        approval: None,
        connections: 2.try_into()?,
        job: None,
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(definitions.scope(async {
        let pool = sqlx::PgPool::connect(url).await?;
        let report = run(
            &pool,
            url,
            snapshot,
            Sink::Commit(&corpus),
            &options,
            |_| {},
        )
        .await?;
        assert_eq!(report.changes.added, 1);
        assert!(report.commit.is_some());
        Ok(())
    }))
}
