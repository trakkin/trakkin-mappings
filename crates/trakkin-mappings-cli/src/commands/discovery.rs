use std::{
    num::NonZeroUsize,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use clap::{Args, Subcommand};
use indicatif::{ProgressBar, ProgressStyle};
use sqlx::PgPool;
use trakkin_mappings_corpus::{Snapshot, cache_directory};
use trakkin_mappings_discovery::{Progress, Stage, run, verify};
use trakkin_mappings_index::Index;
use trakkin_mappings_source::storage::OBSERVATION_CONNECTIONS;

use super::{corpus::Selection, database_url, io::write_json};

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
    #[command(about = "Commit discovered mappings locally and fast-forward the branch")]
    Commit {
        #[command(flatten)]
        corpus: Selection,
    },
    #[command(about = "Check indexed mappings against the current catalogs without saving changes")]
    Verify,
}

struct Reporter {
    bar: ProgressBar,
    logged: Mutex<Option<(Stage, Instant)>>,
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
            Action::Commit { corpus } => {
                let mut corpus = corpus.checkout()?;
                let snapshot = corpus.refresh()?;
                let report = runtime.block_on(async {
                    let pool = connect(&url).await?;
                    run(
                        &pool,
                        &url,
                        &corpus,
                        snapshot,
                        self.connections,
                        Reporter::start(),
                    )
                    .await
                })?;
                write_json(&report)
            }
        }
    }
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
        });
        move |progress| reporter.report(progress)
    }

    fn report(&self, progress: Progress) {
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
