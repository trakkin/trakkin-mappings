use std::collections::BTreeMap;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgPool, Postgres, QueryBuilder, Transaction, types::Json};
use trakkin_mappings_language::NativeRef;

use super::native_search::{NativeSearch, SearchCursor};
use crate::projection::State;

#[derive(Default, Serialize)]
pub struct NativePage {
    pub records: Vec<NativeDocument>,
    pub next: Option<SearchCursor>,
}

#[derive(sqlx::FromRow)]
struct NativeHit {
    document: Json<NativeDocument>,
    source: String,
    key: String,
}

#[derive(Clone)]
pub struct Catalog {
    pool: PgPool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct NativeDocument {
    pub reference: NativeRef,
    pub revision: i64,
    #[serde(default)]
    pub hash: String,
    pub state: State,
    #[serde(default)]
    pub titles: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
    pub poster_url: Option<String>,
    pub kind: Option<String>,
    pub media_class: Option<String>,
    pub status: Option<String>,
    pub year: Option<u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub counts: BTreeMap<String, u64>,
    #[serde(default)]
    pub relations: Vec<NativeRelation>,
    #[serde(default)]
    pub targets: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct NativeRelation {
    pub kind: String,
    pub reference: NativeRef,
}

impl NativePage {
    pub(super) const MAX_SIZE: u32 = 100;

    async fn fetch(
        mut query: QueryBuilder<Postgres>,
        connection: &mut PgConnection,
        limit: u32,
    ) -> Result<Self, sqlx::Error> {
        let rows: Vec<NativeHit> = query.build_query_as().fetch_all(connection).await?;
        let limit = limit.clamp(1, Self::MAX_SIZE) as usize;
        let next = (rows.len() > limit).then(|| {
            let hit = &rows[limit - 1];
            SearchCursor(hit.source.clone(), hit.key.clone())
        });
        let records = rows
            .into_iter()
            .take(limit)
            .map(|hit| hit.document.0)
            .collect();
        Ok(Self { records, next })
    }
}

impl Catalog {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn search_page(
        &self,
        query: &NativeSearch<'_>,
        after: Option<&SearchCursor>,
        limit: u32,
    ) -> Result<NativePage> {
        anyhow::ensure!((1..=100).contains(&limit), "invalid native search limit");
        let mut tx = self.read().await?;
        let page = if installed(&mut tx).await? {
            NativePage::fetch(query.page_query(after, limit), &mut tx, limit).await?
        } else {
            NativePage::default()
        };
        tx.commit().await?;
        Ok(page)
    }

    async fn read(&self) -> Result<Transaction<'_, Postgres>> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await?;
        sqlx::query("SELECT set_config('statement_timeout', '15s', true)")
            .execute(&mut *tx)
            .await?;
        Ok(tx)
    }
}

async fn installed(tx: &mut Transaction<'_, Postgres>) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT to_regclass('ingestion.native_projection') IS NOT NULL")
        .fetch_one(&mut **tx)
        .await
}
