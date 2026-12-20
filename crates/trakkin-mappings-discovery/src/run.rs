use std::{collections::BTreeMap, fmt, num::NonZeroUsize, sync::Arc, time::Instant};

use anyhow::{Context as _, Result, ensure};
use futures_util::future::BoxFuture;
use sqlx::{Connection, PgConnection, PgPool, Postgres, Transaction};
use tokio_util::sync::CancellationToken;
use trakkin_mappings_corpus::{Commit, Corpus, PatchLimits, Snapshot};
use trakkin_mappings_language::{Digest, Identifier};

use crate::{
    align::{self, Alignment},
    cache::Cache,
    catalog::Catalog,
    extent::Extent,
    history, install, pairs,
    pairs::RuleStats,
    patch::{self, Unavailable},
    proposals,
    report::{Outcome, Report, RuleCheck},
    rules::{
        RuleSet, Strategy,
        calibrate::{self, Calibration},
        engine::{self, RuleRun},
        examples, score,
    },
    select::{self, Context, Selection},
    semantics::Engine,
};

const PUBLICATION_LOCK: i64 = 59_138_492;
const BULK_LIMITS: PatchLimits = PatchLimits {
    edits: 4_000_000,
    bytes: 1024 * 1024 * 1024,
};

type Push<'a> = dyn Fn(Commit, Commit) -> BoxFuture<'a, Result<()>> + Sync + 'a;

#[derive(Clone, Copy)]
pub enum Sink<'a> {
    Commit(&'a Corpus),
    Publish(&'a Corpus, &'a Push<'a>),
    Propose,
}

#[derive(Clone)]
pub struct Options {
    pub rules: Arc<RuleSet>,
    pub approval: Option<Digest>,
    pub resolutions: BTreeMap<Digest, crate::Resolution>,
    pub connections: NonZeroUsize,
    pub job: Option<JobControl>,
}

#[derive(Clone)]
pub struct JobControl {
    pub cancel: CancellationToken,
    pub begin_finalization: Arc<dyn Fn(PgPool) -> BoxFuture<'static, Result<()>> + Send + Sync>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Stage {
    Refreshing,
    Loading,
    Matching,
    Aligning,
    Verifying,
    Staging,
    Publishing,
    Finalizing,
    Published,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Progress {
    pub stage: Stage,
    pub rule: Option<Identifier>,
    pub done: usize,
    pub total: Option<usize>,
}

type Discovery = (
    Selection,
    BTreeMap<String, RuleStats>,
    BTreeMap<String, Alignment>,
);

impl Sink<'_> {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Commit(_) | Self::Publish(..) => "commit",
            Self::Propose => "propose",
        }
    }
}

impl Options {
    async fn begin_finalization(&self, pool: &PgPool) -> Result<()> {
        if let Some(job) = &self.job {
            ensure!(!job.cancel.is_cancelled(), "Job cancelled");
            (job.begin_finalization)(pool.clone()).await?;
        }
        Ok(())
    }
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
            Self::Refreshing => "Refreshing identifiers",
            Self::Loading => "Loading source records",
            Self::Matching => "Matching records",
            Self::Aligning => "Aligning structures",
            Self::Verifying => "Verifying mappings",
            Self::Staging => "Preparing proposals",
            Self::Publishing => "Publishing Git candidate",
            Self::Finalizing => "Finalizing proposals and run history",
            Self::Published => "Published candidate and proposals",
        })
    }
}

pub async fn run(
    pool: &PgPool,
    url: &str,
    snapshot: Arc<Snapshot>,
    sink: Sink<'_>,
    options: &Options,
    progress: impl Fn(Progress) + Send + Sync + 'static,
) -> Result<Report> {
    let corpus = match sink {
        Sink::Commit(corpus) | Sink::Publish(corpus, _) => Some(corpus),
        Sink::Propose => None,
    };
    let commit = corpus.is_some();
    ensure!(
        options.resolutions.is_empty() || matches!(sink, Sink::Commit(_)),
        "Resolve challenges only in a local commit"
    );
    ensure!(
        options.approval.is_none() || matches!(sink, Sink::Commit(_)),
        "Approve a reviewed patch only in a local commit"
    );
    let progress: Arc<dyn Fn(Progress) + Send + Sync> = Arc::new(progress);
    let cancel = options
        .job
        .as_ref()
        .map(|job| job.cancel.clone())
        .unwrap_or_default();
    ensure!(!cancel.is_cancelled(), "Job cancelled");
    trakkin_mappings_source::storage::install(pool).await?;
    install(pool).await?;
    let (mut conn, pid) = lock_publication(pool).await?;
    if let Some(corpus) = corpus
        && let Some((report, rows)) = history::recover(
            &mut conn,
            snapshot.commit().as_str(),
            &corpus.verify_head(snapshot.commit())?,
        )
        .await?
    {
        options.begin_finalization(pool).await?;
        progress(Progress::stage(Stage::Finalizing));
        history::finish(&mut conn, &report, &rows).await?;
        return Ok(report);
    }
    let previous = history::previous(&mut conn).await?;
    let run = history::begin(&mut conn, sink, &options.rules).await?;
    let matching = async {
        let identifiers = crate::identifiers::refresh(
            &mut conn,
            &namespaces(&snapshot),
            &classes(&snapshot),
            &options.rules,
            &*progress,
        )
        .await?;
        progress(Progress::stage(Stage::Loading));
        let (catalog, runs) = find(
            &mut conn,
            &snapshot,
            &options.rules,
            identifiers.as_ref(),
            Some(sink),
            &*progress,
        )
        .await?;
        Ok::<_, anyhow::Error>((identifiers, catalog, runs))
    };
    let (identifiers, catalog, runs) = tokio::select! {
        biased;
        () = cancel.cancelled() => {
            sqlx::query("SELECT pg_cancel_backend($1)").bind(pid).execute(pool).await?;
            anyhow::bail!("Job cancelled");
        }
        result = matching => result?,
    };
    let engine = Engine::for_pins(&catalog.pins);
    let cache = Cache::open(pool, catalog.pins.clone(), engine.fingerprint.clone()).await?;
    let url = url.to_owned();
    let rules = options.rules.clone();
    let connections = options.connections;
    let notify = progress.clone();
    let (catalog, snapshot, discovered) = trakkin_mappings_source::registry::blocking(move || {
        let context = Context {
            url: &url,
            connections,
            cache: &cache,
            catalog: &catalog,
            snapshot: &snapshot,
            progress: &*progress,
            cancel: &cancel,
        };
        let discovered = discover(&context, &rules, runs)?;
        Ok::<_, anyhow::Error>((catalog, snapshot, discovered))
    })
    .await??;
    let (mut selection, rules, alignment) = discovered;
    options.begin_finalization(pool).await?;
    notify(Progress::stage(Stage::Staging));
    let mut tx = conn.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
        .execute(&mut *tx)
        .await?;
    let selection_digest = if let Some(work) = &catalog.workset {
        work.validate(&mut tx, &snapshot, &namespaces(&snapshot), &options.rules)
            .await?;
        Some(work.reconcile(&mut tx, &run, &mut selection).await?)
    } else {
        let fresh = crate::catalog::pins(&mut tx, &namespaces(&snapshot)).await?;
        ensure!(
            fresh == catalog.pins,
            "Projection advanced during selection; recompute discovery"
        );
        sqlx::query("DELETE FROM discovery.selection_checkpoint")
            .execute(&mut *tx)
            .await?;
        None
    };
    let decisions = patch::decisions(
        &mut tx,
        &selection.mappings,
        &selection.unavailable,
        &snapshot,
        &catalog,
        commit,
        crate::challenges::Review::new(&snapshot, &engine, options),
    )
    .await?;
    if let Some(work) = &catalog.workset {
        work.checkpoint(
            &mut tx,
            &run,
            &options.rules,
            &selection,
            &decisions.recheck,
        )
        .await?;
    }
    let rows = proposals::stage(
        &mut tx,
        &decisions,
        &snapshot,
        &selection.mappings,
        catalog.pins.revisions(),
        commit,
    )
    .await?;
    tx.commit().await?;
    let patch = decisions.patch;
    let outcome = Outcome {
        run,
        engine,
        rules,
        alignment,
        selection: &selection,
        selection_digest,
        patch: &patch,
    };
    let mut report = Report::new(outcome, &options.rules, &snapshot, &catalog);
    if let Some(checkpoint) = identifiers {
        report.identifier_pairs_refreshed = Some(checkpoint.refreshed);
        report.identifiers_rebuilt = checkpoint.rebuilt;
    }
    report.changes = decisions.changes;
    report.compare(previous, snapshot.len());
    if let Some(corpus) = corpus {
        report.awaiting_review = !patch.edits.is_empty()
            && report.review_required
            && options.approval.as_ref() != Some(&report.patch_digest);
        if report.awaiting_review {
            history::finish(&mut conn, &report, &[]).await?;
            return Ok(report);
        }
        let candidate =
            corpus.prepare_local(&snapshot, &patch, BULK_LIMITS, &report.commit_message())?;
        report.commit = candidate.commit().map(ToString::to_string);
        report.base_tree = Some(corpus.verify_head(snapshot.commit())?);
        let tree = corpus.tree_id(candidate.commit().unwrap_or(snapshot.commit()))?;
        report.candidate_tree = Some(tree.clone());
        history::save_candidate(&mut conn, &report, &rows).await?;
        notify(Progress::stage(Stage::Publishing));
        let published = candidate.publish()?;
        ensure!(
            corpus.verify_head(published.as_ref().unwrap_or(snapshot.commit()))? == tree,
            "Published tree differs from discovery candidate"
        );
        if let (Sink::Publish(_, push), Some(commit)) = (sink, published) {
            push(snapshot.commit().clone(), commit).await?;
        }
        notify(Progress::stage(Stage::Finalizing));
    }
    history::finish(&mut conn, &report, &rows).await?;
    if commit {
        notify(Progress::stage(Stage::Published));
    }
    Ok(report)
}

fn discover(context: &Context, ruleset: &RuleSet, runs: Vec<RuleRun>) -> Result<Discovery> {
    let mut runs = runs.into_iter();
    let mut claims = Vec::new();
    let mut stats = BTreeMap::new();
    let mut alignment = BTreeMap::new();
    let mut unavailable = Unavailable::default();
    for rule in &ruleset.rules {
        context.check()?;
        match rule.strategy {
            Strategy::Pairs { .. } => {
                let run = runs.next().expect("every pairs rule was queried");
                let (found, rule_stats) = pairs::claims(context.catalog, &run);
                claims.extend(found);
                stats.insert(rule.name.to_string(), rule_stats);
            }
            Strategy::Align => {
                let started = Instant::now();
                let settled = claims
                    .iter()
                    .filter(|claim| claim.extent != Extent::Contained)
                    .cloned()
                    .collect();
                let evidence = select::select(context, settled)?.evidence();
                let before = claims.len();
                let mut refined = align::refine(context, rule, evidence, &mut claims)?;
                unavailable.append(&mut refined.unavailable);
                alignment.insert(rule.name.to_string(), refined.alignment);
                stats.insert(
                    rule.name.to_string(),
                    RuleStats {
                        claims: claims.len().saturating_sub(before),
                        seconds: started.elapsed().as_secs_f64(),
                        ..RuleStats::default()
                    },
                );
            }
        }
    }
    let mut selection = select::select(context, claims)?;
    crate::addresses::prove(context, &mut selection)?;
    selection.unavailable.append(&mut unavailable);
    Ok((selection, stats, alignment))
}

pub async fn check_rules(
    pool: &PgPool,
    snapshot: &Snapshot,
    ruleset: &RuleSet,
    progress: impl Fn(Progress) + Send + Sync,
) -> Result<RuleCheck> {
    let mut conn = pool.acquire().await?;
    let (catalog, runs) = find(&mut conn, snapshot, ruleset, None, None, &progress).await?;
    Ok(RuleCheck {
        items: catalog.rows.len(),
        rules: runs
            .iter()
            .map(|run| (run.rule.name.to_string(), pairs::claims(&catalog, run).1))
            .collect(),
        examples: examples::check_examples(ruleset, &catalog, &runs),
    })
}

pub async fn calibrate(
    pool: &PgPool,
    snapshot: &Snapshot,
    ruleset: &RuleSet,
    name: &str,
) -> Result<Calibration> {
    let rule = ruleset
        .rules
        .iter()
        .find(|rule| rule.name.as_str() == name)
        .with_context(|| format!("no rule named {name}"))?;
    let model = rule
        .score
        .as_ref()
        .with_context(|| format!("rule {name} is not scored"))?;
    let mut conn = pool.acquire().await?;
    let mut tx = snapshot_transaction(&mut conn).await?;
    let catalog = Catalog::load(
        &mut tx,
        &namespaces(snapshot),
        &classes(snapshot),
        None,
        &|_| {},
    )
    .await?;
    engine::prepare(&mut tx, ruleset, &catalog).await?;
    let rows = engine::fetch(&mut tx, rule, &catalog, false)
        .await?
        .into_iter()
        .map(|(pair, features)| (pair, features.unwrap_or_default()))
        .collect();
    let scored = score::featurize(&mut tx, model, rows).await?;
    tx.commit().await?;
    Ok(calibrate::calibrate(
        &rule.name, model, scored, snapshot, &catalog, ruleset,
    ))
}

pub async fn evaluate(
    pool: &PgPool,
    snapshot: &Snapshot,
    ruleset: &RuleSet,
) -> Result<crate::Evaluation> {
    let mut conn = pool.acquire().await?;
    let mut tx = snapshot_transaction(&mut conn).await?;
    let evaluation = crate::evaluate::evaluate(&mut tx, snapshot, &ruleset.audit).await?;
    tx.commit().await?;
    Ok(evaluation)
}

async fn lock_publication(pool: &PgPool) -> Result<(PgConnection, i32)> {
    let mut conn = pool.acquire().await?.detach();
    let pid = sqlx::query_scalar("SELECT pg_backend_pid() WHERE pg_try_advisory_lock($1)")
        .bind(PUBLICATION_LOCK)
        .fetch_optional(&mut conn)
        .await?
        .context("Discovery or another publisher is active")?;
    Ok((conn, pid))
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

pub(crate) fn classes(snapshot: &Snapshot) -> Vec<String> {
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
    identifiers: Option<&crate::identifiers::Checkpoint>,
    sink: Option<Sink<'_>>,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<(Catalog, Vec<RuleRun>)> {
    let mut tx = snapshot_transaction(conn).await?;
    let sources = namespaces(snapshot);
    let classes = classes(snapshot);
    let work = if let Some(sink) = sink {
        crate::workset::Workset::prepare(&mut tx, snapshot, &sources, &classes, ruleset, sink)
            .await?
    } else {
        None
    };
    let catalog = Catalog::load(&mut tx, &sources, &classes, work, progress).await?;
    let cached = match identifiers {
        Some(checkpoint) => checkpoint.valid(&mut tx, &catalog).await?,
        None => false,
    };
    let runs = engine::run_rules(&mut tx, ruleset, &catalog, cached, progress).await?;
    tx.commit().await?;
    Ok((catalog, runs))
}

async fn snapshot_transaction(conn: &mut PgConnection) -> Result<Transaction<'_, Postgres>> {
    Ok(conn
        .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .await?)
}
