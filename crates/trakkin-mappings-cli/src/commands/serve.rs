use std::time::Duration;

use anyhow::Result;
use clap::Args;
use tokio::runtime::Builder;
use trakkin_mappings_web::Server;

use super::database_url;

#[derive(Args)]
pub(super) struct Command {
    #[arg(
        long,
        value_name = "URL",
        help = "PostgreSQL URL; defaults to TRAKKIN_MAPPINGS_DATABASE_URL"
    )]
    database_url: Option<String>,
}

impl Command {
    pub(super) fn run(self) -> Result<()> {
        let url = database_url(self.database_url)?;
        let runtime = Builder::new_multi_thread().enable_all().build()?;
        let result = runtime.block_on(async { Server::bind(url).await?.serve().await });
        runtime.shutdown_timeout(Duration::from_secs(5));
        result
    }
}
