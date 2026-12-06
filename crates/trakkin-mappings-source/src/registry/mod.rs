mod scope;

use std::{collections::BTreeSet, env};

use anyhow::{Context, Result, ensure};
use trakkin_mappings_language::{EVALUATION_REVISION, NativeRef, domain_digest};

use crate::Source;

pub use scope::Scope;

#[derive(Clone, Copy, Default)]
pub struct Definitions {
    runner: Option<&'static str>,
    sources: &'static [SourceDefinition],
}

tokio::task_local! { static RUN: Definitions; }

#[cfg(any(test, feature = "testing"))]
thread_local! { static FIXTURE: std::cell::Cell<Definitions> = std::cell::Cell::default(); }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Catalogue {
    pub root: &'static str,
    pub domains: &'static [&'static str],
}

#[derive(Clone, Copy, serde::Serialize)]
#[cfg_attr(feature = "schema", derive(utoipa::ToSchema))]
pub struct Attribution {
    pub name: &'static str,
    pub url: &'static str,
    pub note: &'static str,
}

pub struct SourceDefinition {
    pub namespace: &'static str,
    pub icon_url: Option<&'static str>,
    pub attribution: Option<Attribution>,
    pub coordination_key: Option<&'static str>,
    pub domains: &'static [&'static str],
    pub catalogues: &'static [Catalogue],
    pub open: fn(Catalogue) -> Result<Box<dyn Source>>,
    pub record_key: fn(&str, &str) -> Result<String>,
    pub projection: &'static dyn crate::projection::Projection,
    pub projection_id: &'static str,
    pub projection_revision: u32,
}

#[derive(Clone, Copy)]
pub struct CatalogueOwner<'a> {
    source: &'a SourceDefinition,
    catalogue: Catalogue,
}

impl Definitions {
    pub fn new(runner: Option<&'static str>, sources: &'static [SourceDefinition]) -> Result<Self> {
        let mut namespaces = BTreeSet::new();
        ensure!(
            sources.iter().all(|s| namespaces.insert(s.namespace)),
            "duplicate source namespace"
        );
        ensure!(
            sources
                .iter()
                .all(|s| !s.coordination_key().trim().is_empty()),
            "empty source coordination key"
        );
        Ok(Self { runner, sources })
    }

    pub fn current() -> Self {
        RUN.try_with(|definitions| *definitions)
            .unwrap_or_else(|_| {
                #[cfg(any(test, feature = "testing"))]
                {
                    FIXTURE.get()
                }
                #[cfg(not(any(test, feature = "testing")))]
                {
                    Self::default()
                }
            })
    }

    pub fn run<T>(self, f: impl FnOnce() -> T) -> T {
        RUN.sync_scope(self, f)
    }

    pub async fn scope<F: Future>(self, f: F) -> F::Output {
        RUN.scope(self, f).await
    }
}

pub fn inherit<T>(job: impl FnOnce() -> T) -> impl FnOnce() -> T {
    let definitions = Definitions::current();
    move || definitions.run(job)
}

pub fn blocking<T: Send + 'static>(
    job: impl FnOnce() -> T + Send + 'static,
) -> tokio::task::JoinHandle<T> {
    tokio::task::spawn_blocking(inherit(job))
}

#[cfg(any(test, feature = "testing"))]
pub fn install(sources: &'static [SourceDefinition]) {
    FIXTURE.set(Definitions::new(None, sources).unwrap());
}

pub fn runner() -> Option<&'static str> {
    Definitions::current().runner
}

pub fn registered() -> &'static [SourceDefinition] {
    Definitions::current().sources
}

impl Catalogue {
    pub const fn new(root: &'static str, domains: &'static [&'static str]) -> Self {
        Self { root, domains }
    }
}

impl SourceDefinition {
    pub fn coordination_key(&self) -> &'static str {
        self.coordination_key.unwrap_or(self.namespace)
    }

    pub fn fingerprint(&self) -> String {
        let domains = self.domains.iter().collect::<BTreeSet<_>>();
        let semantics = (
            EVALUATION_REVISION,
            self.namespace,
            self.projection_id,
            self.projection_revision,
            domains,
        );
        let bytes = serde_json::to_vec(&semantics).expect("projection semantics serialize");
        domain_digest("trakkin:source-projection:v1", &bytes).to_string()
    }

    pub fn reference_parts<'a>(&self, reference: &'a NativeRef) -> Result<(&'a str, &'a str)> {
        ensure!(
            reference.namespace() == self.namespace,
            "reference belongs to a different mirror"
        );
        let (kind, id) = reference
            .opaque()
            .split_once('/')
            .context("expected a native kind/ID reference")?;
        self.key(kind, id)?;
        Ok((kind, id))
    }

    pub fn key_parts<'a>(&self, key: &'a str) -> Result<(&'a str, &'a str)> {
        let (kind, id) = key
            .split_once(':')
            .context("expected a native kind:ID key")?;
        ensure!(self.key(kind, id)? == key, "noncanonical native key");
        Ok((kind, id))
    }

    pub fn key(&self, kind: &str, id: &str) -> Result<String> {
        ensure!(
            self.domains.contains(&kind),
            "unsupported native kind {kind}"
        );
        (self.record_key)(kind, id)
    }

    pub fn reference(&self, kind: &str, id: &str) -> Result<NativeRef> {
        self.key(kind, id)?;
        Ok(format!("{}://{kind}/{id}", self.namespace).parse()?)
    }

    pub fn reference_for_key(&self, key: &str) -> Result<NativeRef> {
        let (kind, id) = self.key_parts(key)?;
        self.reference(kind, id)
    }

    pub fn catalogue(&self, domains: &[&str]) -> Result<&Catalogue> {
        self.catalogues
            .iter()
            .find(|catalogue| {
                domains.len() == catalogue.domains.len()
                    && catalogue
                        .domains
                        .iter()
                        .all(|domain| domains.contains(domain))
            })
            .with_context(|| {
                format!(
                    "Choose one complete catalogue for {}: {}",
                    self.namespace,
                    self.root_domains().collect::<Vec<_>>().join(", ")
                )
            })
    }

    pub fn root_domains(&self) -> impl ExactSizeIterator<Item = &'static str> {
        self.catalogues.iter().map(|catalogue| catalogue.root)
    }

    pub fn select(&self, root: &str) -> Result<CatalogueOwner<'_>> {
        let catalogue = self
            .catalogues
            .iter()
            .find(|catalogue| catalogue.root == root)
            .with_context(|| {
                format!(
                    "Unsupported catalogue {root}; choose a root domain: {}",
                    self.root_domains().collect::<Vec<_>>().join(", ")
                )
            })?;
        Ok(CatalogueOwner {
            source: self,
            catalogue: *catalogue,
        })
    }
}

impl CatalogueOwner<'_> {
    pub fn namespace(self) -> &'static str {
        self.source.namespace
    }

    pub fn catalogue(self) -> Catalogue {
        self.catalogue
    }

    pub fn open(self) -> Result<Box<dyn Source>> {
        (self.source.open)(self.catalogue)
    }
}

pub fn definition(namespace: &str) -> Option<&'static SourceDefinition> {
    registered()
        .iter()
        .find(|source| source.namespace == namespace)
}

pub fn required_env(name: &str) -> Result<String> {
    env::var(name).with_context(|| format!("Set {name}"))
}

pub fn numeric_key(kind: &str, id: &str) -> Result<String> {
    let number = id.parse::<u64>().context("invalid native ID")?;
    ensure!(
        number > 0 && number.to_string() == id,
        "noncanonical native ID"
    );
    Ok(format!("{kind}:{id}"))
}
