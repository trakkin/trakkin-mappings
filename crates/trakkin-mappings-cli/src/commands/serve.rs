use std::time::Duration;

use anyhow::{Context, Result};
use chrono::Utc;
use clap::Args;
use tokio::{runtime::Builder, time::sleep};
use trakkin_mappings_maintenance::{Job, Origin, Queue, Schedule};
use trakkin_mappings_source::registry::registered;

use super::{corpus::Follow, database_url, maintenance::Settings, require_sources};
use crate::worker;

#[derive(Args)]
pub(super) struct Command {
    #[command(flatten)]
    settings: Settings,
    #[command(flatten)]
    follow: Follow,
    #[arg(
        long,
        env = "TRAKKIN_MAPPINGS_CORPUS_CRON",
        value_name = "CRON",
        help = "Refresh the corpus on a five-field UTC schedule"
    )]
    corpus_cron: Option<Schedule>,
    #[arg(
        long,
        env = "TRAKKIN_MAPPINGS_SYNC_CRON",
        value_name = "CRON",
        help = "Sync and index sources on a five-field UTC schedule"
    )]
    sync_cron: Option<Schedule>,
    #[arg(
        long,
        env = "TRAKKIN_MAPPINGS_DISCOVERY_CRON",
        value_name = "CRON",
        help = "Run proposal discovery on a five-field UTC schedule"
    )]
    discovery_cron: Option<Schedule>,
    #[arg(
        long,
        env = "TRAKKIN_MAPPINGS_AUTO_PUBLISH",
        help = "Publish eligible mappings to GitHub before staging suggestions for review"
    )]
    auto_publish: bool,
}

impl Command {
    pub(super) fn run(mut self) -> Result<()> {
        let url = database_url(self.settings.database_url.take())?;
        let discovery = self.discovery_cron.is_some() || self.auto_publish;
        if self.sync_cron.is_some() || discovery {
            require_sources()?;
        }
        if discovery {
            self.settings
                .rules
                .as_ref()
                .context("Set --rules or TRAKKIN_MAPPINGS_RULES to stage proposals")?;
        }
        let runtime = Builder::new_multi_thread().enable_all().build()?;
        let result = runtime.block_on(self.serve(url));
        runtime.shutdown_timeout(Duration::from_secs(5));
        result
    }

    async fn serve(self, url: String) -> Result<()> {
        let config = trakkin_mappings_web::Maintenance {
            corpus: self.follow.corpus.is_some(),
            auto_publish: self.auto_publish,
            discovery: self.settings.rules.is_some() && !registered().is_empty(),
        };
        let server = trakkin_mappings_web::Server::bind(url.clone(), config).await?;
        let publisher = server.discovery_publisher();
        let queue = worker::connect(&url).await?;
        queue
            .configure(
                &[
                    (Job::Corpus, self.corpus_cron),
                    (Job::Sync, self.sync_cron),
                    (Job::Discovery, self.discovery_cron),
                ],
                Utc::now(),
            )
            .await?;
        queue.tick().await?;
        if config.corpus {
            queue.submit(Job::Corpus, None, Origin::Startup).await?;
        }
        let workers = worker::run(&queue, move |job, source, progress| {
            self.settings
                .execute(&url, self.follow, publisher.as_ref(), job, source, progress)
        });
        tokio::select! {
            result = server.serve() => result,
            () = schedule(&queue) => unreachable!(),
            () = workers => unreachable!(),
        }
    }
}

async fn schedule(queue: &Queue) {
    loop {
        sleep(Duration::from_secs(1)).await;
        if let Err(error) = queue.tick().await {
            eprintln!("Schedule check failed: {error:#}");
        }
    }
}
