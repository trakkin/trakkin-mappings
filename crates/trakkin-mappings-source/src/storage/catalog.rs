use std::collections::BTreeMap;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgPool, Postgres, Row, Transaction};
use trakkin_mappings_language::NativeRef;

use super::{
    filters::{Field, PageQuery, search_term},
    native_search::{NativeSearch, SearchCursor},
};
use crate::{
    projection::{Link, Released, State, domains, observation_key, public_https_url},
    registry::{definition, registered},
};

#[derive(Default, Serialize)]
pub struct NativePage {
    pub records: Vec<NativeDocument>,
    pub next: Option<SearchCursor>,
    pub total: Option<i64>,
}

#[derive(sqlx::FromRow)]
pub struct NativeHit {
    document: Vec<u8>,
    hash: Vec<u8>,
    source: String,
    key: String,
}

#[derive(Default)]
pub struct ObservedFields {
    pub domains: Vec<String>,
    pub metadata: Vec<Field>,
}

#[derive(Clone)]
pub struct Catalog {
    pool: PgPool,
}

#[derive(Default)]
pub struct SourceStats {
    pub items: i64,
    pub published: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct NativeDocument {
    pub reference: NativeRef,
    pub revision: i64,
    #[serde(default)]
    pub hash: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<Link>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub released: Option<Released>,
    pub parent: Option<NativeRef>,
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

#[derive(Clone, Debug, Serialize)]
pub struct NativeEntry {
    pub reference: NativeRef,
    pub state: &'static str,
    pub document: Option<NativeDocument>,
    #[serde(skip)]
    pub metadata: Vec<(String, String)>,
}

impl NativePage {
    pub const MAX_SIZE: u32 = 100;

    pub async fn fetch(
        page: PageQuery,
        connection: &mut PgConnection,
        limit: u32,
    ) -> Result<Self, sqlx::Error> {
        let rows = page.finish().build_query_as().fetch_all(connection).await?;
        Self::from_rows(rows, limit)
    }

    pub fn from_rows(rows: Vec<NativeHit>, limit: u32) -> Result<Self, sqlx::Error> {
        let limit = limit.clamp(1, Self::MAX_SIZE) as usize;
        let next = (rows.len() > limit).then(|| {
            let hit = &rows[limit - 1];
            SearchCursor(hit.source.clone(), hit.key.clone())
        });
        let mut decoder = super::documents::Decoder::default();
        let records = rows
            .into_iter()
            .take(limit)
            .map(|hit| {
                decoder
                    .decode(&hit.document, &hit.hash)
                    .map_err(|error| sqlx::Error::Decode(error.into()))
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            records,
            next,
            total: None,
        })
    }
}

impl NativeDocument {
    pub fn title(&self) -> &str {
        self.display_title
            .as_deref()
            .or_else(|| self.titles.first().map(String::as_str))
            .unwrap_or_else(|| self.reference.opaque())
    }

    pub fn source_link(&self) -> Option<String> {
        if self.state != State::Present {
            return None;
        }
        self.source_url.as_deref().and_then(public_https_url)
    }

    pub fn poster(&self) -> Option<String> {
        self.poster_url.as_deref().and_then(public_https_url)
    }
}

impl Catalog {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn sources(&self) -> Result<Vec<String>> {
        let mut sources: Vec<String> = sqlx::query_scalar("SELECT source FROM ingestion.sources")
            .fetch_all(&self.pool)
            .await?;
        sources.extend(
            registered()
                .iter()
                .map(|source| source.namespace.to_owned()),
        );
        sources.sort_unstable();
        sources.dedup();
        Ok(sources)
    }

    pub async fn lookup(
        &self,
        references: &[NativeRef],
    ) -> Result<BTreeMap<NativeRef, NativeEntry>> {
        self.lookup_entries(references, false).await
    }

    pub async fn inspect(&self, reference: &NativeRef) -> Result<NativeEntry> {
        Ok(self
            .lookup_entries(std::slice::from_ref(reference), true)
            .await?
            .remove(reference)
            .expect("requested entry"))
    }

    async fn lookup_entries(
        &self,
        references: &[NativeRef],
        include_metadata: bool,
    ) -> Result<BTreeMap<NativeRef, NativeEntry>> {
        let mut entries = BTreeMap::new();
        let mut keys = Vec::new();
        let mut sources = Vec::new();
        let mut names = Vec::new();
        for reference in references {
            let key = observation_key(reference).ok();
            let state = if key.is_some() {
                "Source unavailable"
            } else if domains(reference.namespace()).is_some() {
                "Unsupported native ID"
            } else {
                "Unmirrored"
            };
            keys.push(key);
            sources.push(reference.namespace());
            names.push(reference.as_str());
            entries.insert(
                reference.clone(),
                NativeEntry {
                    reference: reference.clone(),
                    state,
                    document: None,
                    metadata: Vec::new(),
                },
            );
        }
        if keys.is_empty() {
            return Ok(entries);
        }
        let mut tx = self.read().await?;
        if installed(&mut tx).await? {
            let rows = sqlx::query(
                "SELECT
                     v.ordinality,
                     r.deleted,
                     r.hash,
                     CASE WHEN p.revision = r.revision THEN p.document END AS document,
                     CASE WHEN $4 AND p.revision = r.revision THEN (
                         SELECT
                             jsonb_object_agg(
                                 n.name, coalesce(f.content, f.amount::text)
                             )
                         FROM ingestion.field_values f
                         JOIN ingestion.field_names n USING (field_id)
                         WHERE f.projection_id = p.projection_id
                     ) END AS fields
                 FROM
                     unnest($1::text[], $2::text[], $3::text[]) WITH ORDINALITY v (
                         source, key, reference, ordinality
                     )
                 LEFT JOIN ingestion.native_projection p USING (source, reference)
                 LEFT JOIN
                     ingestion.records r
                     ON (r.source, r.key) = (v.source, coalesce(p.key, v.key))",
            )
            .bind(sources)
            .bind(&keys)
            .bind(names)
            .bind(include_metadata)
            .fetch_all(&mut *tx)
            .await
            .context("Looking up catalog entries")?;
            let mut decoder = super::documents::Decoder::default();
            for row in rows {
                let position = (row.try_get::<i64, _>("ordinality")? - 1) as usize;
                let reference = &references[position];
                let entry = entries.get_mut(reference).expect("initialized reference");
                entry.state = match row.try_get::<Option<bool>, _>("deleted")? {
                    None if keys[position].is_none() => entry.state,
                    None => "Unacquired",
                    Some(true) => "Deleted upstream",
                    Some(false) => match row.try_get::<Option<&[u8]>, _>("document")? {
                        Some(bytes) => {
                            let document = decoder.decode(bytes, row.try_get("hash")?)?;
                            let state = if document.state == State::Present {
                                let fields: Option<sqlx::types::Json<BTreeMap<String, String>>> =
                                    row.try_get("fields")?;
                                if let Some(fields) = fields {
                                    entry.metadata = fields.0.into_iter().collect();
                                }
                                "Present"
                            } else {
                                "Invalid source observation"
                            };
                            entry.document = Some(document);
                            state
                        }
                        None => "Awaiting metadata projection",
                    },
                };
            }
        }
        tx.commit().await?;
        Ok(entries)
    }

    pub async fn observed_fields(&self) -> Result<ObservedFields> {
        let mut tx = self.read().await?;
        let mut domains = std::collections::BTreeSet::new();
        let mut projected = BTreeMap::new();
        if installed(&mut tx).await? {
            let shapes: Vec<(String, String, Vec<String>)> = sqlx::query_as(
                r#"
WITH RECURSIVE shapes (source, domain, field_set_id) AS (
    (
        SELECT source, domain, field_set_id
        FROM ingestion.current_native
        WHERE state <> 'deleted'
        ORDER BY 1, 2, 3 LIMIT 1
    )
    UNION ALL
    SELECT n.* FROM shapes s CROSS JOIN LATERAL (
        SELECT p.source, p.domain, p.field_set_id
        FROM ingestion.current_native p
        WHERE
            p.state <> 'deleted'
            AND (p.source, p.domain, p.field_set_id)
            > (s.source, s.domain, s.field_set_id)
        ORDER BY 1, 2, 3 LIMIT 1
    ) n
)

SELECT s.source, s.domain, f.field_types
FROM shapes s JOIN ingestion.field_sets f ON f.id = s.field_set_id
ORDER BY 1, 2, 3
"#,
            )
            .fetch_all(&mut *tx)
            .await
            .context("Loading catalog filter fields")?;
            for (source, domain, types) in shapes {
                domains.insert(domain);
                for entry in types {
                    if let Some((kind, key)) = entry.split_once(':') {
                        projected.insert((source.clone(), key.to_owned()), kind == "number");
                    }
                }
            }
        }
        tx.commit().await?;
        let fields = projected
            .into_iter()
            .map(|((source, key), number)| Field::metadata(source, key, number))
            .collect();
        Ok(ObservedFields {
            domains: domains.into_iter().collect(),
            metadata: fields,
        })
    }

    pub async fn search(&self, query: &str, limit: u32) -> Result<Vec<NativeDocument>> {
        let term = search_term(query).map_err(anyhow::Error::msg)?;
        Ok(self
            .search_page(&NativeSearch::plain(term), None, limit)
            .await?
            .records)
    }

    pub async fn search_page(
        &self,
        query: &NativeSearch<'_>,
        after: Option<&SearchCursor>,
        limit: u32,
    ) -> Result<NativePage> {
        anyhow::ensure!((1..=100).contains(&limit), "invalid native search limit");
        let mut tx = self.read_with_timeout("15s").await?;
        let page = if installed(&mut tx).await? {
            let page = query.page_query(after, limit).map_err(anyhow::Error::msg)?;
            let mut page = NativePage::fetch(page, &mut tx, limit).await?;
            if query.is_unfiltered() {
                page.total = sqlx::query_scalar(
                    "SELECT
                         CASE WHEN bool_and(
                             p.revision IS NOT DISTINCT FROM s.revision
                             AND p.key IS NULL AND NOT p.rebuilding
                         ) THEN sum(s.item_count)::bigint END
                     FROM ingestion.sources s
                     LEFT JOIN ingestion.projection_cursor p USING (source)
                     WHERE s.item_count > 0",
                )
                .fetch_one(&mut *tx)
                .await?;
            }
            page
        } else {
            NativePage::default()
        };
        tx.commit().await?;
        Ok(page)
    }

    pub async fn source_stats(&self) -> Result<BTreeMap<String, SourceStats>> {
        let mut tx = self.read().await?;
        let mut sources = BTreeMap::new();
        if installed(&mut tx).await? {
            let rows: Vec<(String, i64, bool)> = sqlx::query_as(
                "SELECT s.source, s.item_count, p.revision IS NOT NULL AS published
                 FROM ingestion.sources s
                 LEFT JOIN ingestion.projection_cursor p USING (source)",
            )
            .fetch_all(&mut *tx)
            .await?;
            for (source, items, published) in rows {
                sources.insert(source, SourceStats { items, published });
            }
        }
        tx.commit().await?;
        for source in registered() {
            sources.entry(source.namespace.into()).or_default();
        }
        Ok(sources)
    }

    pub async fn children(&self, parent: &NativeRef, limit: u32) -> Result<Vec<NativeRef>> {
        let mut tx = self.read().await?;
        let children = if installed(&mut tx).await? {
            sqlx::query_as::<_, (String, Option<String>)>(
                "SELECT r.key, p.reference
                 FROM ingestion.parents r
                 LEFT JOIN ingestion.native_projection p USING (source, key, revision)
                 WHERE
                     r.source = $1
                     AND r.parent = coalesce(
                         $2,
                         (
                             SELECT key FROM ingestion.native_projection
                             WHERE source = $1 AND reference = $3
                         )
                     )
                 ORDER BY r.key LIMIT $4",
            )
            .bind(parent.namespace())
            .bind(observation_key(parent).ok())
            .bind(parent.as_str())
            .bind(i64::from(limit.clamp(1, 100)))
            .fetch_all(&mut *tx)
            .await?
        } else {
            Vec::new()
        };
        tx.commit().await?;
        let source = definition(parent.namespace());
        Ok(children
            .into_iter()
            .filter_map(|(key, reference)| match reference {
                Some(reference) => reference.parse().ok(),
                None => source?.reference_for_key(&key).ok(),
            })
            .collect())
    }

    async fn read(&self) -> Result<Transaction<'_, Postgres>> {
        self.read_with_timeout("5s").await
    }

    async fn read_with_timeout(&self, timeout: &str) -> Result<Transaction<'_, Postgres>> {
        let mut tx = self
            .pool
            .begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .await?;
        sqlx::query("SELECT set_config('statement_timeout', $1, true)")
            .bind(timeout)
            .execute(&mut *tx)
            .await?;
        Ok(tx)
    }
}

pub async fn installed(tx: &mut Transaction<'_, Postgres>) -> sqlx::Result<bool> {
    sqlx::query_scalar("SELECT to_regclass('ingestion.native_projection') IS NOT NULL")
        .fetch_one(&mut **tx)
        .await
}
