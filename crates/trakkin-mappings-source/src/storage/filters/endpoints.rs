use std::marker::PhantomData;

use sift_query::SearchEntity;
use sqlx::{FromRow, PgConnection, Postgres, QueryBuilder, Transaction, postgres::PgRow};

use super::{Filters, metadata::Attribute, sql::Select};

const MAX_KEYS: i64 = 8192;
const WINDOW: u32 = 1024;

pub enum SearchScope {
    Exact,
    Browse,
    Text,
}

pub enum SearchPath<'a> {
    Ordered,
    Window { descending: bool },
    TextIndex,
    Metadata(References<'a>),
}

pub struct References<'a>(&'a [Attribute]);

pub struct EndpointPage<'a, E> {
    filters: &'a Filters,
    select: Select,
    size: u32,
    descending: bool,
    row: PhantomData<E>,
}

impl SearchPath<'_> {
    pub fn push_window(&self, sql: &mut QueryBuilder<Postgres>) {
        if let Self::Window { descending } = self {
            sql.push(if *descending {
                " ORDER BY id DESC"
            } else {
                " ORDER BY id"
            })
            .push(" LIMIT ")
            .push(WINDOW);
        }
    }
}

impl References<'_> {
    pub fn push(&self, sql: &mut QueryBuilder<Postgres>) {
        sql.push("SELECT reference FROM ingestion.native_projection WHERE projection_id IN (");
        for (index, attribute) in self.0.iter().enumerate() {
            if index != 0 {
                sql.push(" UNION ALL ");
            }
            sql.push("SELECT projection_id FROM ingestion.field_values");
            attribute.push_match(sql);
        }
        sql.push(")");
    }
}

impl Filters {
    pub fn endpoint_page<E: SearchEntity>(
        &self,
        size: u32,
        descending: bool,
    ) -> Result<EndpointPage<'_, E>, String> {
        let size = size.clamp(1, 101);
        Ok(EndpointPage {
            filters: self,
            select: self.endpoint_select::<E>(size, descending)?,
            size,
            descending,
            row: PhantomData,
        })
    }

    async fn narrowest(
        &self,
        connection: &mut PgConnection,
    ) -> sqlx::Result<Option<References<'_>>> {
        if self.attributes.is_empty() {
            return Ok(None);
        }

        let mut sql = QueryBuilder::new("");
        for (index, attribute) in self.attributes.iter().enumerate() {
            if index != 0 {
                sql.push(" UNION ALL ");
            }
            sql.push("SELECT ")
                .push(index)
                .push(", count(*) FROM (SELECT 1 FROM ingestion.field_values");
            attribute.push_match(&mut sql);
            sql.push(" LIMIT ").push(MAX_KEYS + 1).push(") hits");
        }
        let counts: Vec<(i32, i64)> = sql.build_query_as().fetch_all(connection).await?;
        if self.any {
            let total = counts.iter().map(|(_, count)| count).sum::<i64>();
            return Ok((total <= MAX_KEYS).then_some(References(&self.attributes)));
        }
        Ok(counts
            .into_iter()
            .min_by_key(|(_, count)| *count)
            .filter(|(_, count)| *count <= MAX_KEYS)
            .map(|(index, _)| References(std::slice::from_ref(&self.attributes[index as usize]))))
    }
}

impl<E> EndpointPage<'_, E>
where
    E: for<'r> FromRow<'r, PgRow> + Send + Unpin,
{
    pub async fn fetch(
        self,
        tx: &mut Transaction<'_, Postgres>,
        scope: SearchScope,
        candidates: impl Fn(&mut QueryBuilder<Postgres>, SearchPath<'_>),
    ) -> sqlx::Result<Vec<E>> {
        let query = |select: Select, path| {
            let mut page = select.page();
            candidates(&mut page.scope, path);
            page.finish()
        };
        let path = if matches!(scope, SearchScope::Exact) {
            SearchPath::Ordered
        } else if let Some(hits) = self.filters.narrowest(tx).await? {
            SearchPath::Metadata(hits)
        } else if matches!(scope, SearchScope::Text) {
            let window = SearchPath::Window {
                descending: self.descending,
            };
            let rows = query(self.select.clone(), window)
                .build_query_as()
                .fetch_all(&mut **tx)
                .await?;
            if rows.len() == self.size as usize {
                return Ok(rows);
            }
            SearchPath::TextIndex
        } else {
            SearchPath::Ordered
        };
        query(self.select, path)
            .build_query_as()
            .fetch_all(&mut **tx)
            .await
    }
}
