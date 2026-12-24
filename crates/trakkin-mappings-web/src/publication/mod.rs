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
use trakkin_mappings_corpus::{
    Agreement, Commit, Corpus, Location, Patch, Snapshot, cache_directory,
};
use trakkin_mappings_discovery::proposals::review_scope;
use trakkin_mappings_language::{Digest, domain_digest};

use crate::{
    author,
    github::{GitHub, Repository},
    response::{WebError, WebResult},
    state::{App, Indexed},
    suggestions,
};

struct SubmissionPatch {
    patch: Patch,
    content: Digest,
}

struct Checkout {
    location: Location,
    corpus: Corpus,
    indexed: Option<Arc<Snapshot>>,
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

    fn digest(
        &self,
        location: &Location,
        manifest: &Digest,
        revision: &Commit,
        scope: Option<&Digest>,
    ) -> Result<Digest> {
        // Unrelated records can move into or out of the same physical shard.
        let basis = (
            location.repository(),
            location.branch(),
            manifest,
            scope,
            scope.is_none().then_some(revision.as_str()),
            &self.content,
        );
        Ok(domain_digest(
            "trakkin:contribution:v1",
            &serde_json::to_vec(&basis)?,
        ))
    }
}

impl Checkout {
    fn snapshots(&mut self, revision: &Commit) -> Result<(Arc<Snapshot>, Arc<Snapshot>)> {
        let tip = self.corpus.refresh()?;
        if tip.commit() == revision {
            self.indexed = Some(tip.clone());
            return Ok((tip.clone(), tip));
        }
        if let Some(indexed) = &self.indexed
            && indexed.commit() == revision
        {
            return Ok((indexed.clone(), tip));
        }
        let indexed = self.corpus.resume(revision)?;
        self.indexed = Some(indexed.clone());
        Ok((indexed, self.corpus.visible().expect("resumed corpus")))
    }

    fn preview(
        &mut self,
        submission: SubmissionPatch,
        indexed: Indexed,
        original: Option<Commit>,
    ) -> WebResult<Preview> {
        let patch = &submission.patch;
        let (base, tip) = self
            .snapshots(&indexed.revision)
            .map_err(|error| unavailable(&error))?;
        let snapshot = match original {
            Some(revision) if revision == *base.commit() => base.clone(),
            Some(revision) if revision != *tip.commit() => self
                .corpus
                .resume(&revision)
                .map_err(|error| unavailable(&error))?,
            _ => tip.clone(),
        };
        if snapshot.manifest().agreement != indexed.agreement {
            return Err(WebError::conflict(
                "The contribution terms changed. Review the current agreement.",
            ));
        }
        let revision = snapshot.commit().clone();
        let plan = patch
            .plan(&snapshot)
            .map_err(|error| WebError::conflict(error.to_string()))?;
        let manifest = manifest_digest(&self.corpus, &revision)?;
        let scope = review_scope(&snapshot, patch)?;
        for other in [&base, &tip] {
            if other.commit() != &revision
                && (scope.is_none()
                    || manifest_digest(&self.corpus, other.commit())? != manifest
                    || review_scope(other, patch)? != scope)
            {
                return Err(WebError::conflict(
                    "The contribution terms or related mappings changed. Refresh the index and review this patch again.",
                ));
            }
        }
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
        let digest = submission.digest(&self.location, &manifest, &revision, scope.as_ref())?;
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
                    slot.insert(Checkout {
                        location,
                        corpus,
                        indexed: None,
                    })
                }
            };
            checkout.preview(patch, indexed, original)
        })
        .await?
    }
}

fn manifest_digest(corpus: &Corpus, revision: &Commit) -> Result<Digest> {
    let files = corpus.patch_inputs(revision, &["manifest.toml".into()])?;
    let bytes = files
        .get("manifest.toml")
        .ok_or_else(|| anyhow::anyhow!("Missing corpus manifest"))?;
    Ok(Digest::of_bytes(bytes))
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
    suggestions::current(app, &keys).await?;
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
