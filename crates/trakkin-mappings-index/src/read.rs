use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use trakkin_mappings_language::{Alignment, Composition, Digest, EVALUATION_REVISION, Expression};
use trakkin_mappings_source::storage::catalog;

use super::Index;
use crate::{Commit, Evaluated, Result};

#[derive(Default, sqlx::FromRow)]
pub struct MappingCounts {
    pub total: i64,
    #[sqlx(json)]
    pub by_source: BTreeMap<String, i64>,
}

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

pub(super) struct Facets<'a> {
    pub mode: &'static str,
    pub left: Vec<&'a str>,
    pub right: Vec<&'a str>,
    pub shapes: Vec<&'static str>,
}

impl Index {
    pub async fn mapping_counts(&self) -> Result<Option<MappingCounts>> {
        Ok(sqlx::query_as(
            "SELECT assertion_count AS total, source_counts AS by_source
             FROM corpus.state WHERE visible IS NOT NULL AND evaluator = $1",
        )
        .bind(EVALUATION_REVISION)
        .fetch_optional(&self.pool)
        .await?)
    }

    pub async fn browse(&self, filter: &Browse<'_>, limit: u32) -> Result<BrowsePage> {
        let limit = limit.clamp(1, 100);
        let mut tx = self.read_transaction().await?;
        let (_, generation) = self.capture(&mut tx, filter.expected).await?;
        let sources = if !filter.query.is_empty()
            && !filter.public_sources.is_empty()
            && catalog::installed(&mut tx).await?
        {
            filter.public_sources
        } else {
            &[]
        };
        let mut rows = filter
            .fetch(&mut tx, generation, limit + 1, sources)
            .await?;
        let limit = limit as usize;
        let next = (rows.len() > limit).then(|| rows[limit - 1].id.clone());
        rows.truncate(limit);
        tx.commit().await?;
        Ok(BrowsePage { rows, next })
    }
}

impl<'a> Facets<'a> {
    pub fn new(evaluated: &'a Evaluated) -> Self {
        let statement = evaluated.assertion.record.statement();
        let meaning = &evaluated.meaning;
        let sources = |side: &'a Expression| {
            side.selections
                .iter()
                .map(|s| s.root.namespace())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect()
        };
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
            left: sources(&statement.left),
            right: sources(&statement.right),
            shapes,
        }
    }
}
