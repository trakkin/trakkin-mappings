use anyhow::{Result, ensure};

use super::{Catalogue, SourceDefinition};

pub enum Scope {
    Catalogue(Catalogue),
    Fixture(Vec<&'static str>),
}

impl Scope {
    pub fn owned(source: &SourceDefinition, catalogue: Catalogue) -> Result<Self> {
        ensure!(
            source.catalogues.contains(&catalogue),
            "Invalid catalogue {} for {}",
            catalogue.root,
            source.namespace
        );
        Ok(Self::Catalogue(catalogue))
    }

    pub fn catalogue(&self) -> Option<Catalogue> {
        match self {
            Self::Catalogue(catalogue) => Some(*catalogue),
            Self::Fixture(_) => None,
        }
    }

    fn domains(&self) -> &[&str] {
        match self {
            Self::Catalogue(catalogue) => catalogue.domains,
            Self::Fixture(domains) => domains,
        }
    }

    pub fn contains(&self, domain: &str) -> bool {
        self.domains().contains(&domain)
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = &str> {
        self.domains().iter().copied()
    }

    pub fn fixture(source: &SourceDefinition, selected: &[&str]) -> Result<Self> {
        if let Ok(catalogue) = source.catalogue(selected) {
            return Ok(Self::Catalogue(*catalogue));
        }
        ensure!(!selected.is_empty(), "Dataset selection is empty");
        let domains: std::collections::BTreeSet<_> = selected
            .iter()
            .map(|domain| {
                source
                    .domains
                    .iter()
                    .copied()
                    .find(|supported| supported == domain)
                    .ok_or_else(|| anyhow::anyhow!("Unsupported acquisition domain {domain}"))
            })
            .collect::<Result<_>>()?;
        Ok(Self::Fixture(domains.into_iter().collect()))
    }
}
