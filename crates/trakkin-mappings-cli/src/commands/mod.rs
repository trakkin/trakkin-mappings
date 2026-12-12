mod corpus;
mod discovery;
mod io;
mod language;
mod maintenance;
mod serve;
mod source;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use trakkin_mappings_source::registry::registered;

#[derive(Parser)]
#[command(version, about = "Manage Trakkin mappings and source catalogs")]
struct Cli {
    #[command(subcommand)]
    command: Operation,
}

#[derive(Subcommand)]
enum Operation {
    #[command(about = "Format and check mapping documents")]
    Language(language::Command),
    #[command(about = "Work with a Git repository of reviewed mappings")]
    Corpus(corpus::Command),
    #[command(about = "Find potential matches between catalogs and review past runs")]
    Discovery(discovery::Command),
    #[command(about = "Run catalog maintenance", hide = registered().is_empty())]
    Maintenance(maintenance::Command),
    #[command(about = "Sync and search source catalogs", hide = registered().is_empty())]
    Source(source::Command),
    #[command(about = "Start the web application and background jobs")]
    Serve(serve::Command),
    #[command(about = "Check that the local application is ready")]
    Healthcheck,
}

pub(super) fn run() -> Result<()> {
    match Cli::parse().command {
        Operation::Language(command) => command.run(),
        Operation::Corpus(command) => command.run(),
        Operation::Discovery(command) => command.run(),
        Operation::Maintenance(command) => {
            require_sources()?;
            command.run()
        }
        Operation::Source(command) => {
            require_sources()?;
            command.run()
        }
        Operation::Serve(command) => command.run(),
        Operation::Healthcheck => Ok(trakkin_mappings_web::healthcheck()?),
    }
}

fn require_sources() -> Result<()> {
    anyhow::ensure!(
        !registered().is_empty(),
        "This command requires a runner with catalog sources"
    );
    Ok(())
}

fn database_url(explicit: Option<String>) -> Result<String> {
    explicit
        .or_else(|| std::env::var("TRAKKIN_MAPPINGS_DATABASE_URL").ok())
        .filter(|url| !url.trim().is_empty())
        .context("Set --database-url or TRAKKIN_MAPPINGS_DATABASE_URL")
}
