use clap::Parser;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use tokio::runtime::Builder;
use trakkin_fixtures::{
    Service::{AnimeTracker, TvTracker},
    Universe, corpus,
};
use trakkin_mappings_source::{
    Discovered, FetchRequest, Mode, ObservedRecord, Page, Source,
    registry::{Definitions, SourceDefinition},
    testing::{Database, fixture},
};

use super::*;
use crate::commands::{Cli, Operation};

static SOURCES: [SourceDefinition; 2] = [
    SourceDefinition {
        open: |_| Ok(Box::new(Feed(TvTracker.id()))),
        ..fixture::source(TvTracker.id())
    },
    SourceDefinition {
        open: |_| Ok(Box::new(Feed(AnimeTracker.id()))),
        ..fixture::source(AnimeTracker.id())
    },
];

struct Feed(&'static str);

impl Source for Feed {
    fn source(&self) -> &str {
        self.0
    }

    fn record_domain<'a>(&self, key: &'a str) -> Option<&'a str> {
        Some(key.split_once(':')?.0)
    }

    fn discover(&mut self, mode: Mode, _: Option<i64>, _: &Value, _: i64) -> Result<Page> {
        Ok(Page {
            changes: vec![Discovered::observe(
                "item:1".into(),
                json!({"id":1,"title":"Test","kind":"film"}),
            )],
            feed_gap: (mode == Mode::Incremental).then(|| "Missing change pages".into()),
            ..Page::default()
        })
    }

    fn fetch(&mut self, _: &[FetchRequest]) -> Result<Vec<Option<ObservedRecord>>> {
        unreachable!()
    }
}

#[test]
fn successful_sync_keeps_feed_gaps_in_job_details() -> Result<()> {
    let db = Database::start();
    let url = db.url.as_str();
    let definitions = Definitions::new(Some("test"), &SOURCES)?;
    for _ in 0..2 {
        definitions.run(|| -> Result<()> {
            let Operation::Source(sync) = Cli::try_parse_from([
                "mappings",
                "source",
                "sync",
                TvTracker.id(),
                "--database-url",
                url,
            ])?
            .command
            else {
                unreachable!()
            };
            sync.run()
        })?;
    }
    Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let mut conn = PgConnection::connect(url).await?;
            let progress: String = sqlx::query_scalar(
                "SELECT progress FROM maintenance.run
                 WHERE status = 'succeeded' ORDER BY id DESC LIMIT 1",
            )
            .fetch_one(&mut conn)
            .await?;
            let warning = format!("{} (item): Missing change pages", TvTracker.id());
            assert!(progress.contains(&warning));
            Ok(())
        })
}

#[test]
fn one_shot_maintenance_syncs_then_stages_proposals_without_rescheduling() -> Result<()> {
    let db = Database::start();
    let url = db.url.as_str();
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("corpus");
    let world = Universe {
        pairs: 0,
        tracked: 0,
    };
    corpus::generate(&root, &world)?;
    let git = trakkin_mappings_corpus::GitRepository::open(&root)?;
    let before = git.head("refs/heads/main")?;
    let definitions = Definitions::new(Some("test"), &SOURCES)?;
    let Operation::Corpus(index) = Cli::try_parse_from([
        "mappings",
        "corpus",
        "index",
        "--database-url",
        url,
        "--corpus",
        root.to_str().unwrap(),
    ])?
    .command
    else {
        unreachable!()
    };
    definitions.run(|| index.run())?;
    let Operation::Maintenance(run) = Cli::try_parse_from([
        "mappings",
        "maintenance",
        "run",
        "--database-url",
        url,
        "--rules",
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/discovery"),
    ])?
    .command
    else {
        unreachable!()
    };
    definitions.run(|| run.run())?;
    assert_eq!(git.head("refs/heads/main")?, before);
    Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let mut conn = PgConnection::connect(url).await?;
            let jobs: Vec<String> = sqlx::query_scalar(
                "SELECT job FROM maintenance.run
                 WHERE finished_at IS NOT NULL AND status = 'succeeded' AND scheduled_for IS NULL
                 ORDER BY id",
            )
            .fetch_all(&mut conn)
            .await?;
            assert_eq!(jobs, ["corpus", "sync", "discovery"]);
            let sink: String =
                sqlx::query_scalar("SELECT sink FROM discovery.run WHERE finished_at IS NOT NULL")
                    .fetch_one(&mut conn)
                    .await?;
            assert_eq!(sink, "propose");
            let scheduled: i64 = sqlx::query_scalar("SELECT count(*) FROM maintenance.schedule")
                .fetch_one(&mut conn)
                .await?;
            assert_eq!(scheduled, 0);
            Ok(())
        })
}
