use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Args, Subcommand};
use serde_json::json;
use trakkin_mappings_corpus::{Corpus, GitRepository, Snapshot};
use trakkin_mappings_index::Index;
use trakkin_mappings_language::Digest;

use super::{database_url, io::write_json};

#[derive(Args)]
pub struct Command {
    #[command(subcommand)]
    action: Action,
}

#[derive(Args)]
struct Selection {
    #[arg(long, default_value = ".", help = "Local repository path")]
    corpus: PathBuf,
    #[arg(long, default_value = "main", help = "Corpus branch")]
    branch: String,
    #[arg(
        long,
        help = "Expected corpus instance ID. Defaults to the ID in the manifest"
    )]
    instance: Option<String>,
}

#[derive(Args)]
struct Database {
    #[arg(
        long,
        help = "PostgreSQL URL; defaults to TRAKKIN_MAPPINGS_DATABASE_URL"
    )]
    database_url: Option<String>,
}

#[derive(Subcommand)]
enum Action {
    #[command(about = "Validate the mappings at the branch tip")]
    Check {
        #[command(flatten)]
        corpus: Selection,
    },
    #[command(about = "Show a mapping at the branch tip")]
    Show {
        #[command(flatten)]
        corpus: Selection,
        id: Digest,
    },
    #[command(about = "Index the mappings at the branch tip in PostgreSQL")]
    Index {
        #[command(flatten)]
        corpus: Selection,
        #[command(flatten)]
        database: Database,
    },
}

impl Selection {
    fn open(self) -> Result<Corpus> {
        let git = GitRepository::open(&self.corpus)?;
        let branch = format!("refs/heads/{}", self.branch);
        match &self.instance {
            Some(instance) => Corpus::local(git, &branch, instance),
            None => Corpus::local_inferred(git, &branch),
        }
        .with_context(|| format!("Open the corpus at {}", self.corpus.display()))
    }
}

impl Command {
    pub fn run(self) -> Result<()> {
        match self.action {
            Action::Check { corpus } => {
                let checked = corpus.open()?.refresh()?;
                write_json(&json!({
                    "revision": checked.commit().as_str(),
                    "assertion_count": checked.len(),
                }))
            }
            Action::Show { corpus, id } => {
                let current = corpus.open()?.refresh()?;
                let assertion = current.get(&id).with_context(|| {
                    format!("assertion {id} was not found at the selected revision")
                })?;
                write_json(&json!({
                    "revision": current.commit().as_str(),
                    "path": &assertion.path,
                    "source": &assertion.text,
                    "assertion": trakkin_mappings_language::evaluation_json(&assertion.record, &assertion.evaluated())?,
                }))
            }
            Action::Index { corpus, database } => {
                let url = database_url(database.database_url)?;
                let snapshot = corpus.open()?.refresh()?;
                index(&snapshot, &url)?;
                write_json(&json!({
                    "revision": snapshot.commit().as_str(),
                    "assertion_count": snapshot.len(),
                }))
            }
        }
    }
}

fn index(snapshot: &Snapshot, url: &str) -> Result<()> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(async {
            let pool = sqlx::PgPool::connect(url).await?;
            Index::install(&pool).await?;
            Index::new(pool).publish(snapshot).await?;
            Ok(())
        })
}
