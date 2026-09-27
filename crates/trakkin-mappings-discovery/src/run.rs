use std::fmt;

use anyhow::Result;
use sqlx::{Connection, PgPool};
use trakkin_mappings_corpus::Snapshot;
use trakkin_mappings_language::Identifier;

use crate::{catalog::Catalog, report::Report, rules::engine};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stage {
    Loading,
    Matching,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Progress {
    pub stage: Stage,
    pub rule: Option<Identifier>,
    pub done: usize,
    pub total: Option<usize>,
}

impl Progress {
    fn stage(stage: Stage) -> Self {
        Self {
            stage,
            rule: None,
            done: 0,
            total: None,
        }
    }
}

impl fmt::Display for Progress {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.stage)?;
        if let Some(rule) = &self.rule {
            write!(formatter, ": {rule}")?;
            if let Some(total) = self.total {
                write!(formatter, " ({}/{total})", self.done + 1)?;
            }
        }
        Ok(())
    }
}

impl fmt::Display for Stage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Loading => "Loading source records",
            Self::Matching => "Matching records",
        })
    }
}

pub async fn run(
    pool: &PgPool,
    snapshot: &Snapshot,
    progress: impl Fn(Progress) + Send + Sync,
) -> Result<Report> {
    trakkin_mappings_source::storage::install(pool).await?;
    let mut conn = pool.acquire().await?;
    progress(Progress::stage(Stage::Loading));
    let mut tx = conn
        .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .await?;
    let catalog = Catalog::load(&mut tx, &namespaces(snapshot), &classes(snapshot)).await?;
    let runs = engine::run_rules(&mut tx, &catalog, &progress).await?;
    tx.commit().await?;
    Ok(Report::new(runs, snapshot, &catalog))
}

fn namespaces(snapshot: &Snapshot) -> Vec<&str> {
    snapshot
        .manifest()
        .namespaces
        .keys()
        .map(|namespace| namespace.as_str())
        .filter(|namespace| trakkin_mappings_source::registry::definition(namespace).is_some())
        .collect()
}

fn classes(snapshot: &Snapshot) -> Vec<String> {
    snapshot
        .manifest()
        .classes
        .iter()
        .map(ToString::to_string)
        .collect()
}
