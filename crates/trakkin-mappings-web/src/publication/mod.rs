pub(crate) mod http;
pub(crate) mod inbox;
mod submissions;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod webhook;

pub(crate) use http::{changes, manage, submit};
pub(crate) use inbox::review;
pub(crate) use webhook::webhook;

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use anyhow::Result;
use serde::Serialize;
use trakkin_mappings_corpus::{Agreement, Commit, Corpus, Location, Patch, cache_directory};
use trakkin_mappings_language::{Digest, domain_digest};

use crate::{
    author,
    github::{GitHub, Repository},
    response::{WebError, WebResult},
    review,
    state::{App, Indexed},
};

struct SubmissionPatch {
    patch: Patch,
    content: Digest,
}

struct Checkout {
    location: Location,
    corpus: Corpus,
}

pub(crate) struct Upstream {
    cache: PathBuf,
    repository: Repository,
    corpus: Arc<Mutex<Option<Checkout>>>,
}

#[derive(Serialize)]
pub(crate) struct PatchFile {
    pub(crate) path: String,
    before: Option<String>,
    pub(crate) after: Option<String>,
}

struct Preview {
    instance: String,
    base_branch: String,
    revision: Commit,
    tree: String,
    digest: Digest,
    files: Vec<PatchFile>,
    agreement: Option<Agreement>,
}

impl SubmissionPatch {
    fn new(items: &[author::DraftItem]) -> Result<Self> {
        let mut patch = Patch::default();
        for item in items {
            item.append_to(&mut patch);
        }
        let content = Digest::of_bytes(&serde_json::to_vec(items)?);
        Ok(Self { patch, content })
    }

    fn digest(&self, location: &Location, revision: &Commit) -> Result<Digest> {
        let basis = (
            location.repository(),
            location.branch(),
            revision.as_str(),
            &self.content,
        );
        Ok(domain_digest(
            "trakkin:contribution:v1",
            &serde_json::to_vec(&basis)?,
        ))
    }
}

impl Checkout {
    fn preview(
        &mut self,
        submission: SubmissionPatch,
        indexed: Indexed,
        original: Option<Commit>,
    ) -> WebResult<Preview> {
        let patch = &submission.patch;
        let snapshot = self.corpus.refresh().map_err(|error| unavailable(&error))?;
        let revision = snapshot.commit().clone();
        if revision != indexed.revision || original.is_some_and(|original| original != revision) {
            return Err(WebError::conflict(
                "The mapping repository changed. Refresh the index and review this patch again.",
            ));
        }
        let plan = patch
            .plan(&snapshot)
            .map_err(|error| WebError::conflict(error.to_string()))?;
        if plan.files.is_empty() {
            return Err(WebError::bad("The staged changes produce an empty patch."));
        }
        let paths: Vec<_> = plan.files.iter().map(|file| file.path.clone()).collect();
        let mut before = self.corpus.patch_inputs(&revision, &paths)?;
        let mut files = Vec::with_capacity(plan.files.len());
        for file in plan.files {
            let original = before.remove(&file.path);
            files.push(PatchFile {
                path: file.path,
                before: original.map(String::from_utf8).transpose()?,
                after: file.content.map(String::from_utf8).transpose()?,
            });
        }
        if files.len() > 128 || serde_json::to_vec(&files)?.len() > 16 * 1024 * 1024 {
            return Err(WebError::bad(
                "This patch is too large to submit here. Stage fewer changes.",
            ));
        }
        let digest = submission.digest(&self.location, &revision)?;
        let tree = self.corpus.tree_id(&revision)?;
        Ok(Preview {
            instance: indexed.instance,
            base_branch: self.location.branch().to_owned(),
            revision,
            tree,
            digest,
            files,
            agreement: indexed.agreement,
        })
    }
}

impl Upstream {
    pub(crate) fn new(repository: Repository) -> Result<Self> {
        Ok(Self {
            cache: cache_directory()?,
            repository,
            corpus: Arc::default(),
        })
    }

    pub(crate) fn target(&self, indexed: &Indexed) -> WebResult<Location> {
        let location = indexed.location.clone();
        if !self.repository.matches_location(&location) {
            return Err(WebError::unavailable(format!(
                "Contribution is disabled because the index follows {location}, not github.com/{}.",
                self.repository
            )));
        }
        Ok(location)
    }

    async fn preview(
        &self,
        items: &[author::DraftItem],
        indexed: Indexed,
        original: Option<Commit>,
    ) -> WebResult<Preview> {
        let location = self.target(&indexed)?;
        let patch = SubmissionPatch::new(items)?;
        let corpus = self.corpus.clone();
        let cache = self.cache.clone();
        tokio::task::spawn_blocking(move || {
            let mut slot = corpus
                .lock()
                .map_err(|_| WebError::unavailable("Corpus cache unavailable."))?;
            let checkout = match &mut *slot {
                Some(checkout)
                    if checkout.location == location
                        && checkout.corpus.instance() == indexed.instance =>
                {
                    checkout
                }
                slot => {
                    let corpus = location
                        .open(Some(&indexed.instance), || Ok(cache))
                        .map_err(|error| unavailable(&error))?;
                    slot.insert(Checkout { location, corpus })
                }
            };
            checkout.preview(patch, indexed, original)
        })
        .await?
    }
}

fn unavailable(error: &dyn std::fmt::Display) -> WebError {
    eprintln!("Corpus refresh failed: {error:#}");
    WebError::unavailable("Trakkin couldn't load or validate the mapping repository.")
}

async fn build_preview(
    app: &App,
    items: &[author::DraftItem],
    editing: Option<&submissions::Editing>,
) -> WebResult<Preview> {
    if items.is_empty() {
        return Err(WebError::bad("There are no staged changes."));
    }
    let keys = items
        .iter()
        .filter_map(|item| item.proposal.clone())
        .collect::<Vec<_>>();
    review::current(app, &keys).await?;
    let upstream = &github(app)?.upstream;
    let indexed = app.require_indexed().await?;
    let original = editing
        .map(|edit| edit.original(upstream, &indexed))
        .transpose()?;
    upstream.preview(items, indexed, original).await
}

fn github(app: &App) -> WebResult<&GitHub> {
    app.github
        .as_ref()
        .ok_or_else(|| WebError::unavailable("Contributions are not configured."))
}

#[cfg(test)]
mod tests;
