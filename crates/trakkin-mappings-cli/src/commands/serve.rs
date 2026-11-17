use std::time::Duration;

use anyhow::Result;
use clap::Args;
use tokio::runtime::Builder;
use trakkin_mappings_maintenance::{Job, Origin};
use trakkin_mappings_source::registry::registered;

use super::{corpus::Follow, database_url, maintenance::Settings};
use crate::worker;

#[derive(Args)]
pub(super) struct Command {
    #[command(flatten)]
    settings: Settings,
    #[command(flatten)]
    follow: Follow,
}

impl Command {
    pub(super) fn run(mut self) -> Result<()> {
        let url = database_url(self.settings.database_url.take())?;
        let runtime = Builder::new_multi_thread().enable_all().build()?;
        let result = runtime.block_on(self.serve(url));
        runtime.shutdown_timeout(Duration::from_secs(5));
        result
    }

    async fn serve(self, url: String) -> Result<()> {
        let config = trakkin_mappings_web::Maintenance {
            corpus: self.follow.corpus.is_some(),
            discovery: self.settings.rules.is_some() && !registered().is_empty(),
        };
        let server = trakkin_mappings_web::Server::bind(url.clone(), config).await?;
        let queue = worker::connect(&url).await?;
        if config.corpus {
            queue.submit(Job::Corpus, None, Origin::Startup).await?;
        }
        let workers = worker::run(&queue, move |job, source, progress| {
            self.settings
                .execute(&url, self.follow, job, source, progress)
        });
        tokio::select! {
            result = server.serve() => result,
            () = workers => unreachable!(),
        }
    }
}
