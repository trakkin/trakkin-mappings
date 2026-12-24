use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result};
use sqlx::PgPool;
use tokio::runtime::Handle;
use trakkin_fixtures::{Universe, corpus};
use trakkin_mappings_changelog::{Changelog, History};
use trakkin_mappings_cli::worker::Progress;
use trakkin_mappings_corpus::Corpus;
use trakkin_mappings_discovery::{self as discovery, RuleSet, Sink};
use trakkin_mappings_index::{Index, Projection};
use trakkin_mappings_maintenance::Job;
use trakkin_mappings_source::{
    storage::{self, OBSERVATION_CONNECTIONS},
    testing::generated,
};
use trakkin_mappings_web::{find_partly_mapped, testing};

#[derive(Clone)]
pub(super) struct Catalog {
    pub root: PathBuf,
    pub url: String,
    pub world: Universe,
    pub updated: bool,
}

impl Catalog {
    pub fn execute(&self, job: Job, source: Option<&str>, progress: &Progress) -> Result<()> {
        match job {
            Job::Sync => {
                self.sync(source, progress)?;
                Handle::current().block_on(async {
                    let pool = PgPool::connect(&self.url).await?;
                    self.record(&pool, source).await?;
                    Ok(Index::new(pool).count_coverage().await?)
                })
            }
            Job::Index => {
                for definition in &generated::SOURCES {
                    if source.is_some_and(|name| name != definition.namespace) {
                        continue;
                    }
                    let name = definition.namespace;
                    progress.source(name, "Indexing");
                    storage::index_native(&self.url, name)?;
                    progress.source(name, "Indexed");
                }
                Handle::current().block_on(async {
                    let pool = PgPool::connect(&self.url).await?;
                    Ok(Index::new(pool).count_coverage().await?)
                })
            }
            Job::Corpus | Job::Discovery => {
                let mut checkout = corpus::checkout(&self.root)?;
                Handle::current().block_on(async {
                    let pool = PgPool::connect(&self.url).await?;
                    if job == Job::Corpus {
                        self.refresh(&pool, &mut checkout, progress).await
                    } else {
                        self.propose(&pool, &mut checkout, progress).await
                    }
                })
            }
        }
    }

    pub fn sync(&self, source: Option<&str>, progress: &Progress) -> Result<()> {
        let reports = generated::ingest(&self.url, &self.world, self.updated, source, |service| {
            progress.check()?;
            progress.source(service.id(), "Synchronizing");
            Ok(())
        })?;
        for (service, report) in reports {
            let message = format!("{} changed, {} unchanged", report.changed, report.unchanged);
            eprintln!("{service}: {message}");
            progress.source(service.id(), message);
        }
        Ok(())
    }

    pub async fn record(&self, pool: &PgPool, source: Option<&str>) -> Result<()> {
        let changelog = Changelog::new(pool.clone());
        for definition in &generated::SOURCES {
            if source.is_none_or(|name| name == definition.namespace) {
                changelog.record_entries(definition, true).await?;
            }
        }
        Ok(())
    }

    pub async fn refresh(
        &self,
        pool: &PgPool,
        checkout: &mut Corpus,
        progress: &Progress,
    ) -> Result<()> {
        progress.set("Updating corpus");
        let index = Index::new(pool.clone());
        let _coordinator = index.coordinate().await?;
        index
            .bind(checkout.instance(), &testing::location()?, false)
            .await?;
        let (status, _) = index.refresh(checkout, Projection::Delta).await?;
        if let Some(target) = &status.visible {
            let history = History::open(&checkout.location())?;
            Changelog::new(pool.clone())
                .record_mappings(&history, target)
                .await?;
        }
        index.count_coverage().await?;
        progress.set(format!("{} assertions", status.assertion_count));
        Ok(())
    }

    pub async fn propose(
        &self,
        pool: &PgPool,
        checkout: &mut Corpus,
        progress: &Progress,
    ) -> Result<()> {
        let status = Index::new(pool.clone())
            .status()
            .await?
            .context("Missing corpus index")?;
        let revision = status.visible.context("Missing indexed revision")?;
        let snapshot = checkout.resume(&revision)?;
        if snapshot.is_empty() {
            progress.set("Empty corpus");
            return Ok(());
        }
        let path = Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../runners/video/discovery"
        ));
        let mut rules = RuleSet::load(path)?;
        rules.as_of = "2026-01-01".parse()?;
        let options = discovery::Options {
            job: progress.discovery_job(),
            approval: None,
            resolutions: Default::default(),
            rules: Arc::new(rules),
            connections: OBSERVATION_CONNECTIONS,
        };
        let tracker = progress.clone();
        let report = discovery::run(
            pool,
            &self.url,
            snapshot,
            Sink::Propose,
            &options,
            move |step| {
                tracker.discovery(&step);
            },
        )
        .await?;
        find_partly_mapped(pool, &self.url, OBSERVATION_CONNECTIONS).await?;
        progress.set(format!(
            "Proposed edits: {} additions, {} replacements, {} withdrawals",
            report.add, report.replace, report.withdraw
        ));
        eprintln!(
            "{} indexed, {} records, {} additions, incremental: {}",
            status.assertion_count, report.items, report.add, report.incremental
        );
        Ok(())
    }
}
