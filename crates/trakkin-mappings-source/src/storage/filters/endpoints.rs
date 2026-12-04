use std::marker::PhantomData;

use sift_query::SearchEntity;
use sqlx::{FromRow, Postgres, QueryBuilder, Transaction, postgres::PgRow};

use super::{Filters, sql::Select};

const WINDOW: u32 = 1024;

pub enum SearchScope {
    Browse,
    Text,
}

#[derive(Clone, Copy)]
pub enum SearchPath {
    Ordered,
    Window { descending: bool },
    TextIndex,
}

pub struct EndpointPage<E> {
    select: Select,
    size: u32,
    descending: bool,
    row: PhantomData<E>,
}

impl SearchPath {
    pub fn push_window(self, sql: &mut QueryBuilder<Postgres>) {
        if let Self::Window { descending } = self {
            sql.push(if descending {
                " ORDER BY id DESC"
            } else {
                " ORDER BY id"
            })
            .push(" LIMIT ")
            .push(WINDOW);
        }
    }
}

impl Filters {
    pub fn endpoint_page<E: SearchEntity>(
        &self,
        size: u32,
        descending: bool,
    ) -> Result<EndpointPage<E>, String> {
        let size = size.clamp(1, 101);
        Ok(EndpointPage {
            select: self.select::<E>(size, descending)?,
            size,
            descending,
            row: PhantomData,
        })
    }
}

impl<E> EndpointPage<E>
where
    E: for<'r> FromRow<'r, PgRow> + Send + Unpin,
{
    pub async fn fetch(
        self,
        tx: &mut Transaction<'_, Postgres>,
        scope: SearchScope,
        candidates: impl Fn(&mut QueryBuilder<Postgres>, SearchPath),
    ) -> sqlx::Result<Vec<E>> {
        let query = |select: Select, path| {
            let mut page = select.page();
            candidates(&mut page.scope, path);
            page.finish()
        };
        let path = if matches!(scope, SearchScope::Text) {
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
