use std::time::{Duration, Instant};

use clap::Parser;
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection};
use tokio::runtime::Builder;
use trakkin_fixtures::{
    Options, Scenario,
    Service::{AnimeTracker, TvTracker},
    corpus,
};
use trakkin_mappings_source::{
    Discovered, FetchRequest, Mode, ObservedRecord, Page, Source,
    coordination::Coordinator,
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
                "--coordination-database-url",
                "",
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
            let recorded: (i64, i64, bool) =
                sqlx::query_as("SELECT added, updated, complete FROM changelog.entry")
                    .fetch_one(&mut conn)
                    .await?;
            assert_eq!(recorded, (1, 0, true));
            Ok(())
        })
}

#[test]
fn one_shot_maintenance_syncs_then_stages_proposals_without_rescheduling() -> Result<()> {
    let db = Database::start();
    let url = db.url.as_str();
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("corpus");
    let world = Options {
        scenario: vec![Scenario::Empty],
        ..Options::default()
    }
    .universe(None)?;
    corpus::generate(&root, &world, false)?;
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
        "--coordination-database-url",
        "",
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
            let recorded: String = sqlx::query_scalar("SELECT target FROM changelog.day")
                .fetch_one(&mut conn)
                .await?;
            assert_eq!(recorded, before.as_str());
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

#[test]
fn one_worker_defers_a_locked_upstream_across_runner_databases() -> Result<()> {
    let db = Database::start();
    let shared = db.url.as_str();
    let mut first = db.url.clone();
    first.set_path("first_runner");
    let mut second = db.url.clone();
    second.set_path("second_runner");
    let runtime = Builder::new_current_thread().enable_all().build()?;
    let mut control = runtime.block_on(PgConnection::connect(shared))?;
    runtime.block_on(async {
        sqlx::query("CREATE DATABASE first_runner")
            .execute(&mut control)
            .await?;
        sqlx::query("CREATE DATABASE second_runner")
            .execute(&mut control)
            .await
    })?;
    let coordinator = Coordinator::new(shared)?;
    let first_definitions = Definitions::new(Some("first"), &SOURCES)?;
    let second_definitions = Definitions::new(Some("second"), &SOURCES)?;
    let mut first_store = first_definitions.run(|| {
        trakkin_mappings_source::storage::PostgresStore::for_catalogue(
            first.as_str(),
            SOURCES[0].select("item")?,
        )
    })?;
    first_store.begin()?;
    let held = coordinator.try_acquire(&SOURCES[0])?.unwrap();
    let mut conn = runtime.block_on(PgConnection::connect(second.as_str()))?;
    let pool = runtime.block_on(sqlx::PgPool::connect(second.as_str()))?;
    runtime.block_on(trakkin_mappings_source::storage::install(&pool))?;
    let Operation::Serve(_) =
        Cli::try_parse_from(["mappings", "serve", "--sync-cron", "0 */6 * * *"])?.command
    else {
        unreachable!()
    };
    let Operation::Maintenance(command) = Cli::try_parse_from([
        "mappings",
        "maintenance",
        "run",
        "--workers",
        "1",
        "--coordination-database-url",
        shared,
    ])?
    .command
    else {
        unreachable!()
    };
    let Action::Run(settings) = command.action;
    let url = second.as_str();
    std::thread::scope(|scope| -> Result<()> {
        let handle = scope.spawn(|| {
            second_definitions.run(|| {
                foreground(url, Job::Sync, None, move |url, progress| {
                    settings.sync(&url, None, &progress)
                })
            })
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        let ready = loop {
            let synced: Vec<String> = runtime.block_on(
                sqlx::query_scalar("SELECT source FROM ingestion.sources WHERE revision > 0")
                    .fetch_all(&mut conn),
            )?;
            if !synced.is_empty() || Instant::now() >= deadline || handle.is_finished() {
                break synced;
            }
            std::thread::sleep(Duration::from_millis(25));
        };
        drop(held);
        handle.join().unwrap()?;
        assert_eq!(ready, [AnimeTracker.id()]);
        Ok(())
    })?;
    let current: i64 = runtime.block_on(
        sqlx::query_scalar(
            "SELECT count(*) FROM ingestion.sources AS s
             INNER JOIN ingestion.projection_cursor AS p USING (source)
             WHERE s.revision = p.revision AND p.key IS NULL",
        )
        .fetch_one(&mut conn),
    )?;
    assert_eq!(current, 2);
    assert!(
        runtime.block_on(
            sqlx::query_scalar::<_, bool>("SELECT to_regnamespace('ingestion') IS NULL")
                .fetch_one(&mut control)
        )?
    );
    Ok(())
}
