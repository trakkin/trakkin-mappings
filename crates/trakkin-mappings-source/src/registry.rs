use std::{collections::BTreeSet, sync::OnceLock};

use anyhow::{Result, ensure};

use crate::Source;

static SOURCES: OnceLock<&[SourceDefinition]> = OnceLock::new();

pub struct SourceDefinition {
    pub namespace: &'static str,
    pub domains: &'static [&'static str],
    pub open: fn() -> Result<Box<dyn Source>>,
}

pub fn install(sources: &'static [SourceDefinition]) -> Result<()> {
    let mut namespaces = BTreeSet::new();
    ensure!(
        sources.iter().all(|s| namespaces.insert(s.namespace)),
        "duplicate source namespace"
    );
    ensure!(SOURCES.set(sources).is_ok(), "sources are installed twice");
    Ok(())
}

pub fn registered() -> &'static [SourceDefinition] {
    SOURCES.get().copied().unwrap_or_default()
}

pub fn definition(namespace: &str) -> Option<&'static SourceDefinition> {
    registered()
        .iter()
        .find(|source| source.namespace == namespace)
}
