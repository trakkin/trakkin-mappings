use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use serde_json::{Value, json};
use trakkin_mappings_corpus::{Commit, Corpus, Location, cache_directory};
use trakkin_mappings_index::{Error, Index};
use trakkin_mappings_language::Digest;

use super::{database_url, io::write_json};

#[derive(Args)]
pub struct Command {
    #[command(subcommand)]
    action: Action,
}

#[derive(Args)]
struct Selection {
    #[arg(
        long,
        default_value = ".",
        help = "HTTPS Git URL or local repository path"
    )]
    corpus: String,
    #[arg(long, default_value = "main", help = "Corpus branch")]
    branch: String,
    #[arg(
        long,
        help = "Expected corpus instance ID. Defaults to the ID in the manifest"
    )]
    instance: Option<String>,
}

#[derive(Args)]
struct Follow {
    #[arg(
        long,
        env = "TRAKKIN_MAPPINGS_CORPUS",
        help = "Git URL (HTTPS) or local path. Defaults to the repository linked to this database"
    )]
    corpus: Option<String>,
    #[arg(
        long,
        env = "TRAKKIN_MAPPINGS_BRANCH",
        requires = "corpus",
        help = "Corpus branch [default: main]"
    )]
    branch: Option<String>,
    #[arg(
        long,
        help = "Expected instance ID. Defaults to the database's ID if set, otherwise the manifest's"
    )]
    instance: Option<String>,
    #[arg(
        long,
        requires = "corpus",
        help = "Follow the same corpus at a new repository location"
    )]
    rebind: bool,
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
    #[command(about = "Update the PostgreSQL index from the linked Git repository")]
    Index {
        #[command(flatten)]
        follow: Follow,
        #[command(flatten)]
        database: Database,
    },
    #[command(about = "Rebuild the index while keeping the current revision available")]
    Rebuild {
        #[command(flatten)]
        follow: Follow,
        #[command(flatten)]
        database: Database,
    },
}

impl Selection {
    fn open(self) -> Result<Corpus> {
        let location = locate(&self.corpus, &self.branch)?;
        open(&location, self.instance.as_deref())
    }
}

impl Follow {
    fn open(self, index: &Index, runtime: &tokio::runtime::Runtime) -> Result<Corpus> {
        let status = runtime.block_on(index.status())?;
        let location = match (&self.corpus, &status) {
            (Some(corpus), _) => locate(corpus, self.branch.as_deref().unwrap_or("main"))?,
            (None, Some(status)) => status.location.clone(),
            (None, None) => bail!(
                "This database does not follow a corpus yet; pass --corpus with an HTTPS Git URL or local repository path"
            ),
        };
        let instance = self.instance.or(status.map(|status| status.instance));
        let corpus = open(&location, instance.as_deref())?;
        match runtime.block_on(index.bind(corpus.instance(), &location, self.rebind)) {
            Err(error @ Error::Relocated { .. }) => {
                bail!("{error}; pass --rebind if the corpus moved")
            }
            result => result?,
        }
        Ok(corpus)
    }
}

fn locate(repository: &str, branch: &str) -> Result<Location> {
    Location::new(repository, branch).with_context(|| format!("Locate the corpus at {repository}"))
}

fn open(location: &Location, instance: Option<&str>) -> Result<Corpus> {
    location
        .open(instance, cache_directory)
        .with_context(|| format!("Open the corpus at {location}"))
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
            Action::Index { follow, database } => {
                let url = database_url(database.database_url)?;
                write_json(&index(follow, &url, false)?)
            }
            Action::Rebuild { follow, database } => {
                let url = database_url(database.database_url)?;
                write_json(&index(follow, &url, true)?)
            }
        }
    }
}

fn index(follow: Follow, url: &str, rebuild: bool) -> Result<Value> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let (index, _coordinator) = runtime.block_on(async {
        let pool = sqlx::PgPool::connect(url).await?;
        Index::install(&pool).await?;
        let index = Index::new(pool);
        let coordinator = index.coordinate().await?;
        Ok::<_, anyhow::Error>((index, coordinator))
    })?;
    let mut corpus = follow.open(&index, &runtime)?;

    let status = runtime.block_on(index.refresh(&mut corpus, rebuild))?;
    Ok(json!({
        "corpus": status.location.to_string(),
        "revision": status.visible.as_ref().map(Commit::as_str),
        "observed": status.observed.as_ref().map(Commit::as_str),
        "assertion_count": status.assertion_count,
    }))
}
