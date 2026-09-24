mod sync;

use anyhow::{Context, Result};
use clap::{
    Args, Subcommand,
    builder::{PossibleValuesParser, TypedValueParser},
};
use serde_json::json;
use trakkin_mappings_source::{
    SyncOptions,
    registry::{SourceDefinition, definition, registered},
    storage::PostgresStore,
};

use super::database_url;

#[derive(Args)]
pub struct Command {
    #[arg(
        long,
        global = true,
        value_name = "URL",
        help = "PostgreSQL connection URL; defaults to TRAKKIN_MAPPINGS_DATABASE_URL"
    )]
    database_url: Option<String>,
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    #[command(about = "Sync a source. An interrupted sync resumes by default")]
    Sync {
        #[arg(value_parser = source_parser())]
        source: &'static SourceDefinition,
        #[arg(
            long,
            help = "Refresh the entire catalog and check for removed records"
        )]
        full: bool,
        #[arg(
            long,
            help = "Discard unfinished work. Keep saved records and the last successful checkpoint"
        )]
        restart: bool,
    },
    #[command(about = "Show sync status for each saved set of domains")]
    Status {
        #[arg(value_parser = source_parser())]
        source: &'static SourceDefinition,
    },
    #[command(
        about = "Show a stored record and its fetch details, even if the source has since deleted it"
    )]
    Show {
        #[arg(value_parser = source_parser())]
        source: &'static SourceDefinition,
        key: String,
    },
}

fn source_parser() -> impl TypedValueParser<Value = &'static SourceDefinition> {
    PossibleValuesParser::new(registered().iter().map(|source| source.namespace))
        .map(|namespace| definition(&namespace).expect("registered source"))
}

fn select_domains(source: &SourceDefinition, selected: Option<&str>) -> Result<Vec<&'static str>> {
    let Some(selected) = selected else {
        return Ok(source.domains.to_vec());
    };
    let domain = source
        .domains
        .iter()
        .copied()
        .find(|domain| *domain == selected)
        .with_context(|| {
            format!(
                "Unsupported domain {selected} for {}; choose {}",
                source.namespace,
                source.domains.join(", ")
            )
        })?;
    Ok(vec![domain])
}

impl Command {
    pub fn run(self) -> Result<()> {
        let value = match self.action {
            Action::Sync {
                source,
                full,
                restart,
            } => {
                let url = database_url(self.database_url)?;
                sync::run(&url, source, SyncOptions { full, restart })?
            }
            Action::Status { source } => {
                let url = database_url(self.database_url)?;
                let mut storage = open_storage(&url, source, source.domains)?;
                serde_json::to_value(trakkin_mappings_source::status(&mut storage)?)?
            }
            Action::Show { source, key } => {
                let (domain, _) = key
                    .split_once(':')
                    .filter(|(_, native)| !native.is_empty())
                    .context("Use a qualified native key in the form kind:id")?;
                let domains = select_domains(source, Some(domain))?;
                let url = database_url(self.database_url)?;
                let record = open_storage(&url, source, &domains)?
                    .get(&key)?
                    .with_context(|| format!("No record {key} in {}", source.namespace))?;
                json!({"source": source.namespace, "record": record})
            }
        };
        println!("{}", serde_json::to_string_pretty(&value)?);
        Ok(())
    }
}

fn open_storage(url: &str, source: &SourceDefinition, domains: &[&str]) -> Result<PostgresStore> {
    PostgresStore::connect(url, source.namespace, domains)
        .with_context(|| format!("Open ingestion storage for {}", source.namespace))
}
