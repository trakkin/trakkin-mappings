use std::{collections::BTreeMap, fmt, num::NonZeroUsize, sync::Arc};

use anyhow::{Result, ensure};
use sqlx::{Connection, PgConnection, PgPool};
use trakkin_mappings_corpus::{Corpus, PatchLimits, Snapshot};
use trakkin_mappings_language::Identifier;

use crate::{
    catalog::Catalog,
    pairs,
    pairs::RuleStats,
    patch,
    report::{Outcome, Report, RuleCheck},
    rules::{
        RuleSet,
        engine::{self, RuleRun},
        examples,
    },
    select::{self, Context, Selection},
    semantics::Engine,
};

const BULK_LIMITS: PatchLimits = PatchLimits {
    edits: 4_000_000,
    bytes: 1024 * 1024 * 1024,
};

#[derive(Clone)]
pub struct Options {
    pub rules: Arc<RuleSet>,
    pub connections: NonZeroUsize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stage {
    Loading,
    Matching,
    Verifying,
    Staging,
    Publishing,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Progress {
    pub stage: Stage,
    pub rule: Option<Identifier>,
    pub done: usize,
    pub total: Option<usize>,
}

type Discovery = (Selection, BTreeMap<String, RuleStats>);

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
        } else if let Some(total) = self.total {
            write!(
                formatter,
                ": {}/{total} ({}%)",
                self.done,
                self.done * 100 / total.max(1)
            )?;
        } else if self.done > 0 {
            write!(formatter, ": {}", self.done)?;
        }
        Ok(())
    }
}

impl fmt::Display for Stage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Loading => "Loading source records",
            Self::Matching => "Matching records",
            Self::Verifying => "Verifying mappings",
            Self::Staging => "Preparing changes",
            Self::Publishing => "Publishing Git candidate",
        })
    }
}

pub async fn run(
    pool: &PgPool,
    url: &str,
    corpus: &Corpus,
    snapshot: Arc<Snapshot>,
    options: &Options,
    progress: impl Fn(Progress) + Send + Sync + 'static,
) -> Result<Report> {
    let progress: Arc<dyn Fn(Progress) + Send + Sync> = Arc::new(progress);
    trakkin_mappings_source::storage::install(pool).await?;
    let mut conn = pool.acquire().await?;
    progress(Progress::stage(Stage::Loading));
    let (catalog, runs) = find(&mut conn, &snapshot, &options.rules, &*progress).await?;
    let engine = Engine::for_pins(&catalog.pins);
    let url = url.to_owned();
    let connections = options.connections;
    let notify = progress.clone();
    let (catalog, snapshot, discovered) = trakkin_mappings_source::registry::blocking(move || {
        let context = Context {
            url: &url,
            connections,
            catalog: &catalog,
            snapshot: &snapshot,
            progress: &*progress,
        };
        let discovered = discover(&context, runs)?;
        Ok::<_, anyhow::Error>((catalog, snapshot, discovered))
    })
    .await??;
    let (selection, rules) = discovered;
    notify(Progress::stage(Stage::Staging));
    let mut tx = conn.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
        .execute(&mut *tx)
        .await?;
    let fresh = crate::catalog::pins(&mut tx, &namespaces(&snapshot)).await?;
    ensure!(
        fresh == catalog.pins,
        "Projection advanced during selection; recompute discovery"
    );
    let decisions = patch::decisions(
        &mut tx,
        &selection.mappings,
        &selection.unavailable,
        &snapshot,
        &catalog,
    )
    .await?;
    tx.commit().await?;
    let patch = decisions.patch;
    let outcome = Outcome {
        engine,
        rules,
        selection: &selection,
        patch: &patch,
    };
    let mut report = Report::new(outcome, &options.rules, &snapshot, &catalog);
    report.record(decisions.changes);
    let candidate =
        corpus.prepare_local(&snapshot, &patch, BULK_LIMITS, &report.commit_message())?;
    report.commit = candidate.commit().map(ToString::to_string);
    notify(Progress::stage(Stage::Publishing));
    candidate.publish()?;
    Ok(report)
}

fn discover(context: &Context, runs: Vec<RuleRun>) -> Result<Discovery> {
    let mut claims = Vec::new();
    let mut stats = BTreeMap::new();
    for run in runs {
        let (found, rule_stats) = pairs::claims(context.catalog, &run);
        claims.extend(found);
        stats.insert(run.rule.name.to_string(), rule_stats);
    }
    Ok((select::select(context, claims)?, stats))
}

pub async fn check_rules(
    pool: &PgPool,
    snapshot: &Snapshot,
    ruleset: &RuleSet,
    progress: impl Fn(Progress) + Send + Sync,
) -> Result<RuleCheck> {
    let mut conn = pool.acquire().await?;
    let (catalog, runs) = find(&mut conn, snapshot, ruleset, &progress).await?;
    Ok(RuleCheck {
        items: catalog.rows.len(),
        rules: runs
            .iter()
            .map(|run| (run.rule.name.to_string(), pairs::claims(&catalog, run).1))
            .collect(),
        examples: examples::check_examples(ruleset, &catalog, &runs),
    })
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

async fn find(
    conn: &mut PgConnection,
    snapshot: &Snapshot,
    ruleset: &RuleSet,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<(Catalog, Vec<RuleRun>)> {
    let mut tx = conn
        .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .await?;
    let sources = namespaces(snapshot);
    let classes = classes(snapshot);
    let catalog = Catalog::load(&mut tx, &sources, &classes, progress).await?;
    let runs = engine::run_rules(&mut tx, ruleset, &catalog, progress).await?;
    tx.commit().await?;
    Ok((catalog, runs))
}
