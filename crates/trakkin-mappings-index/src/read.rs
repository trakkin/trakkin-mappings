use serde::Serialize;
use trakkin_mappings_language::{Alignment, Composition, Digest, Meaning, Statement};
use trakkin_mappings_source::storage::catalog;

use super::Index;
use crate::{Commit, Result};

#[derive(Debug, Default)]
pub struct Browse<'a> {
    pub expected: Option<&'a Commit>,
    pub after: Option<&'a Digest>,
    pub query: &'a str,
    pub public_sources: &'a [String],
}

pub struct BrowsePage {
    pub rows: Vec<BrowseRow>,
    pub next: Option<Digest>,
}

#[derive(Serialize)]
pub struct BrowseRow {
    pub id: Digest,
    pub source: String,
    pub operator: String,
    pub mode: String,
    pub shapes: Vec<String>,
}

pub(super) struct Facets {
    pub mode: &'static str,
    pub shapes: Vec<&'static str>,
}

impl Index {
    pub async fn browse(&self, filter: &Browse<'_>, limit: u32) -> Result<BrowsePage> {
        let limit = limit.clamp(1, 100);
        let mut tx = self.read_transaction().await?;
        self.capture(&mut tx, filter.expected).await?;
        let sources = if !filter.query.is_empty()
            && !filter.public_sources.is_empty()
            && catalog::installed(&mut tx).await?
        {
            filter.public_sources
        } else {
            &[]
        };
        let mut rows = filter.fetch(&mut tx, limit + 1, sources).await?;
        let limit = limit as usize;
        let next = (rows.len() > limit).then(|| rows[limit - 1].id.clone());
        rows.truncate(limit);
        tx.commit().await?;
        Ok(BrowsePage { rows, next })
    }
}

impl Facets {
    pub fn new(statement: &Statement, meaning: &Meaning) -> Self {
        let mut shapes = Vec::new();
        if statement.selections().any(|s| s.selector.is_some()) {
            shapes.push("structural");
        }
        if statement.selections().any(|s| s.slice.is_some()) {
            shapes.push("slice");
        }
        if [&statement.left, &statement.right]
            .iter()
            .any(|side| side.composition != Composition::Single)
        {
            shapes.push("composite");
        }
        if shapes.is_empty() {
            shapes.push("direct");
        }
        Self {
            mode: match meaning.alignment {
                Alignment::Collective => "collective",
                Alignment::Positional(_) => "positional",
            },
            shapes,
        }
    }
}
