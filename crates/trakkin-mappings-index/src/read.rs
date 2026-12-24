use std::collections::{BTreeMap, BTreeSet};

use trakkin_mappings_language::{Digest, EVALUATION_REVISION, NativeRef};

use super::{Index, indexed_digest};
use crate::{Commit, Result};

#[derive(Default, sqlx::FromRow)]
pub struct MappingCounts {
    pub total: i64,
    #[sqlx(json)]
    pub by_source: BTreeMap<String, i64>,
}

#[derive(sqlx::FromRow)]
pub struct Coverage {
    pub source: String,
    pub r#type: String,
    pub other: String,
    pub entries: i64,
}

impl Index {
    pub async fn record_sources(&self, ids: &[Digest]) -> Result<BTreeMap<Digest, String>> {
        if ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        let rows: Vec<(String, Vec<u8>)> = sqlx::query_as(
            r#"
SELECT id, source
FROM corpus.assertion
WHERE
    generation = (SELECT generation FROM corpus.state WHERE evaluator = $2)
    AND id = ANY($1)
"#,
        )
        .bind(ids.iter().map(ToString::to_string).collect::<Vec<_>>())
        .bind(EVALUATION_REVISION)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter()
            .map(|(id, source)| Ok((indexed_digest(id)?, super::record_source(source)?)))
            .collect()
    }

    pub async fn mapping_counts(&self) -> Result<Option<MappingCounts>> {
        Ok(sqlx::query_as(
            "SELECT assertion_count AS total, source_counts AS by_source
             FROM corpus.state WHERE visible IS NOT NULL AND evaluator = $1",
        )
        .bind(EVALUATION_REVISION)
        .fetch_optional(&self.pool)
        .await?)
    }

    pub async fn mapped_sources(
        &self,
        references: &[NativeRef],
    ) -> Result<BTreeMap<String, Vec<String>>> {
        Ok(sqlx::query_as(
            "SELECT reference, array_agg(DISTINCT source ORDER BY source) AS sources
             FROM corpus.mapped_entry CROSS JOIN unnest(sources) AS source
             WHERE reference = any($1) GROUP BY reference",
        )
        .bind(references.iter().map(NativeRef::as_str).collect::<Vec<_>>())
        .fetch_all(&self.pool)
        .await?
        .into_iter()
        .collect())
    }

    pub async fn coverage(&self) -> Result<Vec<Coverage>> {
        Ok(
            sqlx::query_as("SELECT source, type, other, entries FROM corpus.coverage")
                .fetch_all(&self.pool)
                .await?,
        )
    }

    /// Counting takes seconds, so it follows each change of the catalog or the mappings.
    pub async fn count_coverage(&self) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        sqlx::raw_sql(
            "LOCK TABLE corpus.coverage IN SHARE ROW EXCLUSIVE MODE; DELETE FROM corpus.coverage",
        )
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO corpus.coverage (source, type, other, entries)
             SELECT entry.source, entry.type, mapped.other, count(*) AS entries
             FROM (
                 SELECT DISTINCT reference, other
                 FROM corpus.mapped_entry CROSS JOIN unnest(sources) other
             ) mapped
             JOIN ingestion.native_projection entry USING (reference)
             WHERE entry.state = 'present'
             GROUP BY entry.source, entry.type, mapped.other",
        )
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn preview_context(
        &self,
        revision: &Commit,
        ids: &[Digest],
        opposite: &[Digest],
    ) -> Result<(BTreeMap<Digest, Digest>, BTreeSet<Digest>)> {
        let mut tx = self.read_transaction().await?;
        let (_, generation) = self.capture(&mut tx, Some(revision)).await?;
        let ids: Vec<_> = ids.iter().map(ToString::to_string).collect();
        let opposite: Vec<_> = opposite.iter().map(ToString::to_string).collect();
        let rows: Vec<(String, String)> = sqlx::query_as(
            r#"
SELECT id, meaning
FROM corpus.assertion
WHERE generation = $1 AND id = ANY($2)
"#,
        )
        .bind(generation)
        .bind(ids)
        .fetch_all(&mut *tx)
        .await?;
        let matches: Vec<String> = sqlx::query_scalar(
            r#"
SELECT DISTINCT meaning
FROM corpus.assertion
WHERE generation = $1 AND meaning = ANY($2)
"#,
        )
        .bind(generation)
        .bind(opposite)
        .fetch_all(&mut *tx)
        .await?;
        tx.commit().await?;
        let reviewed = rows
            .into_iter()
            .map(|(id, meaning)| Ok((indexed_digest(id)?, indexed_digest(meaning)?)))
            .collect::<Result<_>>()?;
        let conflicts = matches
            .into_iter()
            .map(indexed_digest)
            .collect::<Result<_>>()?;
        Ok((reviewed, conflicts))
    }
}
