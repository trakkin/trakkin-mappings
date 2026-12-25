use std::{fmt, num::NonZeroUsize, sync::Arc};

use anyhow::{Result, bail, ensure};
use futures_util::future::BoxFuture;
use sqlx::{Connection, PgConnection, PgPool};
use tokio_util::sync::CancellationToken;
use trakkin_mappings_corpus::{Commit, Corpus, PatchLimits, Snapshot};
use trakkin_mappings_language::Digest;
use trakkin_mappings_source::registry::blocking;

use crate::{
    catalog::{self, Catalog},
    discover::{Discovery, discover},
    history, install,
    patch::Update,
    proposals::{self, Tier},
    report::Report,
};

const PUBLICATION_LOCK: i64 = 59_138_492;
const BULK_LIMITS: PatchLimits = PatchLimits {
    edits: 4_000_000,
    bytes: 1024 * 1024 * 1024,
};

type Push<'a> = dyn Fn(Commit, Commit) -> BoxFuture<'a, Result<()>> + Sync + 'a;

/// Reports progress. Fails when the run was cancelled.
pub(crate) type Step<'a> = dyn Fn(Progress) -> Result<()> + Sync + 'a;

pub(crate) type Notify = Arc<dyn Fn(Progress) + Send + Sync>;

#[derive(Clone, Copy)]
pub enum Sink<'a> {
    Commit(&'a Corpus),
    Publish(&'a Corpus, &'a Push<'a>),
    Propose,
}

#[derive(Clone)]
pub struct Options {
    /// The patch that a person reviewed because the run looked unusual.
    pub approval: Option<Digest>,
    pub connections: NonZeroUsize,
    pub job: Option<JobControl>,
}

#[derive(Clone)]
pub struct JobControl {
    pub cancel: CancellationToken,
    pub begin_finalization: Arc<dyn Fn(PgPool) -> BoxFuture<'static, Result<()>> + Send + Sync>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Progress {
    /// How many entries were read so far.
    Reading(usize),
    /// For how many entries the units were read, and how many need it.
    Listing(usize, usize),
    Comparing(usize),
    Writing(usize),
    Saving,
    Publishing,
    Finishing,
}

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

impl fmt::Display for Progress {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Reading(count) => write!(formatter, "Reading entries: {count}"),
            Self::Listing(done, total) => write!(
                formatter,
                "Reading what the entries consist of: {done}/{total} ({}%)",
                done * 100 / total.max(&1)
            ),
            Self::Comparing(count) => write!(formatter, "Comparing {count} pairs of entries"),
            Self::Writing(count) => write!(formatter, "Writing the mappings of {count} pairs"),
            Self::Saving => write!(formatter, "Saving suggestions"),
            Self::Publishing => write!(formatter, "Publishing mappings"),
            Self::Finishing => write!(formatter, "Finishing"),
        }
    }
}

/// Works out all mappings anew and publishes the difference to the last run.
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
    ensure!(
        options.approval.is_none() || matches!(sink, Sink::Commit(_)),
        "Approve a reviewed patch only in a local commit"
    );
    let notify: Notify = Arc::new(progress);
    let job = options.job.as_ref();
    let cancel = job.map(|job| job.cancel.clone()).unwrap_or_default();
    trakkin_mappings_source::storage::install(pool).await?;
    install(pool).await?;
    let mut conn = lock_publication(pool).await?;
    if let Some(corpus) = corpus {
        let tree = corpus.verify_head(snapshot.commit())?;
        let pending = history::recover(&mut conn, snapshot.commit().as_str(), &tree).await?;
        if let Some((report, rows)) = pending {
            options.begin_finalization(pool).await?;
            notify(Progress::Finishing);
            history::finish(&mut conn, &report, &rows).await?;
            return Ok(report);
        }
    }
    let previous = history::previous(&mut conn).await?;
    let run = history::begin(&mut conn, sink).await?;
    let connections = options.connections;
    let found = find(
        pool,
        &mut conn,
        url,
        &snapshot,
        connections,
        cancel,
        notify.clone(),
    );
    let (catalog, discovery) = found.await?;
    options.begin_finalization(pool).await?;
    notify(Progress::Saving);
    let update = Update::new(&snapshot, &catalog, &discovery);
    let mut proposals = discovery
        .suggestions
        .iter()
        .map(|found| (found, Tier::Propose))
        .collect::<Vec<_>>();
    if corpus.is_none() {
        proposals.extend(update.added.iter().map(|found| (*found, Tier::Commit)));
    }
    let added = corpus.map_or(&[][..], |_| &update.added);
    let rows = proposals::stage(&mut conn, &snapshot, &catalog, added, &proposals).await?;
    ensure_current(&mut conn, &catalog).await?;
    let mut report = Report::new(run, &snapshot, &discovery, &update, &previous);
    if let Some(corpus) = corpus {
        report.awaiting_review = !update.patch.edits.is_empty()
            && !report.alerts.is_empty()
            && options.approval.as_ref() != Some(&report.patch_digest);
        if report.awaiting_review {
            history::finish(&mut conn, &report, &[]).await?;
            return Ok(report);
        }
        let message = report.commit_message();
        let candidate = corpus.prepare_local(&snapshot, &update.patch, BULK_LIMITS, &message)?;
        report.commit = candidate.commit().map(ToString::to_string);
        report.base_tree = Some(corpus.verify_head(snapshot.commit())?);
        let tree = corpus.tree_id(candidate.commit().unwrap_or(snapshot.commit()))?;
        report.candidate_tree = Some(tree.clone());
        history::save_candidate(&mut conn, &report, &rows).await?;
        notify(Progress::Publishing);
        let published = candidate.publish()?;
        ensure!(
            corpus.verify_head(published.as_ref().unwrap_or(snapshot.commit()))? == tree,
            "Published tree differs from discovery candidate"
        );
        if let (Sink::Publish(_, push), Some(commit)) = (sink, published) {
            push(snapshot.commit().clone(), commit).await?;
        }
    }
    notify(Progress::Finishing);
    history::finish(&mut conn, &report, &rows).await?;
    Ok(report)
}

async fn lock_publication(pool: &PgPool) -> Result<PgConnection> {
    let mut conn = pool.acquire().await?.detach();
    let locked: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock($1)")
        .bind(PUBLICATION_LOCK)
        .fetch_one(&mut conn)
        .await?;
    ensure!(locked, "Discovery or another publisher is active");
    Ok(conn)
}

/// Reads the sources and works out all mappings, unless a source changes in the meantime.
pub(crate) async fn find(
    pool: &PgPool,
    conn: &mut PgConnection,
    url: &str,
    snapshot: &Arc<Snapshot>,
    connections: NonZeroUsize,
    cancel: CancellationToken,
    progress: Notify,
) -> Result<(Catalog, Discovery)> {
    let cancelled = cancel.clone();
    let step = move |step| {
        ensure!(!cancelled.is_cancelled(), "Job cancelled");
        progress(step);
        Ok(())
    };
    let classes = &snapshot.manifest().classes;
    let classes = classes.iter().map(ToString::to_string).collect::<Vec<_>>();
    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *conn)
        .await?;
    let loading = async {
        let mut tx = conn
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await?;
        let catalog = Catalog::load(&mut tx, &classes, &step).await?;
        tx.commit().await?;
        Ok::<_, anyhow::Error>(catalog)
    };
    let Some(catalog) = cancel.run_until_cancelled(loading).await else {
        sqlx::query("SELECT pg_cancel_backend($1)")
            .bind(pid)
            .execute(pool)
            .await?;
        bail!("Job cancelled");
    };
    let catalog = catalog?;
    let (url, snapshot) = (url.to_owned(), snapshot.clone());
    let found = blocking(move || {
        let discovery = discover(&url, connections, &catalog, &snapshot, &step)?;
        Ok::<_, anyhow::Error>((catalog, discovery))
    })
    .await??;
    ensure_current(conn, &found.0).await?;
    Ok(found)
}

async fn ensure_current(conn: &mut PgConnection, catalog: &Catalog) -> Result<()> {
    ensure!(
        catalog::revisions(conn).await? == catalog.revisions,
        "A source changed during discovery. Run it again."
    );
    Ok(())
}
