use std::path::PathBuf;

use anyhow::{Context, Result, bail, ensure};
use clap::{Args, Subcommand};
use serde::Deserialize;
use serde_json::{Value, json};
use trakkin_mappings_changelog::{Changelog, History};
use trakkin_mappings_corpus::{Commit, Corpus, Edit, Location, Patch, Snapshot, cache_directory};
use trakkin_mappings_index::{Error, Index, Projection};
use trakkin_mappings_language::Digest;
use trakkin_mappings_maintenance::Job;
use trakkin_mappings_source::storage;

use super::{
    database_url,
    io::{read, write_json},
};
use crate::worker::Progress;

#[derive(Args)]
pub struct Command {
    #[command(subcommand)]
    action: Action,
}

#[derive(Args)]
pub(crate) struct Selection {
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

#[derive(Args, Clone)]
pub(super) struct Follow {
    #[arg(
        long,
        env = "TRAKKIN_MAPPINGS_CORPUS",
        help = "Git URL (HTTPS) or local path. Defaults to the repository linked to this database"
    )]
    pub(super) corpus: Option<String>,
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
    #[command(about = "Validate the selected Git revision or a candidate merge commit")]
    Check {
        #[command(flatten)]
        corpus: Selection,
        #[arg(
            long,
            help = "Full ID of a merge commit that includes the accepted revision"
        )]
        candidate: Option<Commit>,
    },
    #[command(about = "Show a mapping at the branch tip or an earlier revision")]
    Show {
        #[command(flatten)]
        corpus: Selection,
        id: Digest,
        #[arg(long, requires = "path", help = "Read the mapping at this commit")]
        at: Option<Commit>,
        #[arg(
            long,
            requires = "at",
            help = "Shard path at the commit selected with --at"
        )]
        path: Option<String>,
    },
    #[command(about = "Show which mappings changed between the base commit and the branch tip")]
    Diff {
        #[command(flatten)]
        corpus: Selection,
        #[arg(long)]
        base: Commit,
    },
    #[command(
        about = "Preview a patch against the branch tip without changing the repository",
        long_about = concat!(
            "Check a patch against the branch tip without changing files or moving Git refs. ",
            "The preview shows the files the patch would produce and how each mapping would change.\n\n",
            "Pass a JSON object with an `edits` array. Each edit has an `action` field:\n",
            "  add      Set `text` to the new mapping.\n",
            "  remove   Supply the mapping `id` and `expected` token.\n",
            "  replace  Supply `id`, `expected` and the replacement `text`.\n\n",
            "For `expected`, copy `assertion.record_token` from `corpus show`.",
        ),
    )]
    Plan {
        #[command(flatten)]
        corpus: Selection,
        #[arg(default_value = "-", help = "JSON patch file, or - to read from stdin")]
        input: PathBuf,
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
        #[arg(
            long,
            help = "Discard the unfinished rebuild and start over. The current index stays available"
        )]
        discard_staged: bool,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    edits: Vec<DraftEdit>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum DraftEdit {
    Add {
        text: String,
    },
    Remove {
        id: Digest,
        expected: Digest,
    },
    Replace {
        id: Digest,
        expected: Digest,
        text: String,
    },
}

impl Selection {
    pub(crate) fn open(self) -> Result<Corpus> {
        let location = locate(&self.corpus, &self.branch)?;
        open(&location, self.instance.as_deref())
    }

    pub(crate) fn checkout(self) -> Result<Corpus> {
        let location = locate(&self.corpus, &self.branch)?;
        ensure!(
            !location.is_remote(),
            "Writing requires a local checkout; clone {} and pass its path",
            location.repository()
        );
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
            Action::Check { corpus, candidate } => {
                let mut corpus = corpus.open()?;
                let base = corpus.refresh()?;
                let candidate = candidate
                    .as_ref()
                    .map(|commit| corpus.candidate(commit))
                    .transpose()?;
                let checked = candidate.as_ref().unwrap_or(&base);
                write_json(&json!({
                    "revision": checked.commit().as_str(),
                    "accepted_base": base.commit().as_str(),
                    "assertion_count": checked.len(),
                }))
            }
            Action::Show {
                corpus,
                id,
                at,
                path,
            } => {
                let mut corpus = corpus.open()?;
                let current = corpus.refresh()?;
                let historical = match (&at, &path) {
                    (Some(revision), Some(path)) => corpus.historical(revision, path, &id)?,
                    _ => None,
                };
                let assertion = if at.is_some() {
                    historical
                } else {
                    current.get(&id)
                }
                .with_context(|| {
                    format!("assertion {id} was not found at the selected revision")
                })?;
                write_json(&json!({
                    "revision": at.as_ref().unwrap_or_else(|| current.commit()).as_str(),
                    "path": &assertion.path,
                    "source": &assertion.text,
                    "assertion": trakkin_mappings_language::evaluation_json(&assertion.record, &assertion.evaluated())?,
                }))
            }
            Action::Diff { corpus, base } => {
                let mut corpus = corpus.open()?;
                let before = corpus.resume(&base)?;
                let after = corpus.visible().expect("resume succeeded");
                let changes: Vec<_> = after
                    .changed_since(&before)
                    .map(|id| {
                        json!({
                            "id": id,
                            "before": snapshot_version(&before, id),
                            "after": snapshot_version(&after, id),
                        })
                    })
                    .collect();
                write_json(
                    &json!({"base": base.as_str(), "revision": after.commit().as_str(), "records": changes}),
                )
            }
            Action::Plan { corpus, input } => {
                let mut corpus = corpus.open()?;
                let base = corpus.refresh()?;
                let draft: Draft = serde_json::from_slice(&read(&input, 64 * 1024 * 1024)?)
                    .with_context(|| format!("read draft {}", input.display()))?;
                let plan = Patch {
                    edits: draft.edits.into_iter().map(DraftEdit::into_edit).collect(),
                }
                .plan(&base)?;
                let files = plan
                    .files
                    .into_iter()
                    .map(|file| {
                        let content = file.content.map(String::from_utf8).transpose()?;
                        Ok(json!({"path": file.path, "content": content}))
                    })
                    .collect::<Result<Vec<_>>>()?;
                let changes: Vec<_> = plan.records.into_iter().map(|change| json!({
                    "id": change.id,
                    "before": change.before.map(|row| version(&row.path, &row.token, &row.meaning)),
                    "after": change.after.map(|row| version(&row.path, &row.token, &row.meaning)),
                })).collect();
                write_json(
                    &json!({"base": base.commit().as_str(), "files": files, "records": changes}),
                )
            }
            Action::Index { follow, database } => {
                let url = database_url(database.database_url)?;
                let report = super::maintenance::foreground(
                    &url,
                    Job::Corpus,
                    None,
                    move |url, progress| index(follow, &url, Projection::Delta, &progress),
                )?;
                write_json(&report)
            }
            Action::Rebuild {
                follow,
                database,
                discard_staged,
            } => {
                let url = database_url(database.database_url)?;
                write_json(&index(
                    follow,
                    &url,
                    Projection::Rebuild { discard_staged },
                    &Progress::default(),
                )?)
            }
        }
    }
}

fn version(path: &str, token: &Digest, meaning: &Digest) -> Value {
    json!({"path": path, "record_token": token, "fingerprint": meaning})
}

fn snapshot_version(snapshot: &Snapshot, id: &Digest) -> Option<Value> {
    snapshot.get(id).map(|row| {
        version(
            &row.path,
            row.record.revision(),
            &row.evaluated().fingerprint(),
        )
    })
}

impl DraftEdit {
    fn into_edit(self) -> Edit {
        match self {
            Self::Add { text } => Edit::Add { text },
            Self::Remove { id, expected } => Edit::Remove { id, expected },
            Self::Replace { id, expected, text } => Edit::Replace { id, expected, text },
        }
    }
}

pub(super) fn index(
    follow: Follow,
    url: &str,
    projection: Projection,
    progress: &Progress,
) -> Result<Value> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let (index, changelog, _coordinator) = runtime.block_on(async {
        let pool = sqlx::PgPool::connect(url).await?;
        Index::install(&pool).await?;
        Changelog::install(&pool).await?;
        storage::install(&pool).await?;
        let index = Index::new(pool.clone());
        let coordinator = match index.try_coordinate().await? {
            Some(coordinator) => coordinator,
            None => {
                let message = "Waiting for another job or publication to finish";
                eprintln!("{message}");
                progress.set(message);
                index.coordinate().await?
            }
        };
        Ok::<_, anyhow::Error>((index, Changelog::new(pool), coordinator))
    })?;
    progress.set("Updating corpus");
    let mut corpus = follow.open(&index, &runtime)?;

    let (status, retired) = runtime.block_on(index.refresh(&mut corpus, projection))?;
    if let Some(revision) = &status.visible {
        progress.set("Updating changelog");
        let history = History::open(&corpus.location())?;
        if let Err(error) = runtime.block_on(changelog.record_mappings(&history, revision)) {
            eprintln!("Could not update the changelog: {error:#}");
        }
        progress.set("Counting coverage");
        runtime.block_on(index.count_coverage())?;
    }
    Ok(json!({
        "corpus": status.location.to_string(),
        "revision": status.visible.as_ref().map(Commit::as_str),
        "observed": status.observed.as_ref().map(Commit::as_str),
        "assertion_count": status.assertion_count,
        "retired": retired,
    }))
}
