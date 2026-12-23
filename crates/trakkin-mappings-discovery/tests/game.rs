use std::{fs, process::Command};

use anyhow::Result;
use serde_json::{Value, json};
use trakkin_mappings_corpus::{Corpus, GitRepository};
use trakkin_mappings_discovery::{Options, RuleSet, Sink, run};
use trakkin_mappings_language::Identifier;
use trakkin_mappings_source::{
    projection::{MediaClass, Observation, Projection, TargetDescriptor, Unit},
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
        _: &'a Value,
        _: &'a str,
        _: &str,
    ) -> Result<()> {
        observation.kind = Some("game");
        Ok(())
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
        vec![("item:1", json!({"id": 1}), json!({}))]
    }
}

#[test]
fn external_game_runner_uses_only_trusted_rules() -> Result<()> {
    let data = tempfile::tempdir()?;
    let software = tempfile::tempdir()?;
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
    fs::write(data.path().join("rules.toml"), "not trusted or parsed")?;
    for args in [
        &["init", "--object-format=sha1", "-b", "main"][..],
        &["add", "-A"],
        &["commit", "-m", "fixture"],
    ] {
        assert!(
            Command::new("git")
                .current_dir(data.path())
                .args([
                    "-c",
                    "user.name=Test",
                    "-c",
                    "user.email=test@example.invalid",
                    "-c",
                    "commit.gpgsign=false"
                ])
                .args(args)
                .output()?
                .status
                .success()
        );
    }
    let mut corpus = Corpus::local_inferred(GitRepository::open(data.path())?, "refs/heads/main")?;
    let snapshot = corpus.refresh()?;
    fs::write(
        software.path().join("rules.toml"),
        "engine=1\n[[rules]]\nname='games'\nstrategy='pairs'\npriority=1\nquery='game.sql'\n",
    )?;
    fs::write(
        software.path().join("game.sql"),
        "SELECT a.reference AS left_ref, b.reference AS right_ref, ARRAY['id'] AS fields, 'commit' AS tier FROM scoped_item a JOIN scoped_item b ON a.key = b.key AND a.source < b.source",
    )?;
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
        job: None,
        rules: RuleSet::load(software.path())?.into(),
        connections: 2.try_into()?,
        approval: None,
        resolutions: Default::default(),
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
        assert_eq!((report.items, report.add), (2, 1));
        assert!(report.commit.is_some());
        Ok(())
    }))
}
