use std::{
    fs, mem,
    num::NonZeroUsize,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use clap::{Args, Subcommand};
use indicatif::{ProgressBar, ProgressStyle};
use sqlx::PgPool;
use trakkin_mappings_corpus::{Snapshot, cache_directory};
use trakkin_mappings_discovery::{
    Audit, Options, Progress, Report, Sink, history, preview, run, verify,
};
use trakkin_mappings_index::Index;
use trakkin_mappings_language::Digest;
use trakkin_mappings_maintenance::Job;
use trakkin_mappings_source::storage::OBSERVATION_CONNECTIONS;
use trakkin_mappings_web::{DiscoveryPublisher, find_partly_mapped};

use super::{corpus::Selection, database_url, io::write_json};
use crate::worker;

#[derive(Args)]
pub struct Command {
    #[arg(
        long,
        global = true,
        help = "PostgreSQL URL; defaults to TRAKKIN_MAPPINGS_DATABASE_URL"
    )]
    database_url: Option<String>,
    #[arg(
        long,
        global = true,
        default_value_t = OBSERVATION_CONNECTIONS,
        help = "Number of PostgreSQL connections to use when reading source records"
    )]
    connections: NonZeroUsize,
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    #[command(about = "Find new matches against the indexed mappings and stage them for review")]
    Propose,
    #[command(about = "Commit discovered mappings locally and fast-forward the branch")]
    Commit {
        #[arg(
            long,
            help = "Approve only the patch with this digest from the review report"
        )]
        approve: Option<Digest>,
        #[command(flatten)]
        corpus: Selection,
    },
    #[command(about = "Check indexed mappings against the current catalogs without saving changes")]
    Verify,
    #[command(
        about = "Show what a run would change and how it does against judged mappings, without saving"
    )]
    Preview {
        #[arg(
            long,
            value_name = "FILE",
            help = "TOML file with mappings that people judged"
        )]
        audit: Option<PathBuf>,
        #[arg(
            long,
            default_value_t = 20,
            value_name = "COUNT",
            help = "Number of random mappings to show for review"
        )]
        sample: usize,
    },
    #[command(about = "Show proposal versions and the runs that introduced and retired them")]
    ProposalHistory {
        id: Digest,
        #[arg(long, default_value_t = 20)]
        limit: u32,
    },
    #[command(about = "List recent discovery runs, newest first")]
    Runs {
        #[arg(long, default_value_t = 20, help = "Number of runs to list")]
        limit: u32,
    },
}

struct Reporter {
    bar: ProgressBar,
    logged: Mutex<Option<(mem::Discriminant<Progress>, Instant)>>,
    progress: Option<worker::Progress>,
}

impl Command {
    pub fn run(self) -> Result<()> {
        let url = database_url(self.database_url)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        match self.action {
            Action::Verify => {
                let snapshot = runtime.block_on(async { indexed(&connect(&url).await?).await })?;
                write_json(&verify(&url, &snapshot, self.connections)?)
            }
            Action::Preview { audit, sample } => {
                let audit = audit.map(fs::read_to_string).transpose()?;
                let audit = Audit::parse(&audit.unwrap_or_default())?;
                let preview = runtime.block_on(async {
                    let pool = connect(&url).await?;
                    let snapshot = indexed(&pool).await?;
                    let progress = Reporter::start();
                    preview(
                        &pool,
                        &url,
                        snapshot,
                        &audit,
                        sample,
                        self.connections,
                        progress,
                    )
                    .await
                })?;
                write_json(&preview)
            }
            Action::ProposalHistory { id, limit } => write_json(&runtime.block_on(async {
                let pool = PgPool::connect(&url).await?;
                trakkin_mappings_discovery::proposals::Store::new(pool)
                    .history(&id, limit)
                    .await
            })?),
            Action::Runs { limit } => write_json(
                &runtime.block_on(async { history(&PgPool::connect(&url).await?, limit).await })?,
            ),
            Action::Propose => {
                let report = super::maintenance::foreground(
                    &url,
                    Job::Discovery,
                    None,
                    move |url, progress| {
                        runtime.block_on(propose(&url, self.connections, progress, None))
                    },
                )?;
                write_json(&report)
            }
            Action::Commit { corpus, approve } => {
                let options = Options {
                    approval: approve,
                    connections: self.connections,
                    job: None,
                };
                let mut corpus = corpus.checkout()?;
                let snapshot = corpus.refresh()?;
                let report = runtime.block_on(async {
                    let pool = connect(&url).await?;
                    let sink = Sink::Commit(&corpus);
                    run(&pool, &url, snapshot, sink, &options, Reporter::start()).await
                })?;
                write_json(&report)
            }
        }
    }
}

pub(super) async fn propose(
    url: &str,
    connections: NonZeroUsize,
    progress: worker::Progress,
    publisher: Option<&DiscoveryPublisher>,
) -> Result<Report> {
    let options = Options {
        approval: None,
        connections,
        job: progress.discovery_job(),
    };
    let pool = connect(url).await?;
    let reporter = Reporter::track(Some(progress.clone()));
    let report = match publisher {
        Some(publisher) => publisher.publish(&options, reporter).await?,
        None => {
            let snapshot = indexed(&pool).await?;
            run(&pool, url, snapshot, Sink::Propose, &options, reporter).await?
        }
    };
    progress.set("Finding partly mapped entries");
    find_partly_mapped(&pool, url, connections).await?;
    Ok(report)
}

async fn connect(url: &str) -> Result<PgPool> {
    super::require_sources()?;
    Ok(PgPool::connect(url).await?)
}

async fn indexed(pool: &PgPool) -> Result<Arc<Snapshot>> {
    let status = Index::new(pool.clone())
        .status()
        .await?
        .context("Index the corpus first: trakkin-mappings corpus index --corpus <URL|PATH>")?;
    let revision = status
        .visible
        .context("The corpus has no indexed revision yet; run trakkin-mappings corpus index")?;
    let location = status.location;
    tokio::task::spawn_blocking(move || {
        let mut corpus = location
            .open(Some(&status.instance), cache_directory)
            .with_context(|| format!("Open the indexed corpus at {location}"))?;
        Ok(corpus.resume(&revision)?)
    })
    .await?
}

impl Reporter {
    const LOG_INTERVAL: Duration = Duration::from_secs(30);

    fn start() -> impl Fn(Progress) + Send + Sync + 'static {
        Self::track(None)
    }

    fn track(progress: Option<worker::Progress>) -> impl Fn(Progress) + Send + Sync + 'static {
        let bar = ProgressBar::new_spinner();
        bar.set_style(
            ProgressStyle::with_template("{spinner} [{elapsed_precise}] {wide_msg}")
                .expect("valid progress template")
                .tick_strings(&["-", "\\", "|", "/", " "]),
        );
        bar.enable_steady_tick(Duration::from_millis(100));
        let reporter = Arc::new(Self {
            bar,
            logged: Mutex::new(None),
            progress,
        });
        move |progress| reporter.report(progress)
    }

    fn report(&self, progress: Progress) {
        if let Some(tracker) = &self.progress {
            tracker.set(progress.to_string());
        }
        let message = progress.to_string();
        if !self.bar.is_hidden() {
            self.bar.set_message(message);
            return;
        }
        let mut logged = self
            .logged
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let stage = mem::discriminant(&progress);
        if logged.is_none_or(|(before, at)| stage != before || at.elapsed() >= Self::LOG_INTERVAL) {
            eprintln!("{message}");
            *logged = Some((stage, Instant::now()));
        }
    }
}

impl Drop for Reporter {
    fn drop(&mut self) {
        self.bar.finish_and_clear();
    }
}
