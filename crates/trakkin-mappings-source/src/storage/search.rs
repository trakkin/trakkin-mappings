use std::{fmt, str::FromStr};

use anyhow::Result;
use chrono::NaiveDate;
use sqlx::{FromRow, PgConnection, Postgres, QueryBuilder};
use trakkin_mappings_language::NativeRef;

use super::{
    catalog::NativeDocument,
    documents::Decoder,
    filters::{Filters, Links},
};
use crate::projection::matching_title;

const NEAREST: i64 = 5000;
const RANKED: i64 = 2000;

#[derive(Clone, Debug, Default)]
pub struct Search<'a> {
    pub term: &'a str,
    pub filters: Filters,
    pub links: Links,
}

#[derive(Debug, Default)]
pub struct SearchPage {
    pub entries: Vec<NativeDocument>,
    pub total: Option<i64>,
    pub next: Option<SearchCursor>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SearchCursor {
    Entry { date: Option<NaiveDate>, id: i64 },
    Rank(u32),
}

#[derive(Clone, Copy, PartialEq)]
enum Stretch {
    Released,
    Upcoming,
    Undated,
}

#[derive(FromRow)]
struct Hit {
    projection_id: i64,
    first_date: Option<String>,
    document: Vec<u8>,
    total: Option<i64>,
}

impl SearchPage {
    pub const MAX_SIZE: u32 = 100;
}

impl fmt::Display for SearchCursor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Entry { date, id } => {
                if let Some(date) = date {
                    write!(f, "{date}")?;
                }
                write!(f, ":{id}")
            }
            Self::Rank(rank) => write!(f, "{rank}"),
        }
    }
}

impl FromStr for SearchCursor {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let parse = || {
            Some(match value.split_once(':') {
                Some((date, id)) => Self::Entry {
                    date: if date.is_empty() {
                        None
                    } else {
                        Some(date.parse().ok()?)
                    },
                    id: id.parse().ok()?,
                },
                None => Self::Rank(value.parse().ok()?),
            })
        };
        parse().ok_or("Invalid search cursor.")
    }
}

impl Stretch {
    fn of(date: Option<NaiveDate>, today: NaiveDate) -> Self {
        match date {
            Some(date) if date <= today => Self::Released,
            Some(_) => Self::Upcoming,
            None => Self::Undated,
        }
    }

    fn next(self) -> Option<Self> {
        match self {
            Self::Released => Some(Self::Upcoming),
            Self::Upcoming => Some(Self::Undated),
            Self::Undated => None,
        }
    }

    fn order(self) -> &'static str {
        match self {
            Self::Released | Self::Undated => {
                " ORDER BY entry.first_date DESC NULLS LAST, entry.projection_id DESC LIMIT "
            }
            Self::Upcoming => " ORDER BY entry.first_date, entry.projection_id LIMIT ",
        }
    }

    fn push(
        self,
        sql: &mut QueryBuilder<Postgres>,
        today: NaiveDate,
        after: Option<(Option<NaiveDate>, i64)>,
    ) {
        sql.push(" entry.state = 'present' AND entry.first_date");
        match self {
            Self::Released => sql.push(" <= "),
            Self::Upcoming => sql.push(" > "),
            Self::Undated => {
                sql.push(" IS NULL");
                if let Some((_, id)) = after {
                    sql.push(" AND entry.projection_id < ").push_bind(id);
                }
                return;
            }
        }
        .push_bind(today.to_string())
        .push("::date");
        if let Some((Some(date), id)) = after {
            sql.push(" AND (entry.first_date, entry.projection_id)")
                .push(if self == Self::Released {
                    " < ("
                } else {
                    " > ("
                })
                .push_bind(date.to_string())
                .push("::date, ")
                .push_bind(id)
                .push(")");
        }
    }
}

impl Search<'_> {
    pub fn push_pair(&self, sql: &mut QueryBuilder<Postgres>, sides: [&str; 2]) {
        self.filters.push_pair(sql, self.links, sides);
        if self.term.is_empty() {
            return;
        }
        sql.push(
            " AND EXISTS (SELECT FROM ingestion.native_projection entry WHERE entry.reference IN (",
        )
        .push(sides.join(", "))
        .push(") AND (entry.native_id = ")
        .push_bind(self.term.to_owned())
        .push(" OR entry.reference = ")
        .push_bind(self.term.to_owned())
        .push(" OR entry.search_terms @@ ingestion.prefix_query(")
        .push_bind(self.term.to_owned())
        .push(")))");
    }

    pub(super) async fn page(
        &self,
        connection: &mut PgConnection,
        after: Option<SearchCursor>,
        size: u32,
    ) -> Result<SearchPage> {
        let size = size.clamp(1, SearchPage::MAX_SIZE);
        let (hits, next) = if self.term.is_empty() {
            let mut hits = self.listed(connection, after, size + 1).await?;
            let more = hits.len() > size as usize;
            hits.truncate(size as usize);
            let next = hits
                .last()
                .filter(|_| more)
                .map(|hit| {
                    anyhow::Ok(SearchCursor::Entry {
                        date: hit.first_date.as_deref().map(str::parse).transpose()?,
                        id: hit.projection_id,
                    })
                })
                .transpose()?;
            (hits, next)
        } else {
            let start = match after {
                Some(SearchCursor::Rank(rank)) => rank,
                _ => 0,
            };
            let mut hits = self.ranked(connection, start, size + 1).await?;
            let more = hits.len() > size as usize;
            hits.truncate(size as usize);
            (hits, more.then_some(SearchCursor::Rank(start + size)))
        };
        let mut decoder = Decoder::default();
        Ok(SearchPage {
            total: hits.first().and_then(|hit| hit.total),
            entries: hits
                .iter()
                .map(|hit| decoder.decode(&hit.document))
                .collect::<Result<_>>()?,
            next,
        })
    }

    async fn listed(
        &self,
        connection: &mut PgConnection,
        after: Option<SearchCursor>,
        limit: u32,
    ) -> Result<Vec<Hit>> {
        let today = chrono::Utc::now().date_naive();
        let mut after = match after {
            Some(SearchCursor::Entry { date, id }) => Some((date, id)),
            _ => None,
        };
        let mut stretch = after.map_or(Stretch::Released, |(date, _)| Stretch::of(date, today));
        let mut hits: Vec<Hit> = Vec::new();
        loop {
            let missing = i64::from(limit) - hits.len() as i64;
            let nearest = self.stretch(stretch, today, after, missing, true);
            let mut found = fetch(connection, nearest).await?;
            if (found.len() as i64) < missing && !self.filters.is_empty() {
                let all = self.stretch(stretch, today, after, missing, false);
                found = fetch(connection, all).await?;
            }
            hits.extend(found);
            after = None;
            match stretch.next() {
                Some(next) if hits.len() < limit as usize => stretch = next,
                _ => return Ok(hits),
            }
        }
    }

    /// Common filters fill a page from the nearest entries. For rare ones, walking the listing in
    /// order takes seconds, and collecting every match before sorting doesn't.
    fn stretch(
        &self,
        stretch: Stretch,
        today: NaiveDate,
        after: Option<(Option<NaiveDate>, i64)>,
        limit: i64,
        nearest: bool,
    ) -> QueryBuilder<Postgres> {
        let mut sql = QueryBuilder::new("WITH matched AS MATERIALIZED (");
        if nearest {
            sql.push(
                "SELECT entry.projection_id, entry.first_date FROM (
                     SELECT * FROM ingestion.native_projection entry WHERE",
            );
            stretch.push(&mut sql, today, after);
            sql.push(stretch.order())
                .push(NEAREST)
                .push(") entry WHERE TRUE");
            self.filters.push(&mut sql, self.links);
            sql.push(stretch.order()).push(limit);
        } else {
            sql.push(
                "SELECT entry.projection_id, entry.first_date
                 FROM ingestion.native_projection entry WHERE",
            );
            stretch.push(&mut sql, today, after);
            self.filters.push_indexed(&mut sql, self.links);
        }
        sql.push(
            ") SELECT entry.projection_id, entry.first_date::text, projection.document,
                 NULL::bigint AS total
             FROM matched entry JOIN ingestion.projections projection USING (projection_id)",
        )
        .push(stretch.order())
        .push(limit);
        sql
    }

    async fn ranked(
        &self,
        connection: &mut PgConnection,
        start: u32,
        limit: u32,
    ) -> Result<Vec<Hit>> {
        let mut sql = QueryBuilder::new("WITH found AS (");
        let candidates = |sql: &mut QueryBuilder<Postgres>, tier: &str| {
            sql.push("(SELECT entry.projection_id, entry.first_date, entry.reference, ")
                .push(tier)
                .push(" AS tier FROM ingestion.native_projection entry ");
        };
        let present = |sql: &mut QueryBuilder<Postgres>| {
            sql.push(" AND entry.state = 'present'");
            self.filters.push(sql, self.links);
        };
        if let Ok(reference) = self.term.parse::<NativeRef>() {
            candidates(&mut sql, "0");
            sql.push("WHERE entry.reference = ")
                .push_bind(reference.to_string());
            present(&mut sql);
        } else {
            candidates(&mut sql, "0");
            sql.push("WHERE entry.native_id = ")
                .push_bind(self.term.to_owned());
            present(&mut sql);
            let title = matching_title(self.term);
            if !title.is_empty() {
                sql.push(") UNION ALL ");
                candidates(
                    &mut sql,
                    "CASE WHEN title.normalized = term.title THEN 0 ELSE 1 END",
                );
                sql.push(
                    "JOIN ingestion.item_title title USING (source, key) CROSS JOIN (VALUES (",
                )
                .push_bind(title.clone())
                .push(")) term (title) WHERE title.normalized >= ")
                .push_bind(title.clone())
                .push(" AND title.normalized < ")
                .push_bind(format!("{title}{}", char::MAX));
                present(&mut sql);
                sql.push(" ORDER BY title.normalized LIMIT ").push(RANKED);
            }
            sql.push(") UNION ALL ");
            candidates(&mut sql, "2");
            sql.push("WHERE entry.search_terms @@ ingestion.prefix_query(")
                .push_bind(self.term.to_owned())
                .push(")");
            present(&mut sql);
            sql.push(" ORDER BY entry.first_date DESC NULLS LAST LIMIT ")
                .push(RANKED);
        }
        sql.push(
            ")), ranked AS (
                 SELECT found.projection_id, found.first_date, min(found.tier) AS tier,
                     (SELECT count(DISTINCT source) FROM ",
        )
        .push(self.links.0)
        .push(
            " link CROSS JOIN unnest(link.sources) source
                      WHERE link.reference = found.reference) AS links
                 FROM found GROUP BY found.projection_id, found.first_date, found.reference
             ), page AS (
                 SELECT *, row_number() OVER ranking AS rank,
                     CASE WHEN (SELECT count(*) FROM found) < ",
        )
        .push(RANKED)
        .push(
            " THEN count(*) OVER () END AS total
                 FROM ranked
                 WINDOW ranking AS (
                     ORDER BY tier, links DESC, first_date DESC NULLS LAST, projection_id DESC
                 )
                 ORDER BY rank LIMIT ",
        )
        .push(limit)
        .push(" OFFSET ")
        .push(start)
        .push(
            ") SELECT page.projection_id, page.first_date::text, projection.document, page.total
                 FROM page JOIN ingestion.projections projection USING (projection_id)
                 ORDER BY page.rank",
        );
        fetch(connection, sql).await
    }
}

// A cached generic plan can't tell a common value from a rare one.
async fn fetch(connection: &mut PgConnection, mut sql: QueryBuilder<Postgres>) -> Result<Vec<Hit>> {
    Ok(sql
        .build_query_as()
        .persistent(false)
        .fetch_all(connection)
        .await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursors_survive_a_link() {
        let date = NaiveDate::from_ymd_opt(2013, 4, 7);
        for cursor in [
            SearchCursor::Entry { date, id: 7 },
            SearchCursor::Entry { date: None, id: 7 },
            SearchCursor::Rank(70),
        ] {
            assert_eq!(cursor.to_string().parse(), Ok(cursor));
        }
        for invalid in ["", ":", "soon:7", "2013-04-07:", "-1"] {
            assert!(invalid.parse::<SearchCursor>().is_err(), "{invalid}");
        }
    }
}
