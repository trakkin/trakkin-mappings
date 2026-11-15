#[cfg(test)]
mod tests;

use std::{num::NonZeroUsize, path::PathBuf, sync::Arc};

use anyhow::{Context, Result};
use clap::{Args, Subcommand};
use serde_json::json;
use tokio::runtime::Builder;
use trakkin_mappings_discovery::RuleSet;
use trakkin_mappings_source::{SyncOptions, storage::OBSERVATION_CONNECTIONS};

use super::{
    database_url, discovery,
    io::write_json,
    source::{self, sync},
};

#[derive(Args)]
pub(super) struct Command {
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    #[command(about = "Sync and index all sources, then stage proposals for review")]
    Run {
        #[arg(
            long,
            value_name = "URL",
            help = "PostgreSQL URL; defaults to TRAKKIN_MAPPINGS_DATABASE_URL"
        )]
        database_url: Option<String>,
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
        rules: Option<PathBuf>,
    },
}

impl Command {
    pub(super) fn run(self) -> Result<()> {
        let Action::Run {
            database_url: url,
            workers,
            rules,
        } = self.action;
        let url = database_url(url)?;
        let rules = rules.context("Set --rules or TRAKKIN_MAPPINGS_RULES to stage proposals")?;
        let rules = Arc::new(RuleSet::load(&rules)?);
        let report = sync::run(&url, None, None, SyncOptions::default(), workers)?;
        source::index(&url, None, false)?;
        let discovery = Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(discovery::propose(&url, rules, OBSERVATION_CONNECTIONS))?;
        write_json(&json!({
            "sync": report,
            "discovery": {
                "base": discovery.base, "add": discovery.add,
                "replace": discovery.replace, "withdraw": discovery.withdraw,
            },
        }))
    }
}
