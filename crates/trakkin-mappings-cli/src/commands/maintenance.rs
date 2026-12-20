#[cfg(test)]
mod tests;

use std::{num::NonZeroUsize, path::PathBuf, sync::Arc};

use anyhow::{Context, Result};
use clap::{Args, Subcommand};
use serde_json::{Value, json};
use tokio::runtime::Builder;
use trakkin_mappings_discovery::RuleSet;
use trakkin_mappings_maintenance::Job;
use trakkin_mappings_source::{
    SyncOptions,
    registry::{self, SourceDefinition},
    storage::OBSERVATION_CONNECTIONS,
};
use trakkin_mappings_web::DiscoveryPublisher;

use super::{
    corpus::{self, Follow},
    database_url, discovery,
    io::write_json,
    source::{self, sync::Coordination},
};
use crate::worker::{self, Progress};

#[derive(Args)]
pub(super) struct Command {
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    #[command(about = "Sync and index all sources, then stage proposals for review")]
    Run(Settings),
}

#[derive(Args, Clone)]
pub(super) struct Settings {
    #[arg(
        long,
        value_name = "URL",
        help = "PostgreSQL URL; defaults to TRAKKIN_MAPPINGS_DATABASE_URL"
    )]
    pub(super) database_url: Option<String>,
    #[command(flatten)]
    coordination: Coordination,
    #[arg(
        long,
        env = "TRAKKIN_MAPPINGS_WORKERS",
        default_value = "4",
        help = "Maximum sources to sync at once"
    )]
    workers: NonZeroUsize,
    #[arg(
        long,
        env = "TRAKKIN_MAPPINGS_RULES",
        help = "Trusted discovery rules directory"
    )]
    pub(super) rules: Option<PathBuf>,
}

impl Command {
    pub(super) fn run(self) -> Result<()> {
        let Action::Run(mut settings) = self.action;
        let url = database_url(settings.database_url.take())?;
        settings
            .rules
            .as_ref()
            .context("Set --rules or TRAKKIN_MAPPINGS_RULES to stage proposals")?;
        let sync = settings.clone();
        let report = foreground(&url, Job::Sync, None, move |url, progress| {
            sync.sync(&url, None, &progress)
        })?;
        let discovery = foreground(&url, Job::Discovery, None, move |url, progress| {
            settings.propose(&url, &progress, None)
        })?;
        write_json(&json!({"sync": report, "discovery": discovery}))
    }
}

impl Settings {
    pub(super) fn execute(
        &self,
        url: &str,
        follow: Follow,
        publisher: Option<&DiscoveryPublisher>,
        job: Job,
        source: Option<&str>,
        progress: &Progress,
    ) -> Result<()> {
        let selected = source
            .map(|name| registry::definition(name).context("Unknown source"))
            .transpose()?;
        match job {
            Job::Sync => {
                self.sync(url, selected, progress)?;
            }
            Job::Index => source::index(url, selected, false, progress)?,
            Job::Corpus => {
                progress.set("Updating corpus");
                let report = corpus::index(follow, url, trakkin_mappings_index::Projection::Delta)?;
                progress.set(format!("{} assertions", report["assertion_count"]));
            }
            Job::Discovery => {
                self.propose(url, progress, publisher)?;
            }
        }
        Ok(())
    }

    fn sync(
        &self,
        url: &str,
        selected: Option<&SourceDefinition>,
        progress: &Progress,
    ) -> Result<Value> {
        let report = self.coordination.run(
            url,
            selected,
            None,
            SyncOptions::default(),
            self.workers,
            progress,
        )?;
        source::index(url, selected, false, progress)?;
        Ok(report)
    }

    fn propose(
        &self,
        url: &str,
        progress: &Progress,
        publisher: Option<&DiscoveryPublisher>,
    ) -> Result<Value> {
        let path = self.rules.as_deref().context("Missing discovery rules")?;
        let rules = Arc::new(RuleSet::load(path)?);
        let report = tokio::runtime::Handle::current().block_on(discovery::propose(
            url,
            rules,
            OBSERVATION_CONNECTIONS,
            progress.clone(),
            publisher,
        ))?;
        let action = if report.awaiting_review {
            let withdrawals = if report.mass_withdrawal {
                report.withdraw
            } else {
                0
            };
            let reasons = [
                (withdrawals, "withdrawals"),
                (report.verified.address_conflicts.len(), "address conflicts"),
                (report.coverage_alerts.len(), "coverage alerts"),
            ]
            .into_iter()
            .filter(|(count, _)| *count > 0)
            .map(|(count, label)| format!("{label} ({count})"))
            .collect::<Vec<_>>()
            .join(", ");
            format!("Publication held for review: {reasons}. Suggestions unchanged")
        } else if let Some(commit) = &report.commit {
            format!("Published {}", &commit[..12])
        } else if publisher.is_some() {
            "No eligible changes to publish".to_owned()
        } else {
            "Proposed edits".to_owned()
        };
        progress.set(format!(
            "{action}: {} additions, {} replacements, {} withdrawals",
            report.add, report.replace, report.withdraw
        ));
        Ok(json!({
            "run": report.run, "base": report.base, "add": report.add,
            "replace": report.replace, "withdraw": report.withdraw,
            "awaiting_review": report.awaiting_review,
        }))
    }
}

pub(super) fn foreground<T: Send + 'static>(
    url: &str,
    job: Job,
    source: Option<&str>,
    work: impl FnOnce(String, Progress) -> Result<T> + Send + 'static,
) -> Result<T> {
    Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let queue = worker::connect(url).await?;
            let lease = queue.foreground(job, source).await?;
            let url = url.to_owned();
            worker::perform(lease, move |progress| work(url, progress))
                .await?
                .context("Job cancelled")
        })
}
