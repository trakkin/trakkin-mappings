use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::Result;
use clap::{Args, Subcommand};
use indicatif::{ProgressBar, ProgressStyle};
use sqlx::PgPool;
use trakkin_mappings_discovery::{Progress, Stage, run};

use super::{corpus::Selection, database_url, io::write_json};

#[derive(Args)]
pub struct Command {
    #[arg(
        long,
        global = true,
        help = "PostgreSQL URL; defaults to TRAKKIN_MAPPINGS_DATABASE_URL"
    )]
    database_url: Option<String>,
    #[command(subcommand)]
    action: Action,
}

#[derive(Subcommand)]
enum Action {
    #[command(about = "Report catalog entries that look alike without saving changes")]
    Candidates {
        #[command(flatten)]
        corpus: Selection,
    },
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
            Action::Candidates { corpus } => {
                let mut corpus = corpus.open()?;
                let snapshot = corpus.refresh()?;
                let report = runtime.block_on(async {
                    let pool = connect(&url).await?;
                    run(&pool, &snapshot, Reporter::start()).await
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
