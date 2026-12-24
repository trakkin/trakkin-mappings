use std::{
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
    Options, Progress, Report, Resolution, RuleSet, Sink, Stage, calibrate, check_rules, evaluate,
    history, run, verify,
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
    #[arg(
        long,
        global = true,
        env = "TRAKKIN_MAPPINGS_RULES",
        help = "Directory containing rules.toml and the SQL queries it runs. Only use rules you trust"
    )]
    rules: Option<PathBuf>,
    #[arg(
        long,
        global = true,
        help = "Evaluation date (YYYY-MM-DD); defaults to today's UTC date"
    )]
    as_of: Option<chrono::NaiveDate>,
    #[arg(
        long,
        global = true,
        help = "Rebuild discovery from all projected records instead of reusing unaffected groups"
    )]
    full: bool,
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
        #[arg(
            long,
            value_name = "VERSION",
            help = "Take curator ownership of a challenged mapping using its challenge.version"
        )]
        adopt: Vec<Digest>,
        #[arg(
            long,
            value_name = "VERSION",
            help = "Remove a challenged mapping using its challenge.version"
        )]
        retire: Vec<Digest>,
        #[command(flatten)]
        corpus: Selection,
    },
    #[command(about = "Check indexed mappings against the current catalogs without saving changes")]
    Verify,
    #[command(about = "Time each discovery rule and show a sample of its matches")]
    Rules,
    #[command(
        about = "Fit rule weights to reviewed mappings and compare precision at different thresholds"
    )]
    Calibrate {
        #[arg(help = "Name of a rule with a [rules.score] table")]
        rule: String,
    },
    #[command(
        about = "Measure accuracy against the audit set and show how much coverage each rule adds"
    )]
    Evaluate {
        #[arg(
            long,
            help = "Read mappings from a local repository instead of the database"
        )]
        corpus: Option<PathBuf>,
        #[arg(long, requires = "corpus", help = "Corpus branch [default: main]")]
        branch: Option<String>,
        #[arg(
            long,
            requires = "corpus",
            help = "Commit to evaluate in --corpus. Defaults to the tip of the selected branch"
        )]
        revision: Option<String>,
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
    logged: Mutex<Option<(Stage, Instant)>>,
    progress: Option<worker::Progress>,
}

impl Command {
    pub fn run(self) -> Result<()> {
        let url = database_url(self.database_url)?;
        let rules = || -> Result<_> {
            let path = self.rules.as_deref().context(
                "Select trusted discovery software using --rules or TRAKKIN_MAPPINGS_RULES",
            )?;
            let mut set = RuleSet::load(path)?;
            set.rebuild = self.full;
            if let Some(date) = self.as_of {
                set.as_of = date;
            }
            Ok(Arc::new(set))
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        match self.action {
            Action::Verify => {
                let snapshot = runtime.block_on(async { indexed(&connect(&url).await?).await })?;
                write_json(&verify(&url, &snapshot, self.connections)?)
            }
            Action::Rules => {
                let rules = rules()?;
                let check = runtime.block_on(async {
                    let pool = connect(&url).await?;
                    let snapshot = indexed(&pool).await?;
                    check_rules(&pool, &snapshot, &rules, Reporter::start()).await
                })?;
                write_json(&check)?;
                let failures = check.failures();
                anyhow::ensure!(failures == 0, "{failures} rule examples failed");
                Ok(())
            }
            Action::Calibrate { rule } => write_json(&runtime.block_on(async {
                let rules = rules()?;
                let pool = connect(&url).await?;
                let snapshot = indexed(&pool).await?;
                calibrate(&pool, &snapshot, &rules, &rule).await
            })?),
            Action::Evaluate {
                corpus,
                branch,
                revision,
            } => {
                let rules = rules()?;
                let snapshot = match corpus {
                    Some(path) => Arc::new(local(
                        &path,
                        branch.as_deref().unwrap_or("main"),
                        revision.as_deref(),
                    )?),
                    None => runtime.block_on(async { indexed(&connect(&url).await?).await })?,
                };
                write_json(
                    &runtime.block_on(async {
                        evaluate(&connect(&url).await?, &snapshot, &rules).await
                    })?,
                )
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
                let rules = rules()?;
                let report = super::maintenance::foreground(
                    &url,
                    Job::Discovery,
                    None,
                    move |url, progress| {
                        runtime.block_on(propose(&url, rules, self.connections, progress, None))
                    },
                )?;
                write_json(&report)
            }
            Action::Commit {
                corpus,
                approve,
                adopt,
                retire,
            } => {
                let mut resolutions = std::collections::BTreeMap::new();
                for (versions, decision) in
                    [(adopt, Resolution::Adopt), (retire, Resolution::Retire)]
                {
                    for version in versions {
                        anyhow::ensure!(
                            resolutions.insert(version, decision).is_none(),
                            "Each challenge must have exactly one resolution"
                        );
                    }
                }
                let options = Options {
                    job: None,
                    approval: approve,
                    resolutions,
                    rules: rules()?,
                    connections: self.connections,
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
    rules: Arc<RuleSet>,
    connections: NonZeroUsize,
    progress: worker::Progress,
    publisher: Option<&DiscoveryPublisher>,
) -> Result<Report> {
    let options = Options {
        job: progress.discovery_job(),
        approval: None,
        resolutions: Default::default(),
        rules,
        connections,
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

fn local(path: &std::path::Path, branch: &str, revision: Option<&str>) -> Result<Snapshot> {
    let git = trakkin_mappings_corpus::GitRepository::open(path)?;
    let mut corpus = trakkin_mappings_corpus::Corpus::local_inferred(
        git.clone(),
        &format!("refs/heads/{branch}"),
    )?;
    let head = corpus.observe_revision()?;
    let commit = match revision {
        Some(revision) => {
            let commit = revision.parse()?;
            anyhow::ensure!(
                git.is_ancestor(&commit, &head)?,
                "Revision is not on branch {branch}"
            );
            commit
        }
        None => head,
    };
    Ok(corpus.candidate(&commit)?)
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
            tracker.discovery(&progress);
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
        if progress.rule.is_some()
            || logged.is_none_or(|(stage, at)| {
                stage != progress.stage || at.elapsed() >= Self::LOG_INTERVAL
            })
        {
            eprintln!("{message}");
            *logged = Some((progress.stage, Instant::now()));
        }
    }
}

impl Drop for Reporter {
    fn drop(&mut self) {
        self.bar.finish_and_clear();
    }
}
