pub(super) mod sync;
#[cfg(test)]
mod tests;

use std::num::NonZeroUsize;

use anyhow::{Context, Result};
use clap::{
    Args, Subcommand,
    builder::{PossibleValuesParser, TypedValueParser},
};
use serde_json::json;
use trakkin_mappings_index::Index;
use trakkin_mappings_language::NativeRef;
use trakkin_mappings_maintenance::Job;
use trakkin_mappings_source::{
    SyncOptions,
    projection::{Observation, domains, observation_key},
    registry::{SourceDefinition, definition, registered},
    storage::{PostgresStore, with_observations},
};

use super::{database_url, io::write_json, maintenance};
use crate::worker::Progress;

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
    #[command(about = "Index saved records for search and matching")]
    Index {
        #[arg(value_parser = source_parser())]
        source: Option<&'static SourceDefinition>,
        #[arg(
            long,
            requires = "source",
            help = "Rebuild the selected source's index from saved records without fetching them again"
        )]
        rebuild: bool,
    },
    #[command(
        about = "Sync one source or all installed sources. Interrupted syncs resume by default"
    )]
    Sync {
        #[command(flatten)]
        coordination: sync::Coordination,
        #[arg(value_parser = source_parser())]
        source: Option<&'static SourceDefinition>,
        #[arg(
            long,
            default_value = "4",
            conflicts_with = "source",
            help = "Maximum sources to sync at once when syncing all sources"
        )]
        workers: NonZeroUsize,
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
        #[arg(
            long = "catalogue",
            requires = "source",
            help = "Sync only the catalog with this root domain. Defaults to all catalogs"
        )]
        domain: Option<String>,
    },
    #[command(about = "Remove superseded history across all catalogs of a source")]
    Prune {
        #[arg(value_parser = source_parser())]
        source: &'static SourceDefinition,
        #[arg(
            long,
            help = "Last fully consumed revision. Older change cursors will expire"
        )]
        through: i64,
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
    #[command(about = "Show the catalog metadata derived from a saved record")]
    Project { reference: NativeRef },
    #[command(about = "Search the current index by title or exact ID")]
    Search {
        #[arg(value_parser = source_parser())]
        source: &'static SourceDefinition,
        query: String,
        #[arg(long, default_value = "")]
        after: String,
        #[arg(long, default_value_t = 25)]
        limit: usize,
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
            Action::Index { source, rebuild } => {
                let url = database_url(self.database_url)?;
                return maintenance::foreground(
                    &url,
                    Job::Index,
                    source.map(|s| s.namespace),
                    move |url, progress| index(&url, source, rebuild, &progress),
                );
            }
            Action::Project { reference } => {
                return project(self.database_url, &reference);
            }
            Action::Search {
                source,
                query,
                after,
                limit,
            } => {
                return search(self.database_url, source.namespace, &query, &after, limit);
            }
            Action::Sync {
                coordination,
                source,
                workers,
                full,
                restart,
                domain,
            } => {
                if let (Some(source), Some(root)) = (source, &domain) {
                    source.select(root)?;
                }
                let url = database_url(self.database_url)?;
                maintenance::foreground(
                    &url,
                    Job::Sync,
                    source.map(|s| s.namespace),
                    move |url, progress| {
                        coordination.run(
                            &url,
                            source,
                            domain.as_deref(),
                            SyncOptions { full, restart },
                            workers,
                            &progress,
                        )
                    },
                )?
            }
            Action::Prune { source, through } => {
                let url = database_url(self.database_url)?;
                let mut storage = open_storage(&url, source, source.domains)?;
                serde_json::to_value(storage.prune_history(through)?)?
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

pub(super) fn index(
    url: &str,
    source: Option<&SourceDefinition>,
    rebuild: bool,
    progress: &Progress,
) -> Result<()> {
    for source in source.map_or(registered(), std::slice::from_ref) {
        progress.check()?;
        progress.set(format!("Indexing {}", source.namespace));
        if rebuild {
            trakkin_mappings_source::storage::rebuild_native(url, source.namespace)?;
        } else {
            trakkin_mappings_source::storage::index_native(url, source.namespace)?;
        }
        eprintln!("Indexed {}", source.namespace);
        progress.set(format!("Indexed {}", source.namespace));
    }
    progress.set("Counting coverage");
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let pool = sqlx::PgPool::connect(url).await?;
            Index::install(&pool).await?;
            Index::new(pool).count_coverage().await
        })?;
    Ok(())
}

fn open_storage(url: &str, source: &SourceDefinition, domains: &[&str]) -> Result<PostgresStore> {
    PostgresStore::connect(url, source.namespace, domains)
        .with_context(|| format!("Open ingestion storage for {}", source.namespace))
}

fn project(url: Option<String>, reference: &NativeRef) -> Result<()> {
    if domains(reference.namespace()).is_none() {
        return write_json(&json!({"reference": reference, "state": "unmirrored"}));
    }
    let key = observation_key(reference)?;
    let projected = with_observations(&database_url(url)?, |reader| {
        match reader.get(reference.namespace(), &key)? {
            Some(record) => Ok(serde_json::to_value(Observation::project(
                reference, &record,
            )?)?),
            None => Ok(json!({"reference": reference, "state": "unacquired"})),
        }
    })?;
    write_json(&projected)
}

fn search(
    url: Option<String>,
    namespace: &str,
    query: &str,
    after: &str,
    limit: usize,
) -> Result<()> {
    use trakkin_mappings_source::storage::{
        catalog::Catalog,
        filters::{Filters, search_term},
        search::Search,
    };
    let search = Search {
        term: search_term(query).map_err(anyhow::Error::msg)?,
        filters: Filters::default().from_source(namespace.to_owned()),
        ..Search::default()
    };
    let url = database_url(url)?;
    let after = (!after.is_empty())
        .then(|| after.parse().map_err(anyhow::Error::msg))
        .transpose()?;
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let pool = sqlx::PgPool::connect(&url).await?;
            let catalog = Catalog::new(pool);
            let page = catalog
                .search(&search, after, u32::try_from(limit)?)
                .await?;
            let next = page.next.map(|cursor| cursor.to_string());
            write_json(&json!({"entries": page.entries, "next": next}))
        })
}
