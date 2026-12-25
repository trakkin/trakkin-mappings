mod history;
mod record;
#[cfg(test)]
mod tests;

pub use history::{History, Mapping};

use anyhow::Result;
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgPool};
use utoipa::ToSchema;

#[derive(Clone)]
pub struct Changelog {
    pool: PgPool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize, sqlx::Type, ToSchema)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum Change {
    Added,
    Updated,
    Removed,
}

#[derive(Serialize, ToSchema)]
#[schema(as = Changelog)]
pub struct Page {
    pub days: Vec<Day>,
    #[schema(required = true, value_type = Option<String>, format = Date)]
    pub later: Option<NaiveDate>,
    #[schema(required = true, value_type = Option<String>, format = Date)]
    pub earlier: Option<NaiveDate>,
    #[schema(required = true, value_type = Option<String>, format = Date)]
    pub first: Option<NaiveDate>,
    #[schema(required = true, value_type = Option<String>, format = Date)]
    pub last: Option<NaiveDate>,
}

#[derive(Debug, Eq, PartialEq, Serialize, ToSchema)]
pub struct Day {
    #[schema(value_type = String, format = Date)]
    pub day: NaiveDate,
    pub mappings: Vec<MappingChanges>,
    pub entries: Vec<EntryChanges>,
}

#[derive(Debug, Eq, FromRow, PartialEq, Serialize, ToSchema)]
pub struct MappingChanges {
    pub sources: String,
    pub added: i64,
    pub updated: i64,
    pub removed: i64,
}

#[derive(Debug, Eq, FromRow, PartialEq, Serialize, ToSchema)]
pub struct EntryChanges {
    pub source: String,
    pub added: i64,
    pub updated: i64,
    pub removed: i64,
    pub complete: bool,
}

pub struct Selection<'a> {
    pub day: NaiveDate,
    pub change: Change,
    pub sources: Option<&'a str>,
    pub offset: usize,
    pub limit: usize,
}

#[derive(FromRow)]
struct Dated<T> {
    day: NaiveDate,
    #[sqlx(flatten)]
    changes: T,
}

#[derive(FromRow)]
struct ShardCounts {
    base: Option<String>,
    target: String,
    sources: String,
    shards: Vec<String>,
    counts: Vec<i32>,
}

impl Changelog {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn install(pool: &PgPool) -> Result<()> {
        sqlx::migrate!().run(pool).await?;
        Ok(())
    }

    pub async fn page(&self, date: Option<NaiveDate>, limit: usize) -> Result<Page> {
        let listed: Vec<NaiveDate> = sqlx::query_scalar(
            "SELECT day FROM changelog.mapping
             UNION
             SELECT day FROM changelog.entry WHERE added + updated + removed > 0
             ORDER BY day DESC",
        )
        .fetch_all(&self.pool)
        .await?;
        let start = date
            .map_or(0, |date| listed.partition_point(|day| *day > date))
            .min(listed.len().saturating_sub(1));
        let end = listed.len().min(start + limit);
        let dates = &listed[start..end];
        let mappings: Vec<Dated<MappingChanges>> = sqlx::query_as(
            "SELECT day, sources, added, updated, removed FROM changelog.mapping
             WHERE day = ANY($1) ORDER BY sources",
        )
        .bind(dates)
        .fetch_all(&self.pool)
        .await?;
        let entries: Vec<Dated<EntryChanges>> = sqlx::query_as(
            "SELECT day, source, added, updated, removed, complete FROM changelog.entry
             WHERE day = ANY($1) AND (added + updated + removed > 0 OR NOT complete)
             ORDER BY source",
        )
        .bind(dates)
        .fetch_all(&self.pool)
        .await?;
        let mut days: Vec<_> = dates
            .iter()
            .map(|day| Day {
                day: *day,
                mappings: Vec::new(),
                entries: Vec::new(),
            })
            .collect();
        for Dated { day, changes } in mappings {
            if let Some(listed) = days.iter_mut().find(|listed| listed.day == day) {
                listed.mappings.push(changes);
            }
        }
        for Dated { day, changes } in entries {
            if let Some(listed) = days.iter_mut().find(|listed| listed.day == day) {
                listed.entries.push(changes);
            }
        }
        Ok(Page {
            days,
            later: (start > 0).then(|| listed[start.saturating_sub(limit)]),
            earlier: listed.get(end).copied(),
            first: listed.last().copied(),
            last: listed.first().copied(),
        })
    }

    pub async fn mappings(
        &self,
        history: &History,
        selection: Selection<'_>,
    ) -> Result<Vec<Mapping>> {
        let rows: Vec<ShardCounts> = sqlx::query_as(
            "SELECT
                 d.base,
                 d.target,
                 m.sources,
                 m.shards,
                 CASE $2
                     WHEN 'added' THEN m.shard_added
                     WHEN 'updated' THEN m.shard_updated
                     ELSE m.shard_removed
                 END AS counts
             FROM changelog.mapping AS m
             INNER JOIN changelog.day AS d ON m.day = d.day
             WHERE m.day = $1 AND ($3::text IS NULL OR m.sources = $3)
             ORDER BY m.sources",
        )
        .bind(selection.day)
        .bind(selection.change)
        .bind(selection.sources)
        .fetch_all(&self.pool)
        .await?;
        let Some((base, target)) = rows
            .first()
            .map(|row| (row.base.clone(), row.target.clone()))
        else {
            return Ok(Vec::new());
        };
        let mut offset = selection.offset;
        let mut available = 0;
        let mut wanted = Vec::new();
        for (sources, shard, count) in rows.into_iter().flat_map(|row| {
            row.shards
                .into_iter()
                .zip(row.counts)
                .map(move |(shard, count)| (row.sources.clone(), shard, count as usize))
        }) {
            if wanted.is_empty() && count <= offset {
                offset -= count;
            } else if available >= offset + selection.limit {
                break;
            } else if count > 0 {
                available += count;
                wanted.push((sources, shard));
            }
        }
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        let history = history.clone();
        let mappings = tokio::task::spawn_blocking(move || {
            let changed = history.changed(base.as_deref(), &target)?;
            let shards = wanted
                .iter()
                .filter_map(|shard| changed.get(shard))
                .collect::<Vec<_>>();
            history.read(&shards)
        })
        .await??;
        Ok(mappings
            .into_iter()
            .flatten()
            .filter(|mapping| mapping.change() == Some(selection.change))
            .skip(offset)
            .take(selection.limit)
            .collect())
    }
}
